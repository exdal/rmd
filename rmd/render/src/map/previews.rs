use ash::vk;
use gir::{Access, BlendPreset, BufferUsage, PrimitiveTopology};

use super::{
    areas::AreaIcons,
    batch::{MAX_SPRITES, SpriteDraws},
    common::{SPRITE_LIST_AREA_OUTLINE, SPRITE_LIST_SCENE, gpu_sprite_range, payload_bytes},
    cull::{CullView, CulledSprites},
    pipelines::Pipelines,
    scene::CameraPush,
    sprites::{VisibleRange, allocate, sheet_indices},
};
use crate::{
    Frame, GpuError, UpdateRange,
    device::{Device, upload_frame},
    sheets::SheetCache,
    spec,
};

const MIN_CAPACITY: usize = 1024;

pub(super) struct PreviewStore {
    previews: Vec<Option<Preview>>,
}

pub(super) struct Preview {
    buffer: gir::Buffer,
    capacity: usize,
    revision: u64,
    culled: CulledSprites,
    sheets: Vec<u32>,
}

impl PreviewStore {
    pub(super) fn new() -> Self {
        Self { previews: Vec::new() }
    }

    pub(super) fn destroy(&mut self, device: &Device) {
        for preview in self.previews.drain(..).flatten() {
            device.destroy_buffer(preview.buffer);
        }
    }

    // one slot per drawn view, in the order the interface numbers them
    pub(super) fn sync(
        &mut self, device: &mut Device, frame: &Frame<'_>, icons: &mut AreaIcons,
    ) -> Result<(), GpuError> {
        let drawn = frame.map_views.iter().filter(|view| !view.rect.is_empty());
        let count = drawn.clone().count();

        if self.previews.len() > count {
            device.wait_submitted()?;
            for preview in self.previews.drain(count..).flatten() {
                device.destroy_buffer(preview.buffer);
            }
        }

        self.previews.resize_with(count, || None);

        for (slot, view) in self.previews.iter_mut().zip(drawn) {
            let Some(preview) = view.preview.filter(|preview| !preview.sprites.is_empty()) else {
                continue;
            };
            let len = preview.sprites.len();

            if slot
                .as_ref()
                .is_none_or(|uploaded| uploaded.revision != preview.revision)
            {
                let payload = gpu_sprite_range(preview.sprites, UpdateRange { start: 0, end: len }, icons)?;
                let writes = [(0, payload_bytes(&payload))];

                match &mut *slot {
                    Some(uploaded) if uploaded.capacity >= len => {
                        device.wait_submitted()?;
                        device.upload_buffer(uploaded.buffer, &writes)?;

                        uploaded.revision = preview.revision;
                        uploaded.sheets = sheet_indices(preview.sprites);
                    },
                    _ => {
                        let capacity = len
                            .max(MIN_CAPACITY)
                            .checked_next_power_of_two()
                            .ok_or(GpuError::SpriteUploadTooLarge)?;
                        let buffer = allocate(device, capacity, "region preview sprites")?;
                        device
                            .upload_buffer(buffer, &writes)
                            .inspect_err(|_| device.destroy_buffer(buffer))?;

                        if slot.is_some() {
                            device.wait_submitted().inspect_err(|_| device.destroy_buffer(buffer))?;
                        }

                        let created = Preview {
                            buffer,
                            capacity,
                            revision: preview.revision,
                            culled: CulledSprites::default(),
                            sheets: sheet_indices(preview.sprites),
                        };
                        if let Some(previous) = slot.replace(created) {
                            device.destroy_buffer(previous.buffer);
                        }
                    },
                }
            }

            let uploaded = slot.as_mut().ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
            let visible = VisibleRange {
                base: 0,
                count: u32::try_from(len)
                    .ok()
                    .filter(|&count| count <= MAX_SPRITES)
                    .ok_or(GpuError::SpriteUploadTooLarge)?,
                underlay_count: 0,
            };
            let camera = CameraPush::shifted(view.camera, preview.offset);
            uploaded
                .culled
                .cull(preview.sprites, 0, visible, &CullView::from_camera(&camera, frame));
        }

        Ok(())
    }

    pub(super) fn sheets(&self) -> impl Iterator<Item = u32> + '_ {
        self.previews
            .iter()
            .flatten()
            .flat_map(|preview| preview.sheets.iter().copied())
    }

    pub(super) fn get(&self, view: usize) -> Option<&Preview> {
        self.previews.get(view)?.as_ref()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    module: &mut gir::Module<'_>, pipelines: &Pipelines, sheets: &SheetCache, area_colors: gir::ValueId,
    preview: &Preview, camera: CameraPush, frame: &Frame<'_>, image: gir::ValueId, name: &str,
) -> gir::Result<()> {
    let sprites = module.import_buffer(&preview.buffer, Access::VERTEX_READ | Access::FRAGMENT_READ);
    module.set_name(sprites, &format!("{name} preview sprites"));
    let visible = upload_frame(module, BufferUsage::STORAGE, &preview.culled.visible)?;
    module.set_name(visible, &format!("{name} preview visible sprite indices"));

    let scene = preview.culled.batches(SPRITE_LIST_SCENE, true);
    let outlines = preview.culled.batches(SPRITE_LIST_AREA_OUTLINE, true);
    let draws = SpriteDraws::new(module, sheets, scene.iter().chain(outlines));
    let mut attachments = vec![
        (image, Access::COLOR_RW),
        (visible, Access::VERTEX_READ),
        (area_colors, Access::FRAGMENT_READ),
    ];
    attachments.extend(draws.attachments());
    module
        .begin_rendering(&attachments)
        .with_name(&format!("{name} region preview"))
        .bind_graphics_pipeline(pipelines.sprite)
        .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
        .broadcast_color_blend_preset(BlendPreset::PREMULTIPLIED_ALPHA_BLEND)
        .bind_buffer(0, 1, sprites)
        .bind_buffer(0, 2, visible)
        .bind_buffer(0, 3, area_colors)
        .specialize(spec::SHOW_AREAS, frame.show_areas)
        .specialize(spec::SHOW_AREA_OUTLINES, frame.show_area_outlines)
        .specialize(spec::SPRITE_EDGE_ONLY, false)
        .record(draws.record(camera))
        .end_rendering();

    Ok(())
}
