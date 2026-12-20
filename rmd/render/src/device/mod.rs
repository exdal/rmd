mod adapter;
mod bindless;
mod instance;
mod logical;
mod surface;
mod swapchain;
mod texture;

use std::{mem::ManuallyDrop, rc::Rc};

use ash::vk;
use gir::vulkan::{Queue, VulkanContext, VulkanContextInfo, VulkanFeature};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

pub use self::adapter::AdapterInfo;
use self::{
    adapter::{Adapter, Limits},
    instance::Instance,
    logical::LogicalDevice,
};
pub(crate) use self::{
    bindless::BindlessTable,
    surface::Surface,
    swapchain::Swapchain,
    texture::{Sampler, Texture, TextureUpload},
};
use crate::error::GpuError;

pub(crate) const FRAMES_IN_FLIGHT: u32 = 2;

pub struct Device {
    pub adapter: AdapterInfo,
    pub(crate) limits: Limits,
    gir: ManuallyDrop<Gir>,
    vulkan: ManuallyDrop<Vulkan>,
}

struct Gir {
    once: gir::Context,
    driver: gir::Driver,
    context: Rc<VulkanContext>,
}

// fields in drop order
struct Vulkan {
    physical: vk::PhysicalDevice,
    surface: Surface,
    logical: Rc<LogicalDevice>,
    instance: Rc<Instance>,
}

impl Device {
    pub fn new(window: RawWindowHandle, display: RawDisplayHandle) -> Result<Self, GpuError> {
        let instance = Rc::new(Instance::new(window)?);
        let adapter = Adapter::select(&instance)?;
        let logical = Rc::new(LogicalDevice::new(&instance, &adapter)?);
        let surface = Surface::new(&instance, window, display)?;
        let gir = Gir::new(&instance, &adapter, &logical)?;

        Ok(Self {
            adapter: adapter.info,
            limits: adapter.limits,
            gir: ManuallyDrop::new(gir),
            vulkan: ManuallyDrop::new(Vulkan {
                physical: adapter.handle,
                surface,
                logical,
                instance,
            }),
        })
    }

    pub(crate) fn surface(&self) -> &Surface {
        &self.vulkan.surface
    }

    pub(crate) fn create_swapchain(
        &self, surface: &Surface, size: [u32; 2], old: Option<&Swapchain>,
    ) -> Result<Swapchain, GpuError> {
        let vulkan = &*self.vulkan;

        Swapchain::new(
            &vulkan.instance,
            vulkan.physical,
            &vulkan.logical,
            &self.gir.context,
            surface,
            size,
            old,
        )
    }

    pub(crate) fn create_texture(
        &self, extent: vk::Extent2D, format: gir::Format, name: &str,
    ) -> Result<Texture, GpuError> {
        Texture::new(
            &self.vulkan.logical,
            &self.gir.context,
            &self.gir.driver,
            extent,
            format,
            name,
        )
    }

    pub(crate) fn create_sampler(&self, filter: vk::Filter) -> Result<Sampler, GpuError> {
        Sampler::new(&self.vulkan.logical, filter)
    }

    pub(crate) fn create_bindless_table(&self, count: u32) -> Result<BindlessTable, GpuError> {
        BindlessTable::new(&self.vulkan.logical, count, self.limits.is_update_after_bind)
    }

    pub(crate) fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<gir::SyncPoint, GpuError> {
        let once = &mut self.gir.once;
        let errors = once.stats().record_errors;
        let mut module = once.begin()?;
        let recorded = texture::record_uploads(&mut module, uploads);
        let submitted = recorded.and_then(|()| Ok(module.submit()?));
        check_record_errors(once, errors, "texture upload");

        Ok(submitted?.sync_point)
    }

    pub(crate) fn driver(&self) -> &gir::Driver {
        &self.gir.driver
    }

    pub(crate) fn wait_idle(&self) -> Result<(), GpuError> {
        self.gir.context.wait_idle()?;

        Ok(())
    }
}

impl Gir {
    fn new(instance: &Instance, adapter: &Adapter, logical: &LogicalDevice) -> Result<Self, GpuError> {
        let mut features =
            VulkanFeature::TIMELINE_SEMAPHORE | VulkanFeature::SYNCHRONIZATION_2 | VulkanFeature::BUFFER_DEVICE_ADDRESS;
        if instance.has_debug_utils() {
            features |= VulkanFeature::DEBUG_UTILS;
        }

        let info = VulkanContextInfo {
            instance: instance.handle(),
            physical_device: adapter.handle,
            device: logical.handle(),
            get_instance_proc_addr: instance.entry().static_fn().get_instance_proc_addr,
            graphics: Queue {
                queue: unsafe { logical.get_device_queue(adapter.graphics_family, 0) },
                family: adapter.graphics_family,
            },
            compute: None,
            transfer: None,
            features,
            execution_model: gir::ExecutionModel::DYNAMIC_RENDERING
                | gir::ExecutionModel::DESCRIPTOR_SETS
                | gir::ExecutionModel::BINDLESS,
            frames_in_flight: FRAMES_IN_FLIGHT,
        };
        let context = unsafe { VulkanContext::new(&info) }?;
        let driver = context.driver();
        let once = gir::Context::new(&driver)?;

        Ok(Self { once, driver, context })
    }

    fn shut_down(self) -> bool {
        let _ = self.context.wait_idle();
        drop(self.once);
        drop(self.driver);

        Rc::try_unwrap(self.context).is_ok()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let gir = unsafe { ManuallyDrop::take(&mut self.gir) };
        let vulkan = unsafe { ManuallyDrop::take(&mut self.vulkan) };
        if gir.shut_down() {
            drop(vulkan);
        } else {
            log::error!("gir is still in use as the device goes away, leaking the device");
            std::mem::forget(vulkan);
        }
    }
}

pub(crate) fn check_record_errors(context: &gir::Context, before: u64, what: &str) {
    let errors = context.stats().record_errors.saturating_sub(before);
    if errors > 0 {
        log::error!("gir: {what} had {errors} recording errors");
        debug_assert!(errors == 0, "gir: {what} had {errors} recording errors");
    }
}
