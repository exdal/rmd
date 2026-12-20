use ash::vk;
use gir::{Access, BufferImageCopy, Domain, Extent3D, Offset3D, vulkan::VulkanContext};

use super::logical::LogicalDevice;
use crate::error::GpuError;

// a sampled 2d image and the view the bindless table binds
#[derive(Clone, Copy)]
pub(crate) struct Texture {
    pub(crate) image: gir::Image,
    pub(crate) view: vk::ImageView,
}

pub(crate) struct TextureUpload<'a> {
    pub(crate) image: gir::Image,
    pub(crate) pixels: &'a [u8],
    pub(crate) offset: vk::Offset2D,
    pub(crate) extent: vk::Extent2D,
    // NONE for an image that holds nothing yet
    pub(crate) current: Access,
    pub(crate) resting: Access,
}

impl Texture {
    pub(super) fn new(
        logical: &LogicalDevice, context: &VulkanContext, driver: &gir::Driver, extent: vk::Extent2D,
        format: gir::Format, name: &str,
    ) -> Result<Self, GpuError> {
        let image = allocate_image(driver, extent, format, name)?;
        let info = vk::ImageViewCreateInfo::default()
            .image(gir::vulkan::image_handle(&image))
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(context.format(format))
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .level_count(1)
                    .layer_count(1),
            );
        let view = unsafe { logical.create_image_view(&info, None) }
            .inspect_err(|_| gir::Allocator::persistent(driver).free_image(image))?;

        Ok(Self { image, view })
    }

    pub(super) fn destroy(self, logical: &LogicalDevice, driver: &gir::Driver) {
        unsafe { logical.destroy_image_view(self.view, None) };
        gir::Allocator::persistent(driver).free_image(self.image);
    }
}

pub(super) fn create_sampler(logical: &LogicalDevice, filter: vk::Filter) -> Result<vk::Sampler, GpuError> {
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(filter)
        .min_filter(filter)
        .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .max_lod(vk::LOD_CLAMP_NONE);
    let sampler = unsafe { logical.create_sampler(&info, None) }?;

    Ok(sampler)
}

pub(super) fn allocate_image(
    driver: &gir::Driver, extent: vk::Extent2D, format: gir::Format, name: &str,
) -> Result<gir::Image, GpuError> {
    let image = gir::Allocator::persistent(driver).allocate_image(&gir::ImageInfo {
        extent: Extent3D::new(extent.width, extent.height, 1),
        format,
        usage: gir::ImageUsage::SAMPLED | gir::ImageUsage::TRANSFER_DST,
        location: gir::MemoryLocation::GPU_ONLY,
        name: Some(name),
        ..Default::default()
    })?;

    Ok(image)
}

pub(super) fn record_uploads(module: &mut gir::Module<'_>, uploads: &[TextureUpload<'_>]) -> Result<(), GpuError> {
    let total = uploads
        .iter()
        .try_fold(0usize, |total, upload| total.checked_add(upload.pixels.len()))
        .ok_or(GpuError::TextureUploadTooLarge)?;

    let buffer = module.frame_allocator().allocate_buffer(&gir::BufferInfo {
        size: total.max(1) as u64,
        usage: gir::BufferUsage::TRANSFER_SRC,
        location: gir::MemoryLocation::CPU_TO_GPU,
        name: Some("texture staging"),
        ..Default::default()
    })?;
    let mapped = buffer.mapped_ptr().ok_or(gir::Error::NotMapped)?;
    let bytes = unsafe { std::slice::from_raw_parts_mut(mapped.as_ptr(), total) };
    let source = module.import_buffer(&buffer, Access::HOST_WRITE);

    let mut written: Vec<(gir::Image, gir::ValueId, Access)> = Vec::new();
    let mut offset = 0;
    for upload in uploads {
        bytes[offset..][..upload.pixels.len()].copy_from_slice(upload.pixels);

        let region = BufferImageCopy {
            buffer_offset: offset as u64,
            image_offset: Offset3D::new(upload.offset.x, upload.offset.y, 0),
            image_extent: Extent3D::new(upload.extent.width, upload.extent.height, 1),
            mip_level: 0,
            base_layer: 0,
            layer_count: 1,
            aspect: gir::Aspect::COLOR,
            ..Default::default()
        };
        let destination = match written.iter().find(|(image, ..)| *image == upload.image) {
            Some(&(_, value, _)) => value,
            None => {
                let value = module.import_image(&upload.image, upload.current);
                written.push((upload.image, value, upload.resting));

                value
            },
        };
        module.copy_buffer_to_image_region(source, destination, &region);

        offset += upload.pixels.len();
    }

    for (_, value, resting) in written {
        module.export(value, resting, Domain::GRAPHICS);
    }

    Ok(())
}
