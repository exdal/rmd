use dear_imgui_rs::{
    TextureId,
    render::{PendingFrame, ReconciledFrame},
};

use crate::{
    CapturedImage, Device, Frame, GpuError, PickRequest, PickResult, SecondaryViewport, texture::TextureCatalog,
};

const MAP_VIEW_TEXTURE_TAG: u64 = 1 << 62;
const SPRITE_TEXTURE_TAG: u64 = 1 << 63;

pub struct Renderer {}

impl Renderer {
    pub const fn map_view_texture(index: usize) -> TextureId {
        TextureId::new(MAP_VIEW_TEXTURE_TAG | index as u64)
    }

    pub const fn sprite_texture(index: u32) -> TextureId {
        TextureId::new(SPRITE_TEXTURE_TAG | index as u64)
    }

    pub fn new(_device: Device, _width: u32, _height: u32, _texture_capacity: usize) -> Result<Self, GpuError> {
        todo!()
    }

    pub fn resize(&mut self, _width: u32, _height: u32) {
        todo!()
    }

    pub fn texture_capacity(&self) -> usize {
        todo!()
    }

    pub fn set_textures(&mut self, _catalog: &TextureCatalog) -> Result<(), GpuError> {
        todo!()
    }

    /// `platform_windows` runs once the frame's textures are reconciled, updates ImGui's platform
    /// windows and returns the secondary viewports to draw alongside the main one.
    pub fn draw_imgui(
        &mut self, _frame: &Frame<'_>, _pending: PendingFrame<'_>,
        _platform_windows: impl FnMut(&mut ReconciledFrame<'_>) -> Vec<SecondaryViewport>,
    ) -> Result<Option<(usize, PickRequest, PickResult)>, GpuError> {
        todo!()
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
}
