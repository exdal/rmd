use std::{any::Any, ptr::NonNull, sync::Arc};

use dear_imgui_rs::render::DrawData;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

pub struct SecondaryViewport {
    id: u32,
    window: RawWindowHandle,
    display: RawDisplayHandle,
    size: [u32; 2],
    draw_data: NonNull<DrawData>,
    keepalive: Arc<dyn Any>,
}

impl SecondaryViewport {
    /// # Safety
    ///
    /// `draw_data` must stay valid until the `Renderer::draw_imgui` call that receives this
    /// viewport returns. `keepalive` must own the native window behind `window`, so the surface
    /// built on it never outlives it.
    pub unsafe fn new(
        id: u32, window: RawWindowHandle, display: RawDisplayHandle, size: [u32; 2], draw_data: NonNull<DrawData>,
        keepalive: Arc<dyn Any>,
    ) -> Self {
        Self {
            id,
            window,
            display,
            size,
            draw_data,
            keepalive,
        }
    }

    pub const fn id(&self) -> u32 {
        self.id
    }
}
