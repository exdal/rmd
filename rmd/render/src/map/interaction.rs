use std::{num::NonZeroU32, time::Duration};

use gir::{
    Access, BlendFactor, BlendOp, BlendPreset, BufferUsage, ClearValue, ColorBlendState, ColorComponent, Domain,
    ImageInfo, ImageUsage, PrimitiveTopology,
};
use prefab::PrefabInstanceId;

use super::{
    common::{SPRITE_LIST_SCENE, owner_words},
    guides::{GpuGuideLine, GuidePush, guide_lines},
    pipelines::Pipelines,
    scene::{CameraPush, Scene},
};
use crate::{MapViewFrame, device::upload_frame, spec};

const HIGHLIGHT_STRIPE_PERIOD: f32 = 12.0;
const HIGHLIGHT_STRIPE_SPEED: f32 = 12.0;

const HIGHLIGHT_BLEND: ColorBlendState = ColorBlendState {
    is_blend_enabled: true,
    src_color_factor: BlendFactor::DST_ALPHA,
    dst_color_factor: BlendFactor::ONE_MINUS_SRC_ALPHA,
    color_op: BlendOp::ADD,
    src_alpha_factor: BlendFactor::ZERO,
    dst_alpha_factor: BlendFactor::ONE,
    alpha_op: BlendOp::ADD,
    write_mask: ColorComponent::all(),
};

const NO_SPRITE: ClearValue = ClearValue::color_u32([0; 4]);

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct InteractionPush {
    cursor: [u32; 2],
    cursor_valid: u32,
    picked_count: u32,
    stripe_offset: f32,
    focused_area_owner: [u32; 2],
    connected_count: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct PickPush {
    cursor: [u32; 2],
    cursor_valid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VisibilityId(NonZeroU32);

impl VisibilityId {
    pub(super) fn from_raw(raw: u32) -> Option<Self> {
        NonZeroU32::new(raw).map(Self)
    }

    pub(super) const fn sprite_index(self) -> usize {
        self.0.get() as usize - 1
    }
}

pub(super) struct Interaction {
    push: InteractionPush,
    guide_push: GuidePush,
    pick: Option<PickPush>,
    guides: Vec<GpuGuideLine>,
    connected_owners: Vec<[u32; 2]>,
    picked_owners: Vec<[u32; 2]>,
    has_highlight: bool,
    highlight_tint: bool,
    delete_mode: bool,
    node_mode: bool,
}

impl Interaction {
    pub(super) fn new(view: &MapViewFrame<'_>, picks: bool, elapsed: Duration) -> Self {
        let cursor = cursor(view);
        let connected_owners = view
            .connected
            .iter()
            .copied()
            .map(owner_words)
            .take(u32::MAX as usize)
            .collect::<Vec<_>>();
        let picked_owners = sorted_picked_owners(view.picked);
        let stripe_offset = (elapsed.as_secs_f32() * HIGHLIGHT_STRIPE_SPEED) % HIGHLIGHT_STRIPE_PERIOD;

        Self {
            push: InteractionPush {
                cursor: cursor.unwrap_or([0; 2]),
                cursor_valid: u32::from(cursor.is_some()),
                picked_count: picked_owners.len() as u32,
                stripe_offset,
                focused_area_owner: view.focused_area.map(owner_words).unwrap_or([0; 2]),
                connected_count: connected_owners.len() as u32,
            },
            guide_push: GuidePush {
                viewport: [view.rect.width as f32, view.rect.height as f32],
                picked_count: picked_owners.len() as u32,
                stripe_offset,
            },
            guides: guide_lines(view),
            pick: cursor.filter(|_| picks).map(|cursor| PickPush {
                cursor,
                cursor_valid: 1,
            }),
            has_highlight: !view.picked.is_empty() || cursor.is_some() || !connected_owners.is_empty(),
            highlight_tint: view.interaction.highlight.is_tint(),
            delete_mode: view.interaction.mode.is_delete(),
            node_mode: view.interaction.mode.is_node(),
            connected_owners,
            picked_owners,
        }
    }
}

pub(super) fn cursor(view: &MapViewFrame<'_>) -> Option<[u32; 2]> {
    view.interaction
        .cursor
        .filter(|cursor| cursor[0] < view.rect.width && cursor[1] < view.rect.height)
}

fn sorted_picked_owners(picked: &[PrefabInstanceId]) -> Vec<[u32; 2]> {
    let mut ids = picked.to_vec();
    ids.sort_unstable();
    ids.dedup();

    ids.into_iter().map(owner_words).take(u32::MAX as usize).collect()
}

pub(super) fn record(
    module: &mut gir::Module<'_>, pipelines: &Pipelines, scene: &Scene<'_>, image: gir::ValueId,
    interaction: &Interaction, readback: gir::Buffer,
) -> gir::Result<()> {
    if !interaction.has_highlight && interaction.guides.is_empty() && interaction.pick.is_none() {
        return Ok(());
    }

    let name = scene.name;
    let visibility = module.transient_image(&ImageInfo {
        extent: scene.extent,
        format: gir::Format::R32_UINT,
        usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
        name: Some(&format!("{name} visibility attachment")),
        ..Default::default()
    });
    module.clear(visibility, &NO_SPRITE);

    let active = scene.culled.segment(SPRITE_LIST_SCENE, true);
    module
        .begin_rendering(&[(visibility, Access::COLOR_RW), (scene.visible, Access::VERTEX_READ)])
        .with_name(&format!("{name} visibility"))
        .bind_graphics_pipeline(pipelines.visibility)
        .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
        .broadcast_color_blend_preset(BlendPreset::OFF)
        .bind_buffer(0, 1, scene.sprites)
        .bind_buffer(0, 2, scene.visible)
        .specialize(spec::SHOW_AREAS, scene.show_areas)
        .specialize(spec::SHOW_AREA_OUTLINES, scene.show_area_outlines)
        .specialize(spec::NODE_MODE, interaction.node_mode)
        .push_constants(
            0,
            &CameraPush {
                base: active.offset,
                ..scene.camera
            },
        )
        .draw(4, active.count)
        .end_rendering();

    if interaction.has_highlight || !interaction.guides.is_empty() {
        let picked = upload_frame(module, BufferUsage::STORAGE, &interaction.picked_owners)?;
        module.set_name(picked, &format!("{name} picked owners"));

        if interaction.has_highlight {
            let connected = upload_frame(module, BufferUsage::STORAGE, &interaction.connected_owners)?;
            module.set_name(connected, &format!("{name} connected owners"));

            module
                .begin_rendering(&[
                    (image, Access::COLOR_RW),
                    (connected, Access::FRAGMENT_READ),
                    (picked, Access::FRAGMENT_READ),
                ])
                .with_name(&format!("{name} highlights"))
                .bind_graphics_pipeline(pipelines.interaction)
                .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
                .broadcast_color_blend(&HIGHLIGHT_BLEND)
                .bind_image(0, 1, visibility)
                .bind_buffer(0, 2, scene.sprites)
                .bind_buffer(0, 4, connected)
                .bind_buffer(0, 5, picked)
                .specialize(spec::HIGHLIGHT_TINT, interaction.highlight_tint)
                .specialize(spec::DELETE_MODE, interaction.delete_mode)
                .push_constants(0, &interaction.push)
                .draw(4, 1)
                .end_rendering();
        }

        if !interaction.guides.is_empty() {
            let lines = upload_frame(module, BufferUsage::STORAGE, &interaction.guides)?;
            module.set_name(lines, &format!("{name} guide lines"));

            module
                .begin_rendering(&[
                    (image, Access::COLOR_RW),
                    (lines, Access::VERTEX_READ | Access::FRAGMENT_READ),
                    (picked, Access::FRAGMENT_READ),
                ])
                .with_name(&format!("{name} guides"))
                .bind_graphics_pipeline(pipelines.guide)
                .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
                .bind_buffer(0, 0, lines)
                .bind_image(0, 1, visibility)
                .bind_buffer(0, 2, scene.sprites)
                .bind_buffer(0, 3, picked)
                .push_constants(0, &interaction.guide_push)
                .draw(4, interaction.guides.len() as u32)
                .end_rendering();
        }
    }

    if let Some(pick) = &interaction.pick {
        let result = module.import_buffer(&readback, Access::HOST_READ);
        module.set_name(result, "pick result");
        module
            .begin_compute(&[(visibility, Access::COMPUTE_SAMPLED), (result, Access::COMPUTE_WRITE)])
            .with_name(&format!("{name} mouse pick"))
            .bind_compute_pipeline(pipelines.pick)
            .bind_image(0, 1, visibility)
            .bind_buffer(0, 3, result)
            .push_constants(0, pick)
            .dispatch(1, 1, 1)
            .end_compute();
        module.export(result, Access::HOST_READ, Domain::HOST);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use super::*;
    use crate::shaders::{
        INTERACTION_FRAG, INTERACTION_FRAG_SPEC_IDS, INTERACTION_VERT, PICK_COMP, SPRITE_VISIBILITY_FRAG,
        SPRITE_VISIBILITY_FRAG_SPEC_IDS,
    };

    #[test]
    fn visibility_ids_are_one_based_sprite_indices() {
        assert_eq!(VisibilityId::from_raw(0), None);
        assert_eq!(VisibilityId::from_raw(1).unwrap().sprite_index(), 0);
        assert_eq!(VisibilityId::from_raw(17).unwrap().sprite_index(), 16);
    }

    #[test]
    fn picked_owners_are_sorted_by_high_word_then_low_word_without_duplicates() {
        let id = |raw| PrefabInstanceId::from_raw(raw).unwrap();
        let picked = [id(1 << 32), id(5), id(1 << 32), id(2 | (1 << 32)), id(3)];

        assert_eq!(sorted_picked_owners(&picked), [[3, 0], [5, 0], [0, 1], [2, 1]]);
    }

    #[test]
    fn the_visibility_shader_reads_the_sprites_and_the_bindless_textures() {
        let mut slots = SPRITE_VISIBILITY_FRAG
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding))
            .collect::<Vec<_>>();
        slots.sort_unstable();

        assert_eq!(slots, [(0, 1), (1, 0)]);
    }

    #[test]
    fn the_interaction_push_fills_the_fragment_push_constant_block() {
        let mut slots = INTERACTION_FRAG
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding))
            .collect::<Vec<_>>();
        slots.sort_unstable();

        assert_eq!(slots, [(0, 1), (0, 2), (0, 4), (0, 5)]);
        assert!(INTERACTION_VERT.reflection.bindings.is_empty());
        assert_eq!(INTERACTION_FRAG.reflection.push_constant_offset, 0);
        assert_eq!(
            INTERACTION_FRAG.reflection.push_constant_size as usize,
            size_of::<InteractionPush>()
        );
    }

    #[test]
    fn pick_compute_layout_matches_the_host() {
        assert_eq!(PICK_COMP.reflection.local_size, [1, 1, 1]);
        assert_eq!(PICK_COMP.reflection.push_constant_offset, 0);
        assert_eq!(PICK_COMP.reflection.push_constant_size as usize, size_of::<PickPush>());

        let mut usages = PICK_COMP
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding, binding.descriptor_type, binding.usage))
            .collect::<Vec<_>>();
        usages.sort_unstable_by_key(|usage| (usage.0, usage.1));

        assert_eq!(
            usages,
            [
                (0, 1, DescriptorType::SAMPLED_IMAGE, DescriptorUsage::SAMPLED),
                (0, 3, DescriptorType::STORAGE_BUFFER, DescriptorUsage::READ_WRITE),
            ]
        );
    }

    #[test]
    fn the_shaders_declare_the_constants_the_passes_specialize() {
        assert!(SPRITE_VISIBILITY_FRAG_SPEC_IDS.contains(&spec::NODE_MODE));
        assert!(INTERACTION_FRAG_SPEC_IDS.contains(&spec::HIGHLIGHT_TINT));
        assert!(INTERACTION_FRAG_SPEC_IDS.contains(&spec::DELETE_MODE));
    }
}
