use dear_imgui_rs::{
    TextureId,
    render::{DrawData, PendingFrame, ReconciledFrame as ImGuiFrame},
};

use crate::{
    CapturedImage, Device, Frame, GpuError, PickRequest, PickResult, SecondaryViewport,
    device::{Swapchain, check_record_errors},
    imgui::{self, DrawList, ImGuiPass},
    sheets::SheetCache,
    texture::TextureCatalog,
};

const BLACK: gir::ClearValue = gir::ClearValue::color_f32([0.0, 0.0, 0.0, 1.0]);

pub struct Renderer {
    frames: gir::Context,
    swapchain: Swapchain,
    size: [u32; 2],
    is_stale: bool,
    sheets: SheetCache,
    imgui: ImGuiPass,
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
        let imgui = ImGuiPass::new(&device).inspect_err(|_| {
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
        &mut self, _frame: &Frame<'_>, ui: &DrawData, _viewports: Vec<SecondaryViewport>,
    ) -> Result<Option<(usize, PickRequest, PickResult)>, GpuError> {
        if self.is_stale {
            self.recreate_swapchain()?;
        }

        let list = self.imgui.prepare(ui, self.swapchain.extent(), &self.sheets)?;
        let errors = self.frames.stats().record_errors;
        let last_sync_point = self.frames.last_sync_point();
        let submitted = self.record_frame(&list);
        check_record_errors(&self.frames, errors, "frame");
        // the frame may have gone out before its present failed
        let went_out = self.frames.last_sync_point() != last_sync_point;

        let ran = match submitted {
            Ok(submitted) => {
                self.is_stale |= submitted.suboptimal;

                true
            },
            Err(gir::Error::OutOfDate) => {
                self.is_stale = true;

                went_out
            },
            Err(error) => return Err(error.into()),
        };

        if ran {
            self.device.settle_uploads();
        }

        Ok(None)
    }

    /// `origin` is the bottom-left corner of the captured region, in map pixels
    pub fn capture(
        &mut self, _frame: &Frame<'_>, _view: usize, _origin: [u32; 2], _size: [u32; 2],
    ) -> Result<CapturedImage, GpuError> {
        todo!()
    }

    pub fn release_viewports(&mut self) -> Result<(), GpuError> {
        todo!()
    }

    pub fn reset_imgui_textures(&mut self) -> Result<(), GpuError> {
        self.imgui.reset_textures(&self.device)
    }

    fn record_frame(&mut self, list: &DrawList) -> gir::Result<gir::Submitted> {
        let mut module = self.frames.begin()?;
        let target = self.swapchain.acquire(&mut module);
        module.clear(target, &BLACK);
        self.imgui.record(&mut module, target, list, &[])?;
        module.present(target);

        for &point in self.device.pending_uploads() {
            module.after(point);
        }

        module.submit()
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
        self.imgui.destroy(&self.device);
        self.sheets.destroy(&self.device);
        self.device.destroy_swapchain(self.swapchain);
    }
}
