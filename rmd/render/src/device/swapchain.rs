use ash::{khr, vk};
use gir::vulkan::{SwapchainInfo, VulkanContext};

use super::{instance::Instance, logical::LogicalDevice};
use crate::error::GpuError;

#[derive(Clone, Copy)]
pub(crate) struct Swapchain {
    handle: vk::SwapchainKHR,
    image: gir::Swapchain,
    format: gir::Format,
    extent: vk::Extent2D,
}

impl Swapchain {
    pub(super) fn new(
        instance: &Instance, physical: vk::PhysicalDevice, logical: &LogicalDevice, context: &VulkanContext,
        surface: vk::SurfaceKHR, size: [u32; 2], old: Option<&Swapchain>,
    ) -> Result<Self, GpuError> {
        let loader = logical.swapchain_loader();
        let old = old.map_or(vk::SwapchainKHR::null(), |old| old.handle);
        let (handle, vk_format, extent) = create_handle(instance, physical, loader, surface, size, old)?;

        let (image, format) = context
            .vk_format_to_gir(vk_format)
            .ok_or(GpuError::Vulkan(vk::Result::ERROR_FORMAT_NOT_SUPPORTED))
            .and_then(|format| {
                let info = SwapchainInfo {
                    swapchain: handle,
                    format,
                    extent: extent.into(),
                    layer_count: 1,
                    usage: gir::ImageUsage::COLOR_ATTACHMENT | gir::ImageUsage::TRANSFER_DST,
                };

                Ok((context.import_swapchain(&info)?, format))
            })
            .inspect_err(|_| unsafe { loader.destroy_swapchain(handle, None) })?;

        Ok(Self {
            handle,
            image,
            format,
            extent,
        })
    }

    pub(super) fn destroy(self, logical: &LogicalDevice, context: &VulkanContext) {
        context.release_swapchain(self.image);
        unsafe { logical.swapchain_loader().destroy_swapchain(self.handle, None) };
    }

    pub(crate) fn extent(&self) -> vk::Extent2D {
        self.extent
    }

    pub(crate) fn acquire(&self, module: &mut gir::Module<'_>) -> gir::ValueId {
        module.acquire_next_image(&self.image, self.format, gir::Samples::TYPE_1, &self.extent.into())
    }
}

fn create_handle(
    instance: &Instance, physical: vk::PhysicalDevice, loader: &khr::swapchain::Device, surface: vk::SurfaceKHR,
    size: [u32; 2], old: vk::SwapchainKHR,
) -> Result<(vk::SwapchainKHR, vk::Format, vk::Extent2D), GpuError> {
    let surfaces = instance.surfaces();
    let capabilities = unsafe { surfaces.get_physical_device_surface_capabilities(physical, surface) }?;
    let formats = unsafe { surfaces.get_physical_device_surface_formats(physical, surface) }?;

    let mut image_count = capabilities.min_image_count.saturating_add(1);
    if capabilities.max_image_count > 0 {
        image_count = image_count.min(capabilities.max_image_count);
    }

    let extent = if capabilities.current_extent.width != u32::MAX {
        capabilities.current_extent
    } else {
        vk::Extent2D {
            width: size[0].clamp(capabilities.min_image_extent.width, capabilities.max_image_extent.width),
            height: size[1].clamp(
                capabilities.min_image_extent.height,
                capabilities.max_image_extent.height,
            ),
        }
    };

    let desired = [vk::Format::R8G8B8A8_SRGB, vk::Format::B8G8R8A8_SRGB];
    let surface_format = desired
        .iter()
        .find_map(|format| {
            formats
                .iter()
                .find(|available| {
                    available.format == *format && available.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
                })
                .copied()
        })
        .or_else(|| formats.first().copied())
        .ok_or(GpuError::Vulkan(vk::Result::ERROR_FORMAT_NOT_SUPPORTED))?;

    let create_info = vk::SwapchainCreateInfoKHR::default()
        .surface(surface)
        .min_image_count(image_count)
        .image_format(surface_format.format)
        .image_color_space(surface_format.color_space)
        .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST)
        .image_extent(extent)
        .image_array_layers(1)
        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
        .present_mode(vk::PresentModeKHR::FIFO)
        .pre_transform(capabilities.current_transform)
        .clipped(true)
        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
        .old_swapchain(old);
    let handle = unsafe { loader.create_swapchain(&create_info, None) }?;

    Ok((handle, surface_format.format, extent))
}
