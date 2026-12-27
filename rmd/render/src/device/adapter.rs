use ash::{khr, vk};

use super::instance::{Instance, MINIMUM_API, has_extension};
use crate::error::{GpuError, RejectedDevice, Shortfall, format_version};

#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub name: String,
    pub driver: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) max_image_dimension_2d: u32,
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
            "gpu: {} ({:?}, driver {:#x}), Vulkan {}",
            adapter.info.name,
            properties.device_type,
            properties.driver_version,
            format_version(adapter.api_version),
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
        // the property query below is core since Vulkan 1.1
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

        let features = unsafe { instance.get_physical_device_features(handle) };
        if features.independent_blend == vk::FALSE {
            shortfalls.push(Shortfall::MissingFeature("independentBlend"));
        }

        // core since Vulkan 1.2, without it the struct stays zeroed
        let has_driver_properties =
            properties.api_version >= vk::API_VERSION_1_2 || has_extension(&extensions, khr::driver_properties::NAME);
        let mut driver_properties = vk::PhysicalDeviceDriverProperties::default();
        let mut properties2 = vk::PhysicalDeviceProperties2::default();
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

        let Some(graphics_family) = graphics_family.filter(|_| shortfalls.is_empty()) else {
            return Err(shortfalls);
        };

        let limits = properties.limits;

        Ok(Self {
            handle,
            api_version: properties.api_version,
            graphics_family,
            limits: Limits {
                max_image_dimension_2d: limits.max_image_dimension2_d,
            },
            info: AdapterInfo {
                name: device_name(properties),
                driver: driver_string(&driver_properties),
            },
        })
    }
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
