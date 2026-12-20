mod draw;
mod textures;

use ash::vk;
use dear_imgui_rs::{
    TextureId,
    render::{DrawCmd, DrawData, TextureFeedback, TextureRequest},
};

pub(crate) use self::draw::DrawList;
use self::textures::Textures;
use crate::{device::Device, error::GpuError, shaders};

const FIRST_MINTED_TEXTURE: u64 = 2;
const MAP_VIEW_TEXTURE_TAG: u64 = 1 << 62;
const SPRITE_TEXTURE_TAG: u64 = 1 << 63;

pub(crate) struct ImGuiPass {
    pipeline: gir::PipelineId,
    linear: vk::Sampler,
    nearest: vk::Sampler,
    textures: Textures,
}

impl ImGuiPass {
    pub(crate) fn new(device: &Device) -> Result<Self, GpuError> {
        let pipeline = device.create_pipeline("imgui", &[shaders::IMGUI_VERT, shaders::IMGUI_FRAG], None)?;
        let linear = device
            .create_sampler(vk::Filter::LINEAR)
            .inspect_err(|_| device.destroy_pipeline(pipeline))?;
        let nearest = device.create_sampler(vk::Filter::NEAREST).inspect_err(|_| {
            device.destroy_sampler(linear);
            device.destroy_pipeline(pipeline);
        })?;

        Ok(Self {
            pipeline,
            linear,
            nearest,
            textures: Textures::new(),
        })
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        let _ = self.textures.reset(device);
        device.destroy_sampler(self.linear);
        device.destroy_sampler(self.nearest);
        device.destroy_pipeline(self.pipeline);
    }

    pub(crate) fn poll_textures(
        &mut self, device: &mut Device, requests: &[TextureRequest],
    ) -> Result<Vec<TextureFeedback>, GpuError> {
        self.textures.poll(device, requests)
    }

    pub(crate) fn reset_textures(&mut self, device: &Device) -> Result<(), GpuError> {
        self.textures.reset(device)
    }
}

pub(crate) fn collect_sprite_sheets(data: &DrawData, sheets: &mut Vec<u32>) {
    for list in data.draw_lists() {
        for command in list.commands() {
            if let DrawCmd::Elements { cmd_params, .. } = command
                && let Some(index) = sprite_texture_index(cmd_params.texture_id)
            {
                sheets.push(index as u32);
            }
        }
    }
}

pub(crate) const fn map_view_texture(index: usize) -> TextureId {
    TextureId::new(MAP_VIEW_TEXTURE_TAG | index as u64)
}

pub(crate) const fn sprite_texture(index: u32) -> TextureId {
    TextureId::new(SPRITE_TEXTURE_TAG | index as u64)
}

fn map_view_texture_index(texture: TextureId) -> Option<usize> {
    let raw = texture.id();
    let index = raw & !(MAP_VIEW_TEXTURE_TAG | SPRITE_TEXTURE_TAG);

    (raw & MAP_VIEW_TEXTURE_TAG != 0 && raw & SPRITE_TEXTURE_TAG == 0 && index <= usize::MAX as u64)
        .then_some(index as usize)
}

fn sprite_texture_index(texture: TextureId) -> Option<usize> {
    let raw = texture.id();
    let index = raw & !SPRITE_TEXTURE_TAG;

    (raw & SPRITE_TEXTURE_TAG != 0 && index <= u32::MAX as u64).then_some(index as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_texture_ids_round_trip_without_using_ui_texture_ids() {
        for index in [0, 1, u32::MAX] {
            let texture = sprite_texture(index);

            assert_eq!(sprite_texture_index(texture), Some(index as usize));
            assert_eq!(map_view_texture_index(texture), None);
            assert!(texture.id() >= SPRITE_TEXTURE_TAG);
        }

        assert_eq!(sprite_texture_index(TextureId::new(0)), None);
        assert_eq!(sprite_texture_index(TextureId::new(FIRST_MINTED_TEXTURE)), None);
        assert_eq!(
            sprite_texture_index(TextureId::new(SPRITE_TEXTURE_TAG | (1 << 32))),
            None
        );
    }

    #[test]
    fn map_view_texture_ids_select_independent_attachments() {
        for index in [0, 1, 17] {
            let texture = map_view_texture(index);

            assert_eq!(map_view_texture_index(texture), Some(index));
            assert_eq!(sprite_texture_index(texture), None);
            assert!(texture.id() >= MAP_VIEW_TEXTURE_TAG);
            assert!(texture.id() < SPRITE_TEXTURE_TAG);
        }

        assert_eq!(map_view_texture_index(TextureId::new(FIRST_MINTED_TEXTURE)), None);
    }
}
