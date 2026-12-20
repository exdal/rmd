use gir::{Access, BlendPreset, BufferUsage, ImageInfo, ImageUsage, PrimitiveTopology, RenderPass};

use super::{
    common::{SPRITE_LIST_SCENE, owner_words},
    cull::{CulledSprites, Segment},
    pipelines::Pipelines,
};
use crate::{MapViewFrame, device::upload_frame, renderer::BLACK, spec};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct CameraPush {
    center: [f32; 2],
    viewport: [f32; 2],
    zoom: f32,
    base: u32,
    focused_area_owner: [u32; 2],
    placement_flash_owner: [u32; 2],
    placement_flash_strength: f32,
}

impl CameraPush {
    pub(super) fn new(view: &MapViewFrame<'_>) -> Self {
        let (placement_flash_owner, placement_flash_strength) = view
            .interaction
            .placement_flash
            .filter(|flash| flash.strength.is_finite() && flash.strength > 0.0)
            .map_or(([0; 2], 0.0), |flash| {
                (owner_words(flash.owner), flash.strength.min(1.0))
            });

        Self {
            center: [view.camera.x, view.camera.y],
            viewport: [
                view.camera.viewport_width.max(1) as f32,
                view.camera.viewport_height.max(1) as f32,
            ],
            zoom: view.camera.zoom,
            base: 0,
            focused_area_owner: view.focused_area.map(owner_words).unwrap_or([0; 2]),
            placement_flash_owner,
            placement_flash_strength,
        }
    }
}

pub(super) struct Scene<'a> {
    pub(super) name: &'a str,
    pub(super) extent: gir::Extent3D,
    pub(super) camera: CameraPush,
    pub(super) sprites: gir::ValueId,
    pub(super) culled: &'a CulledSprites,
    pub(super) show_areas: bool,
    pub(super) show_area_outlines: bool,
}

pub(super) fn record(
    module: &mut gir::Module<'_>, pipelines: &Pipelines, scene: &Scene<'_>,
) -> gir::Result<gir::ValueId> {
    let name = scene.name;

    let visible = upload_frame(module, BufferUsage::STORAGE, &scene.culled.indices)?;
    module.set_name(visible, &format!("{name} visible sprite indices"));

    // sprites blend in gamma space like byond, the resolve converts to srgb
    let color = transient(
        module,
        scene.extent,
        gir::Format::RGBA8_UNORM,
        &format!("{name} scene attachment"),
    );
    let emissive = transient(
        module,
        scene.extent,
        gir::Format::R8_UNORM,
        &format!("{name} emissive attachment"),
    );

    {
        let mut pass = module.begin_rendering(&[
            (color, Access::COLOR_RW),
            (emissive, Access::COLOR_RW),
            (visible, Access::VERTEX_READ),
        ]);
        pass.with_name(&format!("{name} sprites"));
        sprite_state(&mut pass, pipelines, scene, visible);
        pass.broadcast_color_blend_preset(BlendPreset::PREMULTIPLIED_ALPHA_BLEND);
        draw_segment(&mut pass, &scene.camera, scene.culled.segment(SPRITE_LIST_SCENE, true));
    }

    let resolved = transient(
        module,
        scene.extent,
        gir::Format::RGBA8_SRGB,
        &format!("{name} resolved scene attachment"),
    );
    module
        .begin_rendering(&[(resolved, Access::COLOR_RW)])
        .with_name(&format!("{name} scene resolve"))
        .bind_graphics_pipeline(pipelines.resolve)
        .broadcast_color_blend_preset(BlendPreset::OFF)
        .bind_image(0, 0, color)
        .draw(3, 1);

    Ok(resolved)
}

fn transient(module: &mut gir::Module<'_>, extent: gir::Extent3D, format: gir::Format, name: &str) -> gir::ValueId {
    let image = module.transient_image(&ImageInfo {
        extent,
        format,
        usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
        name: Some(name),
        ..Default::default()
    });
    module.clear(image, &BLACK);

    image
}

fn sprite_state(pass: &mut RenderPass<'_, '_>, pipelines: &Pipelines, scene: &Scene<'_>, visible: gir::ValueId) {
    pass.bind_graphics_pipeline(pipelines.scene)
        .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
        .bind_buffer(0, 1, scene.sprites)
        .bind_buffer(0, 2, visible)
        .specialize(spec::SHOW_AREAS, scene.show_areas)
        .specialize(spec::SHOW_AREA_OUTLINES, scene.show_area_outlines);
}

// an empty segment still draws, so the frame keeps its shape
fn draw_segment(pass: &mut RenderPass<'_, '_>, camera: &CameraPush, segment: Segment) {
    pass.push_constants(
        0,
        &CameraPush {
            base: segment.offset,
            ..*camera
        },
    )
    .draw(4, segment.count);
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use super::*;
    use crate::shaders::{SPRITE_SCENE_FRAG, SPRITE_SCENE_FRAG_SPEC_IDS, SPRITE_VERT, SPRITE_VERT_SPEC_IDS};

    #[test]
    fn the_camera_push_fills_the_vertex_push_constant_block() {
        assert_eq!(SPRITE_VERT.reflection.push_constant_offset, 0);
        assert_eq!(
            SPRITE_VERT.reflection.push_constant_size as usize,
            size_of::<CameraPush>()
        );
    }

    #[test]
    fn the_sprite_shader_reads_the_sprites_and_the_visible_indices() {
        let mut usages = SPRITE_VERT
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding, binding.descriptor_type, binding.usage))
            .collect::<Vec<_>>();
        usages.sort_unstable_by_key(|usage| (usage.0, usage.1));

        assert_eq!(
            usages,
            [
                (0, 1, DescriptorType::STORAGE_BUFFER, DescriptorUsage::READ),
                (0, 2, DescriptorType::STORAGE_BUFFER, DescriptorUsage::READ),
            ]
        );
        assert!(SPRITE_VERT.reflection.vertex_inputs.is_empty());
    }

    #[test]
    fn the_scene_shader_reads_the_sprites_and_the_bindless_textures() {
        let mut slots = SPRITE_SCENE_FRAG
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding))
            .collect::<Vec<_>>();
        slots.sort_unstable();

        assert_eq!(slots, [(0, 1), (1, 0)]);
    }

    #[test]
    fn the_shaders_declare_the_constants_the_pass_specializes() {
        assert!(SPRITE_VERT_SPEC_IDS.contains(&spec::SHOW_AREAS));
        assert!(SPRITE_VERT_SPEC_IDS.contains(&spec::SHOW_AREA_OUTLINES));
        assert!(SPRITE_SCENE_FRAG_SPEC_IDS.contains(&spec::SHOW_AREAS));
    }
}
