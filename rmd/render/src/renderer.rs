use dear_imgui_rs::{
    TextureId,
    render::{PendingFrame, ReconciledFrame},
};

use crate::{
    CapturedImage, Device, Frame, GpuError, PickRequest, PickResult, SecondaryViewport,
    device::{Swapchain, check_record_errors},
    sheets::SheetCache,
    texture::TextureCatalog,
};

const MAP_VIEW_TEXTURE_TAG: u64 = 1 << 62;
const SPRITE_TEXTURE_TAG: u64 = 1 << 63;
const BLACK: gir::ClearValue = gir::ClearValue::color_f32([0.0, 0.0, 0.0, 1.0]);

pub struct Renderer {
    frames: gir::Context,
    swapchain: Swapchain,
    size: [u32; 2],
    is_stale: bool,
    sheets: SheetCache,
    // last, everything above runs on it
    device: Device,
}

impl Renderer {
    pub const fn map_view_texture(index: usize) -> TextureId {
        TextureId::new(MAP_VIEW_TEXTURE_TAG | index as u64)
    }

    pub const fn sprite_texture(index: u32) -> TextureId {
        TextureId::new(SPRITE_TEXTURE_TAG | index as u64)
    }

    pub fn new(mut device: Device, width: u32, height: u32, texture_capacity: usize) -> Result<Self, GpuError> {
        let size = [width.max(1), height.max(1)];
        let frames = gir::Context::new(device.driver())?;
        let swapchain = device.create_swapchain(device.surface(), size, None)?;
        let sheets = SheetCache::new(&mut device, texture_capacity)?;

        Ok(Self {
            frames,
            swapchain,
            size,
            is_stale: false,
            sheets,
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

    /// `platform_windows` runs once the frame's textures are reconciled, updates ImGui's platform
    /// windows and returns the secondary viewports to draw alongside the main one.
    pub fn draw_imgui(
        &mut self, _frame: &Frame<'_>, _pending: PendingFrame<'_>,
        _platform_windows: impl FnMut(&mut ReconciledFrame<'_>) -> Vec<SecondaryViewport>,
    ) -> Result<Option<(usize, PickRequest, PickResult)>, GpuError> {
        if self.is_stale {
            self.recreate_swapchain()?;
        }

        let errors = self.frames.stats().record_errors;

        let mut module = self.frames.begin()?;
        let target = self.swapchain.acquire(&mut module);
        module.clear(target, &BLACK);
        module.present(target);

        for &point in self.sheets.pending() {
            module.after(point);
        }

        let submitted = module.submit();
        check_record_errors(&self.frames, errors, "frame");

        match submitted {
            Ok(submitted) => {
                self.is_stale |= submitted.suboptimal;
                self.sheets.settle();
            },
            Err(gir::Error::OutOfDate) => self.is_stale = true,
            Err(error) => return Err(error.into()),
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
        todo!()
    }

    fn recreate_swapchain(&mut self) -> Result<(), GpuError> {
        self.device.wait_idle()?;
        self.swapchain = self
            .device
            .create_swapchain(self.device.surface(), self.size, Some(&self.swapchain))?;
        self.is_stale = false;

        Ok(())
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _ = self.device.wait_idle();
    }
}
