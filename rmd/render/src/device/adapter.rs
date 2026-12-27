use ash::{ext, khr, vk};

use super::instance::{Instance, MINIMUM_API, has_extension};
use crate::error::{GpuError, RejectedDevice, Shortfall};

#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub name: String,
    pub driver: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) max_bindless_textures: u32,
    pub(crate) max_compute_work_group_count_x: u32,
    pub(crate) max_image_dimension_2d: u32,
    pub(crate) is_update_after_bind: bool,
}

pub(super) struct Adapter {
    pub(super) handle: vk::PhysicalDevice,
    pub(super) api_version: u32,
    pub(super) graphics_family: u32,
    pub(super) limits: Limits,
    pub(super) info: AdapterInfo,
}

impl Adapter {
    pub(super) fn select(instance: &Instance) -> Result<Self, GpuError> {
        let devices = unsafe { instance.enumerate_physical_devices() }?;

        let mut candidates = Vec::new();
        let mut rejected = Vec::new();
        for handle in devices {
            let properties = unsafe { instance.get_physical_device_properties(handle) };
            match Self::inspect(instance, handle, &properties) {
                Ok(adapter) => candidates.push((properties, adapter)),
                Err(shortfalls) => {
                    let device = RejectedDevice {
                        name: device_name(&properties),
                        shortfalls,
                    };
                    log::info!("gpu rejected: {device}");
                    rejected.push(device);
                },
            }
        }

        candidates.sort_by_key(|(properties, _)| {
            (
                properties.device_type != vk::PhysicalDeviceType::DISCRETE_GPU,
                properties.device_type.as_raw(),
            )
        });

        let (properties, adapter) = candidates
            .into_iter()
            .next()
            .ok_or(GpuError::NoSuitableDevice(rejected))?;
        log::info!(
            "gpu: {} ({:?}, driver {:#x}), {} bindless textures, update after bind: {}",
            adapter.info.name,
            properties.device_type,
            properties.driver_version,
            adapter.limits.max_bindless_textures,
            adapter.limits.is_update_after_bind,
        );

        let memory = unsafe { instance.get_physical_device_memory_properties(adapter.handle) };
        for (index, heap) in memory.memory_heaps[..memory.memory_heap_count as usize]
            .iter()
            .enumerate()
        {
            log::info!(
                "memory heap {index}: {} MiB, {:?}",
                heap.size / (1024 * 1024),
                heap.flags
            );
        }

        for (index, memory_type) in memory.memory_types[..memory.memory_type_count as usize]
            .iter()
            .enumerate()
        {
            log::info!(
                "memory type {index}: {:?}, heap {}",
                memory_type.property_flags,
                memory_type.heap_index
            );
        }

        Ok(adapter)
    }

    fn inspect(
        instance: &Instance, handle: vk::PhysicalDevice, properties: &vk::PhysicalDeviceProperties,
    ) -> Result<Self, Vec<Shortfall>> {
        // the feature and property queries below are core since Vulkan 1.1
        if properties.api_version < MINIMUM_API {
            return Err(vec![Shortfall::ApiVersion {
                found: properties.api_version,
            }]);
        }

        let mut shortfalls = Vec::new();
        let extensions = match unsafe { instance.enumerate_device_extension_properties(handle) } {
            Ok(extensions) => {
                if !has_extension(&extensions, khr::swapchain::NAME) {
                    shortfalls.push(Shortfall::NoSwapchain);
                }

                extensions
            },
            Err(e) => {
                shortfalls.push(Shortfall::ExtensionQueryFailed(e));

                Vec::new()
            },
        };

        // both are core since Vulkan 1.2, without them their structs stay zeroed
        let is_vulkan_1_2 = properties.api_version >= vk::API_VERSION_1_2;
        let has_descriptor_indexing = is_vulkan_1_2 || has_extension(&extensions, ext::descriptor_indexing::NAME);
        let has_driver_properties = is_vulkan_1_2 || has_extension(&extensions, khr::driver_properties::NAME);

        let mut indexing = vk::PhysicalDeviceDescriptorIndexingFeatures::default();
        let mut features = vk::PhysicalDeviceFeatures2::default();
        if has_descriptor_indexing {
            features = features.push_next(&mut indexing);
        }

        unsafe { instance.get_physical_device_features2(handle, &mut features) };
        if features.features.independent_blend == vk::FALSE {
            shortfalls.push(Shortfall::MissingFeature("independentBlend"));
        }

        if indexing.runtime_descriptor_array == vk::FALSE {
            shortfalls.push(Shortfall::MissingFeature("runtimeDescriptorArray"));
        }

        if indexing.shader_sampled_image_array_non_uniform_indexing == vk::FALSE {
            shortfalls.push(Shortfall::MissingFeature("shaderSampledImageArrayNonUniformIndexing"));
        }

        let is_update_after_bind = indexing.descriptor_binding_sampled_image_update_after_bind == vk::TRUE;

        let mut indexing_properties = vk::PhysicalDeviceDescriptorIndexingProperties::default();
        let mut driver_properties = vk::PhysicalDeviceDriverProperties::default();
        let mut properties2 = vk::PhysicalDeviceProperties2::default();
        if has_descriptor_indexing {
            properties2 = properties2.push_next(&mut indexing_properties);
        }

        if has_driver_properties {
            properties2 = properties2.push_next(&mut driver_properties);
        }

        unsafe { instance.get_physical_device_properties2(handle, &mut properties2) };

        let families = unsafe { instance.get_physical_device_queue_family_properties(handle) };
        let graphics_family = families
            .iter()
            .position(|family| {
                family
                    .queue_flags
                    .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
            })
            .map(|index| index as u32);
        if graphics_family.is_none() {
            shortfalls.push(Shortfall::NoGraphicsComputeQueue);
        }

        let limits = properties.limits;
        let max_bindless_textures = bindless_texture_limit(&limits, &indexing_properties, is_update_after_bind);
        if max_bindless_textures == 0 {
            shortfalls.push(Shortfall::NoBindlessTextures);
        }

        let Some(graphics_family) = graphics_family.filter(|_| shortfalls.is_empty()) else {
            return Err(shortfalls);
        };

        Ok(Self {
            handle,
            api_version: properties.api_version,
            graphics_family,
            limits: Limits {
                max_bindless_textures,
                max_compute_work_group_count_x: limits.max_compute_work_group_count[0],
                max_image_dimension_2d: limits.max_image_dimension2_d,
                is_update_after_bind,
            },
            info: AdapterInfo {
                name: device_name(properties),
                driver: driver_string(&driver_properties),
            },
        })
    }
}

fn bindless_texture_limit(
    limits: &vk::PhysicalDeviceLimits, indexing: &vk::PhysicalDeviceDescriptorIndexingProperties,
    is_update_after_bind: bool,
) -> u32 {
    if is_update_after_bind {
        return indexing
            .max_per_stage_descriptor_update_after_bind_sampled_images
            .min(indexing.max_descriptor_set_update_after_bind_sampled_images)
            .min(indexing.max_per_stage_descriptor_update_after_bind_samplers)
            .min(indexing.max_descriptor_set_update_after_bind_samplers)
            .min(indexing.max_per_stage_update_after_bind_resources.saturating_sub(1));
    }

    limits
        .max_per_stage_descriptor_sampled_images
        .min(limits.max_descriptor_set_sampled_images)
        .min(limits.max_per_stage_descriptor_samplers)
        .min(limits.max_descriptor_set_samplers)
        .min(limits.max_per_stage_resources.saturating_sub(1))
}

fn device_name(properties: &vk::PhysicalDeviceProperties) -> String {
    properties
        .device_name_as_c_str()
        .unwrap_or(c"unknown")
        .to_string_lossy()
        .into_owned()
}

fn driver_string(properties: &vk::PhysicalDeviceDriverProperties) -> String {
    let name = properties.driver_name_as_c_str().unwrap_or_default().to_string_lossy();
    if name.is_empty() {
        return "unknown driver".to_owned();
    }

    let info = properties.driver_info_as_c_str().unwrap_or_default().to_string_lossy();
    if info.is_empty() {
        return name.into_owned();
    }

    format!("{name} {info}")
}
