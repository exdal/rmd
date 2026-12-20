use ash::vk;
use dear_imgui_rs::{
    TextureId,
    render::{DrawData, PendingFrame, ReconciledFrame as ImGuiFrame},
};

use crate::{
    CapturedImage, Device, Frame, GpuError, PickRequest, PickResult, SecondaryViewport,
    device::{Swapchain, check_record_errors},
    imgui::{self, DrawList, ImGuiPass},
    map::MapPass,
    sheets::SheetCache,
    texture::TextureCatalog,
    viewport::Viewports,
};

pub(crate) const BLACK: gir::ClearValue = gir::ClearValue::color_f32([0.0, 0.0, 0.0, 1.0]);

pub(crate) const TRANSPARENT: gir::ClearValue = gir::ClearValue::color_f32([0.0; 4]);

pub struct Renderer {
    frames: gir::Context,
    swapchain: Swapchain,
    size: [u32; 2],
    is_stale: bool,
    sheets: SheetCache,
    imgui: ImGuiPass,
    map: MapPass,
    viewports: Viewports,
    // last, everything above runs on it
    device: Device,
}

impl Renderer {
    pub const fn map_view_texture(index: usize) -> TextureId {
        imgui::map_view_texture(index)
    }

    pub const fn sprite_texture(index: u32) -> TextureId {
        imgui::sprite_texture(index)
    }

    pub fn new(mut device: Device, width: u32, height: u32, texture_capacity: usize) -> Result<Self, GpuError> {
        let size = [width.max(1), height.max(1)];
        let frames = gir::Context::new(device.driver())?;
        let swapchain = device.create_swapchain(device.surface(), size, None)?;
        let mut sheets =
            SheetCache::new(&mut device, texture_capacity).inspect_err(|_| device.destroy_swapchain(swapchain))?;
        let mut imgui = ImGuiPass::new(&device).inspect_err(|_| {
            sheets.destroy(&device);
            device.destroy_swapchain(swapchain);
        })?;
        let map = MapPass::new(&device, sheets.table()).inspect_err(|_| {
            imgui.destroy(&device);
            sheets.destroy(&device);
            device.destroy_swapchain(swapchain);
        })?;

        Ok(Self {
            frames,
            swapchain,
            size,
            is_stale: false,
            sheets,
            imgui,
            map,
            viewports: Viewports::new(),
            device,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }

        self.size = [width, height];
        self.is_stale = true;
    }

    pub fn texture_capacity(&self) -> usize {
        self.sheets.capacity()
    }

    pub fn set_textures(&mut self, catalog: &TextureCatalog) -> Result<(), GpuError> {
        self.sheets.set_catalog(&mut self.device, catalog)
    }

    pub fn sync_imgui_textures<'ctx>(&mut self, pending: PendingFrame<'ctx>) -> Result<ImGuiFrame<'ctx>, GpuError> {
        if pending.draw_requirements().requires_raw_callback_support() {
            return Err(GpuError::RawDrawCallback);
        }

        let feedback = self.imgui.poll_textures(&mut self.device, pending.texture_requests())?;

        pending
            .reconcile_texture_feedback(feedback)
            .map_err(|e| GpuError::ImGui(e.to_string()))
    }

    /// `viewports` are the secondary windows to draw alongside the main one.
    pub fn draw(
        &mut self, frame: &Frame<'_>, ui: &DrawData, viewports: Vec<SecondaryViewport>,
    ) -> Result<Option<(usize, PickRequest, PickResult)>, GpuError> {
        if self.is_stale {
            self.recreate_swapchain()?;
        }

        self.viewports.sync(&self.device, &viewports)?;
        self.map.sync(&mut self.device, frame)?;
        self.load_sheets(ui, &viewports)?;

        let list = self.imgui.prepare(ui, self.swapchain.extent(), &self.sheets)?;
        let mut others = Vec::new();
        for (id, swapchain) in self.viewports.targets() {
            let viewport = viewports
                .iter()
                .find(|viewport| viewport.id() == id)
                .ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;

            others.push(
                self.imgui
                    .prepare(viewport.draw_data(), swapchain.extent(), &self.sheets)?,
            );
        }

        let errors = self.frames.stats().record_errors;
        let last_sync_point = self.frames.last_sync_point();
        let submitted = self.record_frame(frame, &list, &others);
        check_record_errors(&self.frames, errors, "frame");
        // the frame may have gone out before its present failed
        let went_out = self
            .frames
            .last_sync_point()
            .filter(|&point| Some(point) != last_sync_point);

        let ran = match submitted {
            Ok(submitted) => {
                if submitted.suboptimal {
                    self.mark_stale();
                }

                Some(submitted.sync_point)
            },
            Err(gir::Error::OutOfDate) => {
                self.mark_stale();

                went_out
            },
            Err(error) => return Err(error.into()),
        };

        let Some(sync_point) = ran else {
            return Ok(None);
        };

        self.device.settle_uploads();
        self.map.settle();

        let Some((index, request)) = self.map.pick(frame) else {
            return Ok(None);
        };

        self.device.wait(sync_point)?;

        Ok(Some((index, request, self.map.read_pick(frame, index)?)))
    }

    /// `origin` is the bottom-left corner of the captured region, in map pixels
    pub fn capture(
        &mut self, frame: &Frame<'_>, view: usize, origin: [u32; 2], size: [u32; 2],
    ) -> Result<CapturedImage, GpuError> {
        let mut after = self.device.pending_uploads().to_vec();
        after.extend(self.frames.last_sync_point());

        self.map.capture(&self.device, &after, frame, view, origin, size)
    }

    pub fn release_viewports(&mut self) -> Result<(), GpuError> {
        if self.viewports.targets().next().is_none() {
            return Ok(());
        }

        self.device.wait_idle()?;
        self.viewports.release(&self.device);

        Ok(())
    }

    pub fn reset_imgui_textures(&mut self) -> Result<(), GpuError> {
        self.imgui.reset_textures(&self.device)
    }

    fn record_frame(&mut self, frame: &Frame<'_>, list: &DrawList, others: &[DrawList]) -> gir::Result<gir::Submitted> {
        let mut module = self.frames.begin()?;
        let map_views = self.map.record(&mut module, frame)?;
        let target = self.swapchain.acquire(&mut module);
        module.clear(target, &BLACK);
        self.imgui.record(&mut module, target, list, &map_views)?;
        module.present(target);

        for ((_, swapchain), list) in self.viewports.targets().zip(others) {
            let target = swapchain.acquire(&mut module);
            module.clear(target, &BLACK);
            self.imgui.record(&mut module, target, list, &map_views)?;
            module.present(target);
        }

        for &point in self.device.pending_uploads() {
            module.after(point);
        }

        module.submit()
    }

    fn load_sheets(&mut self, ui: &DrawData, viewports: &[SecondaryViewport]) -> Result<(), GpuError> {
        let mut requested = self.map.sheets().collect::<Vec<_>>();
        imgui::collect_sprite_sheets(ui, &mut requested);
        for viewport in viewports {
            imgui::collect_sprite_sheets(viewport.draw_data(), &mut requested);
        }

        self.sheets.load(&mut self.device, &requested)
    }

    fn mark_stale(&mut self) {
        self.is_stale = true;
        self.viewports.mark_stale();
    }

    fn recreate_swapchain(&mut self) -> Result<(), GpuError> {
        self.device.wait_idle()?;
        let swapchain = self
            .device
            .create_swapchain(self.device.surface(), self.size, Some(&self.swapchain))?;
        self.device.destroy_swapchain(self.swapchain);
        self.swapchain = swapchain;
        self.is_stale = false;

        Ok(())
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _ = self.device.wait_idle();
        self.map.destroy(&self.device);
        self.imgui.destroy(&self.device);
        self.viewports.release(&self.device);
        self.sheets.destroy(&self.device);
        self.device.destroy_swapchain(self.swapchain);
    }
}
