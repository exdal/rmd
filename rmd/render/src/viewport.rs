use std::{any::Any, ptr::NonNull, sync::Arc};

use ash::vk;
use dear_imgui_rs::render::DrawData;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use crate::{
    GpuError,
    device::{Device, Swapchain},
};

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
    /// works on my machine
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

    pub(crate) fn draw_data(&self) -> &DrawData {
        unsafe { self.draw_data.as_ref() }
    }
}

pub(crate) struct Viewports {
    targets: Vec<Target>,
    // windows whose target could not be built, left undrawn until their size changes
    failed: Vec<(u32, [u32; 2])>,
}

struct Target {
    id: u32,
    swapchain: Swapchain,
    surface: vk::SurfaceKHR,
    requested: [u32; 2],
    is_stale: bool,
    // owns the native window, so it must outlive the surface
    keepalive: Arc<dyn Any>,
}

impl Viewports {
    pub(crate) const fn new() -> Self {
        Self {
            targets: Vec::new(),
            failed: Vec::new(),
        }
    }

    pub(crate) fn sync(&mut self, device: &Device, viewports: &[SecondaryViewport]) -> Result<(), GpuError> {
        self.failed.retain(|&(id, size)| {
            viewports
                .iter()
                .any(|viewport| viewport.id == id && viewport.size == size)
        });
        let live = viewports
            .iter()
            .filter(|viewport| viewport.size[0] > 0 && viewport.size[1] > 0)
            .filter(|viewport| !self.failed.contains(&(viewport.id, viewport.size)))
            .collect::<Vec<_>>();
        let is_changed = self.targets.len() != live.len()
            || self.targets.iter().zip(&live).any(|(target, viewport)| {
                target.id != viewport.id || target.is_stale || target.requested != viewport.size
            });

        if !is_changed {
            return Ok(());
        }

        device.wait_idle()?;

        let mut previous = std::mem::take(&mut self.targets);
        for viewport in live {
            let built = match previous.iter().position(|target| target.id == viewport.id) {
                Some(index) => {
                    let mut target = previous.swap_remove(index);
                    let recreated = if target.is_stale || target.requested != viewport.size {
                        target.recreate(device, viewport.size)
                    } else {
                        Ok(())
                    };

                    match recreated {
                        Ok(()) => Ok(target),
                        Err(error) => {
                            target.destroy(device);

                            Err(error)
                        },
                    }
                },
                None => Target::create(device, viewport),
            };

            match built {
                Ok(target) => self.targets.push(target),
                Err(error) => {
                    log::error!("imgui window {:#x} is not drawn: {error}", viewport.id);
                    self.failed.push((viewport.id, viewport.size));
                },
            }
        }

        for target in previous {
            target.destroy(device);
        }

        Ok(())
    }

    pub(crate) fn mark_stale(&mut self) {
        for target in &mut self.targets {
            target.is_stale = true;
        }
    }

    pub(crate) fn release(&mut self, device: &Device) {
        for target in self.targets.drain(..) {
            target.destroy(device);
        }

        self.failed.clear();
    }

    pub(crate) fn targets(&self) -> impl Iterator<Item = (u32, &Swapchain)> {
        self.targets.iter().map(|target| (target.id, &target.swapchain))
    }
}

impl Target {
    fn create(device: &Device, viewport: &SecondaryViewport) -> Result<Self, GpuError> {
        let surface = device.create_surface(viewport.window, viewport.display)?;
        let swapchain = device
            .create_swapchain(surface, viewport.size, None)
            .inspect_err(|_| device.destroy_surface(surface))?;

        Ok(Self {
            id: viewport.id,
            swapchain,
            surface,
            requested: viewport.size,
            is_stale: false,
            keepalive: Arc::clone(&viewport.keepalive),
        })
    }

    fn recreate(&mut self, device: &Device, size: [u32; 2]) -> Result<(), GpuError> {
        let swapchain = device.create_swapchain(self.surface, size, Some(&self.swapchain))?;
        device.destroy_swapchain(self.swapchain);
        self.swapchain = swapchain;
        self.requested = size;
        self.is_stale = false;

        Ok(())
    }

    fn destroy(self, device: &Device) {
        device.destroy_swapchain(self.swapchain);
        device.destroy_surface(self.surface);
        drop(self.keepalive);
    }
}
