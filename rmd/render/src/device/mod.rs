mod adapter;
mod instance;
mod logical;
mod surface;
mod swapchain;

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
pub(crate) use self::{surface::Surface, swapchain::Swapchain};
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
    logical: LogicalDevice,
    instance: Rc<Instance>,
}

impl Device {
    pub fn new(window: RawWindowHandle, display: RawDisplayHandle) -> Result<Self, GpuError> {
        let instance = Rc::new(Instance::new(window)?);
        let adapter = Adapter::select(&instance)?;
        let logical = LogicalDevice::new(&instance, &adapter)?;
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
