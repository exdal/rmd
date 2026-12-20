use std::rc::Rc;

use ash::vk;
use gir::{Access, BufferImageCopy, Domain, Extent3D, Offset3D, vulkan::VulkanContext};

use super::logical::LogicalDevice;
use crate::error::GpuError;

pub(crate) const SHEET_RESTING: Access = Access::FRAGMENT_SAMPLED.union(Access::COMPUTE_SAMPLED);

// a sampled 2d image and the view the bindless table binds
pub(crate) struct Texture {
    image: gir::Image,
    view: vk::ImageView,
    driver: gir::Driver,
    logical: Rc<LogicalDevice>,
}

pub(crate) struct Sampler {
    raw: vk::Sampler,
    logical: Rc<LogicalDevice>,
}

pub(crate) struct TextureUpload<'a> {
    pub(crate) texture: &'a Texture,
    pub(crate) pixels: &'a [u8],
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Texture {
    pub(super) fn new(
        logical: &Rc<LogicalDevice>, context: &VulkanContext, driver: &gir::Driver, extent: vk::Extent2D,
        format: gir::Format, name: &str,
    ) -> Result<Self, GpuError> {
        let image = gir::Allocator::persistent(driver).allocate_image(&gir::ImageInfo {
            extent: Extent3D::new(extent.width, extent.height, 1),
            format,
            usage: gir::ImageUsage::SAMPLED | gir::ImageUsage::TRANSFER_DST,
            location: gir::MemoryLocation::GPU_ONLY,
            name: Some(name),
            ..Default::default()
        })?;
        // owns the image already, so a failed view frees it
        let mut texture = Self {
            image,
            view: vk::ImageView::null(),
            driver: driver.clone(),
            logical: Rc::clone(logical),
        };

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
        texture.view = unsafe { logical.create_image_view(&info, None) }?;

        Ok(texture)
    }

    pub(crate) fn view(&self) -> vk::ImageView {
        self.view
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        unsafe { self.logical.destroy_image_view(self.view, None) };
        gir::Allocator::persistent(&self.driver).free_image(self.image);
    }
}

impl Sampler {
    pub(super) fn new(logical: &Rc<LogicalDevice>, filter: vk::Filter) -> Result<Self, GpuError> {
        let info = vk::SamplerCreateInfo::default()
            .mag_filter(filter)
            .min_filter(filter)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod(vk::LOD_CLAMP_NONE);
        let raw = unsafe { logical.create_sampler(&info, None) }?;

        Ok(Self {
            raw,
            logical: Rc::clone(logical),
        })
    }

    pub(crate) fn raw(&self) -> vk::Sampler {
        self.raw
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        unsafe { self.logical.destroy_sampler(self.raw, None) };
    }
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
        name: Some("sprite texture staging"),
        ..Default::default()
    })?;
    let mapped = buffer.mapped_ptr().ok_or(gir::Error::NotMapped)?;
    let bytes = unsafe { std::slice::from_raw_parts_mut(mapped.as_ptr(), total) };
    let source = module.import_buffer(&buffer, Access::HOST_WRITE);

    let mut offset = 0;
    for upload in uploads {
        bytes[offset..][..upload.pixels.len()].copy_from_slice(upload.pixels);

        let region = BufferImageCopy {
            buffer_offset: offset as u64,
            image_offset: Offset3D::new(0, 0, 0),
            image_extent: Extent3D::new(upload.width, upload.height, 1),
            mip_level: 0,
            base_layer: 0,
            layer_count: 1,
            aspect: gir::Aspect::COLOR,
            ..Default::default()
        };
        // a new image holds nothing worth keeping
        let destination = module.import_image(&upload.texture.image, Access::NONE);
        module.copy_buffer_to_image_region(source, destination, &region);
        module.export(destination, SHEET_RESTING, Domain::GRAPHICS);

        offset += upload.pixels.len();
    }

    Ok(())
}
