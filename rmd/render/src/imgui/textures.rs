use std::collections::{HashMap, HashSet};

use ash::vk;
use dear_imgui_rs::{
    TextureId,
    render::{SnapshotTextureId, TextureFeedback, TextureOp, TextureRequest, TextureUploadIdentity, TextureUploadRect},
    texture::{TextureFormat, get_format_bytes_per_pixel},
};
use gir::Access;

use super::{FIRST_MINTED_TEXTURE, map_view_texture_index, sprite_texture_index};
use crate::{
    device::{Device, TextureUpload},
    error::GpuError,
};

pub(super) struct Textures {
    textures: HashMap<TextureId, Texture>,
    minted: HashMap<SnapshotTextureId, TextureId>,
    retired: HashSet<SnapshotTextureId>,
    next_texture: u64,
    discarded: Vec<gir::Image>,
}

struct Texture {
    image: gir::Image,
    extent: vk::Extent2D,
    format: TextureFormat,
    uploaded: bool,
    upload: Option<TextureUploadIdentity>,
}

struct Upload {
    texture: TextureId,
    pixels: Vec<u8>,
    offset: vk::Offset2D,
    extent: vk::Extent2D,
}

// one poll's effects, applied once every request is answered
struct Poll<'a> {
    device: &'a Device,
    uploads: Vec<Upload>,
    committed: Vec<(TextureId, TextureUploadIdentity)>,
}

impl Textures {
    pub(super) fn new() -> Self {
        Self {
            textures: HashMap::new(),
            minted: HashMap::new(),
            retired: HashSet::new(),
            next_texture: FIRST_MINTED_TEXTURE,
            discarded: Vec::new(),
        }
    }

    pub(super) fn get(&self, id: TextureId) -> Option<gir::Image> {
        self.textures.get(&id).map(|texture| texture.image)
    }

    pub(super) fn poll(
        &mut self, device: &mut Device, requests: &[TextureRequest],
    ) -> Result<Vec<TextureFeedback>, GpuError> {
        let mut poll = Poll {
            device,
            uploads: Vec::new(),
            committed: Vec::new(),
        };
        let mut feedback = Vec::with_capacity(requests.len());
        for request in requests {
            let reply = match request.operation() {
                TextureOp::Create {
                    format,
                    width,
                    height,
                    row_pitch,
                    pixels,
                } => self.create(&mut poll, request, *format, extent(*width, *height), *row_pitch, pixels)?,
                TextureOp::Update {
                    format,
                    width,
                    height,
                    rects,
                } => self.update(&mut poll, request, *format, extent(*width, *height), rects)?,
                TextureOp::Destroy => self.destroy(request)?,
            };
            feedback.push(reply);
        }

        let Poll { uploads, committed, .. } = poll;
        self.upload(device, &uploads)?;

        for (id, identity) in committed {
            if let Some(texture) = self.textures.get_mut(&id) {
                texture.upload = Some(identity);
            }
        }

        if !self.discarded.is_empty() {
            device.wait_idle()?;
            self.free_discarded(device);
        }

        Ok(feedback)
    }

    pub(super) fn reset(&mut self, device: &Device) -> Result<(), GpuError> {
        device.wait_idle()?;

        self.discarded
            .extend(self.textures.drain().map(|(_, texture)| texture.image));
        self.free_discarded(device);
        self.minted.clear();
        self.retired.clear();

        Ok(())
    }

    fn upload(&mut self, device: &mut Device, uploads: &[Upload]) -> Result<(), GpuError> {
        // a texture gone since its upload was queued may be freed already
        let batch = uploads
            .iter()
            .filter_map(|upload| {
                let texture = self.textures.get(&upload.texture)?;
                let current = match texture.uploaded {
                    true => Access::FRAGMENT_SAMPLED,
                    false => Access::NONE,
                };

                Some(TextureUpload {
                    image: texture.image,
                    pixels: &upload.pixels,
                    offset: upload.offset,
                    extent: upload.extent,
                    current,
                    resting: Access::FRAGMENT_SAMPLED,
                })
            })
            .collect::<Vec<_>>();
        if batch.is_empty() {
            return Ok(());
        }

        device.upload_textures(&batch)?;

        for upload in uploads {
            if let Some(texture) = self.textures.get_mut(&upload.texture) {
                texture.uploaded = true;
            }
        }

        Ok(())
    }

    fn free_discarded(&mut self, device: &Device) {
        for image in self.discarded.drain(..) {
            device.free_image(image);
        }
    }

    fn create(
        &mut self, poll: &mut Poll<'_>, request: &TextureRequest, format: TextureFormat, extent: vk::Extent2D,
        row_pitch: usize, pixels: &[u8],
    ) -> Result<TextureFeedback, GpuError> {
        let snapshot = request.texture();
        if self.retired.contains(&snapshot) || extent.width == 0 || extent.height == 0 {
            return Ok(request.superseded());
        }

        let identity = request
            .upload_identity()
            .ok_or_else(|| GpuError::ImGui("a texture create request had no upload identity".to_string()))?;
        if let Some(&id) = self.minted.get(&snapshot)
            && self
                .textures
                .get(&id)
                .is_some_and(|texture| texture.upload == Some(identity))
        {
            return request.uploaded(id).map_err(imgui_error);
        }

        let pixels = rows(format, extent, row_pitch, pixels)?;
        let id = self.mint(poll, snapshot, extent, format)?;
        poll.uploads.push(Upload {
            texture: id,
            pixels,
            offset: vk::Offset2D::default(),
            extent,
        });
        poll.committed.push((id, identity));

        request.uploaded(id).map_err(imgui_error)
    }

    fn update(
        &mut self, poll: &mut Poll<'_>, request: &TextureRequest, format: TextureFormat, extent: vk::Extent2D,
        rects: &[TextureUploadRect],
    ) -> Result<TextureFeedback, GpuError> {
        let snapshot = request.texture();
        if self.retired.contains(&snapshot) {
            return Ok(request.superseded());
        }

        let Some(&id) = self.minted.get(&snapshot) else {
            return Ok(request.retry());
        };
        let Some(texture) = self.textures.get(&id) else {
            return Ok(request.retry());
        };

        let identity = request
            .upload_identity()
            .ok_or_else(|| GpuError::ImGui("a texture update request had no upload identity".to_string()))?;
        if texture.upload == Some(identity) {
            return request.uploaded(id).map_err(imgui_error);
        }

        if texture.format != format || texture.extent != extent {
            return Err(GpuError::TextureUpdateMismatch);
        }

        for patch in rects {
            poll.uploads.push(patch_upload(id, format, texture.extent, patch)?);
        }

        poll.committed.push((id, identity));

        request.uploaded(id).map_err(imgui_error)
    }

    fn destroy(&mut self, request: &TextureRequest) -> Result<TextureFeedback, GpuError> {
        let snapshot = request.texture();
        self.retired.insert(snapshot);

        if let Some(id) = self.minted.remove(&snapshot)
            && let Some(texture) = self.textures.remove(&id)
        {
            self.discarded.push(texture.image);
        }

        request.destroyed().map_err(imgui_error)
    }

    fn mint(
        &mut self, poll: &mut Poll<'_>, snapshot: SnapshotTextureId, extent: vk::Extent2D, format: TextureFormat,
    ) -> Result<TextureId, GpuError> {
        let id = TextureId::new(self.next_texture);
        if sprite_texture_index(id).is_some() || map_view_texture_index(id).is_some() {
            return Err(GpuError::TextureIdExhausted);
        }

        self.next_texture = self.next_texture.checked_add(1).ok_or(GpuError::TextureIdExhausted)?;

        let image = poll
            .device
            .create_image(extent, gir::Format::RGBA8_SRGB, &format!("imgui texture {}", id.id()))?;
        self.textures.insert(
            id,
            Texture {
                image,
                extent,
                format,
                uploaded: false,
                upload: None,
            },
        );

        if let Some(previous) = self.minted.insert(snapshot, id)
            && let Some(texture) = self.textures.remove(&previous)
        {
            self.discarded.push(texture.image);
        }

        Ok(id)
    }
}

fn extent(width: u32, height: u32) -> vk::Extent2D {
    vk::Extent2D { width, height }
}

fn imgui_error(error: impl std::fmt::Display) -> GpuError {
    GpuError::ImGui(error.to_string())
}

fn patch_upload(
    texture: TextureId, format: TextureFormat, target: vk::Extent2D, patch: &TextureUploadRect,
) -> Result<Upload, GpuError> {
    let extent = validate_patch(target, patch)?;
    let pixels = rows(format, extent, patch.row_pitch, &patch.data)?;

    Ok(Upload {
        texture,
        pixels,
        offset: vk::Offset2D {
            x: i32::from(patch.rect.x),
            y: i32::from(patch.rect.y),
        },
        extent,
    })
}

fn validate_patch(target: vk::Extent2D, patch: &TextureUploadRect) -> Result<vk::Extent2D, GpuError> {
    let extent = vk::Extent2D {
        width: u32::from(patch.rect.w),
        height: u32::from(patch.rect.h),
    };
    let right = u32::from(patch.rect.x)
        .checked_add(extent.width)
        .ok_or(GpuError::TextureUpdateMismatch)?;
    let bottom = u32::from(patch.rect.y)
        .checked_add(extent.height)
        .ok_or(GpuError::TextureUpdateMismatch)?;
    if right > target.width || bottom > target.height {
        return Err(GpuError::TextureUpdateMismatch);
    }

    Ok(extent)
}

// packs imgui's padded rows into RGBA, widening Alpha8 coverage to white
fn rows(format: TextureFormat, extent: vk::Extent2D, row_pitch: usize, source: &[u8]) -> Result<Vec<u8>, GpuError> {
    let bytes = get_format_bytes_per_pixel(format);
    let width = usize::try_from(extent.width).map_err(|_| GpuError::TextureUploadTooLarge)?;
    let height = usize::try_from(extent.height).map_err(|_| GpuError::TextureUploadTooLarge)?;
    let packed = width.checked_mul(bytes).ok_or(GpuError::TextureUploadTooLarge)?;

    if row_pitch < packed {
        return Err(GpuError::TextureRowPitchTooSmall);
    }

    let output_len = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(GpuError::TextureUploadTooLarge)?;
    let mut out = Vec::with_capacity(output_len);

    for row in 0..height {
        let start = row.checked_mul(row_pitch).ok_or(GpuError::TextureUploadTooLarge)?;
        let end = start.checked_add(packed).ok_or(GpuError::TextureUploadTooLarge)?;
        let line = source.get(start..end).ok_or(GpuError::TextureRowPitchTooSmall)?;

        match format {
            TextureFormat::RGBA32 => out.extend_from_slice(line),
            TextureFormat::Alpha8 => {
                for coverage in line {
                    out.extend_from_slice(&[0xff, 0xff, 0xff, *coverage]);
                }
            },
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use dear_imgui_rs::texture::TextureRect;

    use super::*;

    #[test]
    fn a_loose_row_pitch_is_packed_down() {
        let extent = vk::Extent2D { width: 2, height: 2 };
        let source = [
            1, 2, 3, 4, 5, 6, 7, 8, 0xff, 0xff, 9, 10, 11, 12, 13, 14, 15, 16, 0xff, 0xff,
        ];
        let packed = rows(TextureFormat::RGBA32, extent, 10, &source).expect("packs");

        assert_eq!(packed, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    }

    #[test]
    fn coverage_is_widened_to_white() {
        let extent = vk::Extent2D { width: 2, height: 1 };
        let packed = rows(TextureFormat::Alpha8, extent, 2, &[0x00, 0x80]).expect("packs");

        assert_eq!(packed, vec![0xff, 0xff, 0xff, 0x00, 0xff, 0xff, 0xff, 0x80]);
    }

    #[test]
    fn a_row_pitch_narrower_than_a_row_is_refused() {
        let extent = vk::Extent2D { width: 4, height: 1 };

        assert_eq!(
            rows(TextureFormat::RGBA32, extent, 8, &[0; 16]),
            Err(GpuError::TextureRowPitchTooSmall)
        );
    }

    #[test]
    fn a_texture_patch_must_fit_its_target() {
        let target = vk::Extent2D { width: 16, height: 8 };
        let patch = TextureUploadRect {
            rect: TextureRect {
                x: 12,
                y: 2,
                w: 5,
                h: 4,
            },
            row_pitch: 20,
            data: vec![0; 80],
        };

        assert_eq!(validate_patch(target, &patch), Err(GpuError::TextureUpdateMismatch));
    }

    #[test]
    fn a_texture_patch_may_touch_the_target_edge() {
        let target = vk::Extent2D { width: 16, height: 8 };
        let patch = TextureUploadRect {
            rect: TextureRect {
                x: 12,
                y: 4,
                w: 4,
                h: 4,
            },
            row_pitch: 16,
            data: vec![0; 64],
        };

        assert_eq!(validate_patch(target, &patch), Ok(vk::Extent2D { width: 4, height: 4 }));
    }
}
