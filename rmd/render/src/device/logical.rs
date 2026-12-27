use std::ops::Deref;

use ash::{ext, khr, vk};

use super::{adapter::Adapter, instance::Instance};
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
        if adapter.api_version < vk::API_VERSION_1_2 {
            extensions.push(ext::descriptor_indexing::NAME.as_ptr());
        }

        let mut indexing = vk::PhysicalDeviceDescriptorIndexingFeatures::default()
            .runtime_descriptor_array(true)
            .shader_sampled_image_array_non_uniform_indexing(true)
            .descriptor_binding_sampled_image_update_after_bind(adapter.limits.is_update_after_bind);
        let mut timeline = vk::PhysicalDeviceTimelineSemaphoreFeatures::default().timeline_semaphore(true);
        let mut synchronization = vk::PhysicalDeviceSynchronization2Features::default().synchronization2(true);
        let mut rendering = vk::PhysicalDeviceDynamicRenderingFeatures::default().dynamic_rendering(true);
        let mut features = vk::PhysicalDeviceFeatures2::default()
            .features(vk::PhysicalDeviceFeatures::default().independent_blend(true))
            .push_next(&mut indexing);
        // every device of these versions has the features, and gir does without them on older ones
        if adapter.api_version >= vk::API_VERSION_1_2 {
            features = features.push_next(&mut timeline);
        }

        if adapter.api_version >= vk::API_VERSION_1_3 {
            features = features.push_next(&mut synchronization).push_next(&mut rendering);
        }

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
