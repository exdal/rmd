use std::{ffi::CStr, rc::Rc};

use ash::{ext, khr, vk};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use super::instance::Instance;
use crate::error::GpuError;

pub(crate) struct Surface {
    raw: vk::SurfaceKHR,
    instance: Rc<Instance>,
}

impl Surface {
    pub(super) fn new(
        instance: &Rc<Instance>, window: RawWindowHandle, display: RawDisplayHandle,
    ) -> Result<Self, GpuError> {
        let entry = instance.entry();
        let raw = unsafe {
            match (window, display) {
                (RawWindowHandle::Win32(window), _) => khr::win32_surface::Instance::new(entry, instance)
                    .create_win32_surface(
                        &vk::Win32SurfaceCreateInfoKHR::default()
                            .hinstance(window.hinstance.map_or(0, |h| h.get()))
                            .hwnd(window.hwnd.get()),
                        None,
                    )?,

                (RawWindowHandle::Wayland(window), RawDisplayHandle::Wayland(display)) => {
                    khr::wayland_surface::Instance::new(entry, instance).create_wayland_surface(
                        &vk::WaylandSurfaceCreateInfoKHR::default()
                            .display(display.display.as_ptr())
                            .surface(window.surface.as_ptr()),
                        None,
                    )?
                },

                (RawWindowHandle::Xlib(window), RawDisplayHandle::Xlib(display)) => {
                    khr::xlib_surface::Instance::new(entry, instance).create_xlib_surface(
                        &vk::XlibSurfaceCreateInfoKHR::default()
                            .dpy(display.display.map_or(std::ptr::null_mut(), |d| d.as_ptr()))
                            .window(window.window),
                        None,
                    )?
                },

                (RawWindowHandle::Xcb(window), RawDisplayHandle::Xcb(display)) => {
                    khr::xcb_surface::Instance::new(entry, instance).create_xcb_surface(
                        &vk::XcbSurfaceCreateInfoKHR::default()
                            .connection(display.connection.map_or(std::ptr::null_mut(), |c| c.as_ptr()))
                            .window(window.window.get()),
                        None,
                    )?
                },

                #[cfg(target_os = "macos")]
                (RawWindowHandle::AppKit(window), _) => {
                    let layer = raw_window_metal::Layer::from_ns_view(window.ns_view);
                    ext::metal_surface::Instance::new(entry, instance).create_metal_surface(
                        &vk::MetalSurfaceCreateInfoEXT::default().layer(layer.as_ptr().as_ptr()),
                        None,
                    )?
                },

                _ => return Err(GpuError::UnsupportedWindow),
            }
        };

        Ok(Self {
            raw,
            instance: Rc::clone(instance),
        })
    }

    pub(super) fn raw(&self) -> vk::SurfaceKHR {
        self.raw
    }

    pub(super) fn extension(window: RawWindowHandle) -> Result<&'static CStr, GpuError> {
        match window {
            RawWindowHandle::Win32(_) => Ok(khr::win32_surface::NAME),
            RawWindowHandle::Wayland(_) => Ok(khr::wayland_surface::NAME),
            RawWindowHandle::Xlib(_) => Ok(khr::xlib_surface::NAME),
            RawWindowHandle::Xcb(_) => Ok(khr::xcb_surface::NAME),
            RawWindowHandle::AppKit(_) => Ok(ext::metal_surface::NAME),
            _ => Err(GpuError::UnsupportedWindow),
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { self.instance.surfaces().destroy_surface(self.raw, None) };
    }
}
