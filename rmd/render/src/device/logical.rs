use std::ops::Deref;

use ash::{khr, vk};

use super::{
    adapter::Adapter,
    instance::{Instance, has_extension},
};
use crate::error::GpuError;

pub(super) struct LogicalDevice {
    device: ash::Device,
    swapchain: khr::swapchain::Device,
}

impl LogicalDevice {
    pub(super) fn new(instance: &Instance, adapter: &Adapter) -> Result<Self, GpuError> {
        let families = unsafe { instance.get_physical_device_queue_family_properties(adapter.handle) };
        let priorities = [1.0_f32];
        let queues = (0..families.len() as u32)
            .map(|index| {
                vk::DeviceQueueCreateInfo::default()
                    .queue_family_index(index)
                    .queue_priorities(&priorities)
            })
            .collect::<Vec<_>>();

        let mut extensions = vec![khr::swapchain::NAME.as_ptr()];
        let available = unsafe { instance.enumerate_device_extension_properties(adapter.handle) }?;
        if has_extension(&available, khr::push_descriptor::NAME) {
            extensions.push(khr::push_descriptor::NAME.as_ptr());
        }

        let mut vk13 = vk::PhysicalDeviceVulkan13Features::default()
            .synchronization2(true)
            .dynamic_rendering(true)
            .shader_demote_to_helper_invocation(true);
        let mut vk12 = vk::PhysicalDeviceVulkan12Features::default()
            .timeline_semaphore(true)
            .buffer_device_address(true)
            .scalar_block_layout(true)
            .runtime_descriptor_array(true)
            .shader_sampled_image_array_non_uniform_indexing(true)
            .descriptor_binding_sampled_image_update_after_bind(adapter.limits.is_update_after_bind);
        let mut vk11 = vk::PhysicalDeviceVulkan11Features::default()
            .variable_pointers(true)
            .variable_pointers_storage_buffer(true)
            .shader_draw_parameters(true);
        let mut features = vk::PhysicalDeviceFeatures2::default()
            .features(vk::PhysicalDeviceFeatures::default().independent_blend(true))
            .push_next(&mut vk11)
            .push_next(&mut vk12)
            .push_next(&mut vk13);

        let create_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(&extensions)
            .push_next(&mut features);

        let device = unsafe { instance.create_device(adapter.handle, &create_info, None) }?;

        let swapchain = khr::swapchain::Device::new(instance, &device);

        Ok(Self { device, swapchain })
    }

    pub(super) fn swapchain_loader(&self) -> &khr::swapchain::Device {
        &self.swapchain
    }
}

impl Deref for LogicalDevice {
    type Target = ash::Device;

    fn deref(&self) -> &ash::Device {
        &self.device
    }
}

impl Drop for LogicalDevice {
    fn drop(&mut self) {
        unsafe { self.device.destroy_device(None) };
    }
}
