use ash::vk;
use gir::{Access, BlendPreset, ClearValue, CompareOp, DepthState, ImageInfo, ImageUsage, PrimitiveTopology};

use super::{
    batch::SpriteDraws,
    common::{SPRITE_LIST_AREA_OUTLINE, SPRITE_LIST_OVERLAY_LIGHT, SPRITE_LIST_SCENE, owner_words},
    cull::CulledSprites,
    lights::LightingPush,
    pipelines::Pipelines,
};
use crate::{
    Camera, MapViewFrame,
    renderer::{BLACK, TRANSPARENT},
    sheets::SheetCache,
    spec,
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct CameraPush {
    pub(super) center: [f32; 2],
    pub(super) viewport: [f32; 2],
    pub(super) zoom: f32,
    pub(super) base: u32,
    pub(super) focused_area_owner: [u32; 2],
    pub(super) placement_flash_owner: [u32; 2],
    pub(super) placement_flash_strength: f32,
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
            focused_area_owner: view.focused_area.map(owner_words).unwrap_or([0; 2]),
            placement_flash_owner,
            placement_flash_strength,
            ..Self::shifted(view.camera, [0.0; 2])
        }
    }

    pub(super) fn shifted(camera: Camera, offset: [f32; 2]) -> Self {
        Self {
            center: [camera.x - offset[0], camera.y - offset[1]],
            viewport: [
                camera.viewport_width.max(1) as f32,
                camera.viewport_height.max(1) as f32,
            ],
            zoom: camera.zoom,
            base: 0,
            focused_area_owner: [0; 2],
            placement_flash_owner: [0; 2],
            placement_flash_strength: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct BlurPush {
    sample_step: [f32; 2],
}

impl BlurPush {
    fn new(camera: &CameraPush) -> Self {
        Self {
            sample_step: [camera.zoom / camera.viewport[0], camera.zoom / camera.viewport[1]],
        }
    }
}

const LEVEL_DEPTH_WRITE: DepthState = DepthState {
    is_test_enabled: true,
    is_write_enabled: true,
    compare_op: CompareOp::ALWAYS,
};

// a light only lands where its own level is the one drawn
const LEVEL_DEPTH_EQUAL: DepthState = DepthState {
    is_test_enabled: true,
    is_write_enabled: false,
    compare_op: CompareOp::EQUAL,
};

pub(super) struct Lights {
    pub(super) tiles: gir::ValueId,
    pub(super) push: LightingPush,
}

pub(super) struct Scene<'a> {
    pub(super) name: &'a str,
    pub(super) extent: gir::Extent3D,
    pub(super) camera: CameraPush,
    pub(super) sprites: gir::ValueId,
    pub(super) visible: gir::ValueId,
    pub(super) culled: &'a CulledSprites,
    pub(super) sheets: &'a SheetCache,
    pub(super) area_colors: gir::ValueId,
    pub(super) show_areas: bool,
    pub(super) show_area_outlines: bool,
    pub(super) draws_area_outlines: bool,
    pub(super) blur_sampler: vk::Sampler,
    pub(super) lights: Option<Lights>,
    pub(super) visibility: Option<gir::ValueId>,
    pub(super) node_mode: bool,
}

#[derive(Clone, Copy)]
struct MapTargets {
    color: gir::ValueId,
    emissive: gir::ValueId,
    level_depth: Option<gir::ValueId>,
    visibility: Option<gir::ValueId>,
}

pub(super) fn record(module: &mut gir::Module<'_>, pipelines: &Pipelines, scene: &Scene<'_>) -> gir::ValueId {
    let name = scene.name;
    let visible = scene.visible;

    // sprites blend in gamma space like byond, the resolve converts to srgb
    let color = module.transient_image(&ImageInfo {
        extent: scene.extent,
        format: gir::Format::RGBA8_UNORM,
        usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
        name: Some(&format!("{name} scene attachment")),
        ..Default::default()
    });
    module.clear(color, &BLACK);
    let emissive = module.transient_image(&ImageInfo {
        extent: scene.extent,
        format: gir::Format::R8_UNORM,
        usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
        name: Some(&format!("{name} emissive attachment")),
        ..Default::default()
    });
    module.clear(emissive, &BLACK);

    // only lighting reads the level back
    let level_depth = scene.lights.as_ref().map(|_| {
        let depth = module.transient_image(&ImageInfo {
            extent: scene.extent,
            format: gir::Format::D16_UNORM,
            usage: ImageUsage::DEPTH_STENCIL_ATTACHMENT | ImageUsage::SAMPLED,
            name: Some(&format!("{name} level depth")),
            ..Default::default()
        });
        module.clear(depth, &ClearValue::depth_stencil(0.0, 0));

        depth
    });
    let targets = MapTargets {
        color,
        emissive,
        level_depth,
        visibility: scene.visibility,
    };

    // most maps have nothing below the level on screen
    if !scene.culled.batches(SPRITE_LIST_SCENE, false).is_empty() {
        let underlay = module.transient_image(&ImageInfo {
            extent: scene.extent,
            format: gir::Format::RGBA8_UNORM,
            usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
            name: Some(&format!("{name} underlay attachment")),
            ..Default::default()
        });
        module.clear(underlay, &TRANSPARENT);
        draw_map(
            module,
            pipelines,
            scene,
            MapTargets {
                color: underlay,
                visibility: None,
                ..targets
            },
            false,
            &format!("{name} underlays"),
        );

        module
            .begin_rendering(&[(color, Access::COLOR_RW), (underlay, Access::FRAGMENT_SAMPLED)])
            .with_name(&format!("{name} underlay blur"))
            .bind_graphics_pipeline(pipelines.blur)
            .broadcast_color_blend_preset(BlendPreset::PREMULTIPLIED_ALPHA_BLEND)
            .bind_texture(0, 0, underlay, gir::Sampler::from(scene.blur_sampler))
            .push_constants(0, &BlurPush::new(&scene.camera))
            .draw(3, 1)
            .end_rendering();
    }

    draw_map(module, pipelines, scene, targets, true, &format!("{name} sprites"));

    let resolved = module.transient_image(&ImageInfo {
        extent: scene.extent,
        format: gir::Format::RGBA8_SRGB,
        usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
        name: Some(&format!("{name} resolved scene attachment")),
        ..Default::default()
    });
    module.clear(resolved, &BLACK);

    if let Some((lights, level_depth)) = scene.lights.as_ref().zip(level_depth) {
        let overlay_lightmap = module.transient_image(&ImageInfo {
            extent: scene.extent,
            format: gir::Format::RGBA16_FLOAT,
            usage: ImageUsage::COLOR_ATTACHMENT | ImageUsage::SAMPLED,
            name: Some(&format!("{name} overlay lightmap")),
            ..Default::default()
        });
        module.clear(overlay_lightmap, &BLACK);

        let underlays = scene.culled.batches(SPRITE_LIST_OVERLAY_LIGHT, false);
        let active = scene.culled.batches(SPRITE_LIST_OVERLAY_LIGHT, true);
        let draws = SpriteDraws::new(module, scene.sheets, underlays.iter().chain(active));
        let mut attachments = vec![
            (overlay_lightmap, Access::COLOR_RW),
            (level_depth, Access::DEPTH_STENCIL_RW),
            (visible, Access::VERTEX_READ),
        ];
        attachments.extend(draws.attachments());
        module
            .begin_rendering(&attachments)
            .with_name(&format!("{name} overlay lights"))
            .bind_graphics_pipeline(pipelines.overlay_light)
            .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
            .broadcast_color_blend_preset(BlendPreset::ADDITIVE)
            .set_depth(&LEVEL_DEPTH_EQUAL)
            .bind_buffer(0, 1, scene.sprites)
            .bind_buffer(0, 2, visible)
            .specialize(spec::SHOW_AREAS, scene.show_areas)
            .specialize(spec::SHOW_AREA_OUTLINES, scene.show_area_outlines)
            .record(draws.record(scene.camera))
            .end_rendering();

        module
            .begin_rendering(&[(resolved, Access::COLOR_RW)])
            .with_name(&format!("{name} static lighting"))
            .bind_graphics_pipeline(pipelines.lighting)
            .broadcast_color_blend_preset(BlendPreset::OFF)
            .bind_image(0, 0, color)
            .bind_buffer(0, 1, lights.tiles)
            .bind_image(0, 2, emissive)
            .bind_image(0, 3, overlay_lightmap)
            .bind_image(0, 4, level_depth)
            .push_constants(0, &lights.push)
            .draw(3, 1)
            .end_rendering();
    } else {
        module
            .begin_rendering(&[(resolved, Access::COLOR_RW)])
            .with_name(&format!("{name} scene resolve"))
            .bind_graphics_pipeline(pipelines.resolve)
            .broadcast_color_blend_preset(BlendPreset::OFF)
            .bind_image(0, 0, color)
            .draw(3, 1)
            .end_rendering();
    }

    if scene.draws_area_outlines {
        let outlines = scene.culled.batches(SPRITE_LIST_AREA_OUTLINE, true);
        let draws = SpriteDraws::new(module, scene.sheets, outlines);
        let mut attachments = vec![
            (resolved, Access::COLOR_RW),
            (visible, Access::VERTEX_READ),
            (scene.area_colors, Access::FRAGMENT_READ),
        ];
        attachments.extend(draws.attachments());
        module
            .begin_rendering(&attachments)
            .with_name(&format!("{name} area outlines"))
            .bind_graphics_pipeline(pipelines.sprite)
            .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
            .broadcast_color_blend_preset(BlendPreset::PREMULTIPLIED_ALPHA_BLEND)
            .bind_buffer(0, 1, scene.sprites)
            .bind_buffer(0, 2, visible)
            .bind_buffer(0, 3, scene.area_colors)
            .specialize(spec::SHOW_AREAS, scene.show_areas)
            .specialize(spec::SHOW_AREA_OUTLINES, scene.show_area_outlines)
            .specialize(spec::SPRITE_EDGE_ONLY, true)
            .record(draws.record(scene.camera))
            .end_rendering();
    }

    resolved
}

fn draw_map(
    module: &mut gir::Module<'_>, pipelines: &Pipelines, scene: &Scene<'_>, targets: MapTargets, is_active: bool,
    name: &str,
) {
    let draws = SpriteDraws::new(module, scene.sheets, scene.culled.batches(SPRITE_LIST_SCENE, is_active));

    let mut attachments = vec![
        (targets.color, Access::COLOR_RW),
        (targets.emissive, Access::COLOR_RW),
        (scene.visible, Access::VERTEX_READ),
    ];
    if let Some(visibility) = targets.visibility {
        attachments.push((visibility, Access::COLOR_RW));
    }

    if let Some(level_depth) = targets.level_depth {
        attachments.push((level_depth, Access::DEPTH_STENCIL_RW));
    }

    attachments.extend(draws.attachments());

    let pipeline = match targets.visibility {
        Some(_) => pipelines.visibility,
        None => pipelines.scene,
    };
    let pass = module
        .begin_rendering(&attachments)
        .with_name(name)
        .bind_graphics_pipeline(pipeline)
        .set_primitive_topology(PrimitiveTopology::TRIANGLE_STRIP)
        .broadcast_color_blend_preset(BlendPreset::PREMULTIPLIED_ALPHA_BLEND);
    if targets.level_depth.is_some() {
        pass.set_depth(&LEVEL_DEPTH_WRITE);
    }

    if targets.visibility.is_some() {
        pass.specialize(spec::NODE_MODE, scene.node_mode);
    }

    pass.bind_buffer(0, 1, scene.sprites)
        .bind_buffer(0, 2, scene.visible)
        .specialize(spec::SHOW_AREAS, scene.show_areas)
        .specialize(spec::SHOW_AREA_OUTLINES, scene.show_area_outlines)
        .record(draws.record(scene.camera))
        .end_rendering();
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use super::*;
    use crate::{
        map::fixtures::sprite_fragment_slots,
        shaders::{
            BLUR_FRAG, BLUR_VERT, SPRITE_FRAG, SPRITE_FRAG_SPEC_IDS, SPRITE_OVERLAY_LIGHT_FRAG, SPRITE_SCENE_FRAG,
            SPRITE_VERT, SPRITE_VERT_SPEC_IDS,
        },
    };

    #[test]
    fn the_preview_camera_shifts_the_center_and_keeps_the_viewport_drawable() {
        let camera = Camera {
            x: 10.0,
            y: 4.0,
            zoom: 2.0,
            viewport_width: 0,
            viewport_height: 90,
        };
        let push = CameraPush::shifted(camera, [3.0, -2.0]);

        assert_eq!(push.center, [7.0, 6.0]);
        assert_eq!(push.viewport, [1.0, 90.0]);
        assert_eq!(push.zoom, 2.0);
        assert_eq!(push.focused_area_owner, [0; 2]);
        assert_eq!(push.placement_flash_strength, 0.0);
    }

    #[test]
    fn the_blur_push_fills_the_fragment_push_constant_block() {
        assert_eq!(BLUR_FRAG.reflection.push_constant_offset, 0);
        assert_eq!(BLUR_FRAG.reflection.push_constant_size as usize, size_of::<BlurPush>());
    }

    #[test]
    fn the_blur_shader_reads_only_the_underlays() {
        let bindings = BLUR_FRAG.reflection.bindings;

        assert_eq!(bindings.len(), 1);
        assert_eq!((bindings[0].set, bindings[0].binding), (0, 0));
        assert_eq!(bindings[0].descriptor_type, DescriptorType::COMBINED_IMAGE_SAMPLER);
        assert_eq!(bindings[0].usage, DescriptorUsage::SAMPLED);
        assert!(BLUR_VERT.reflection.bindings.is_empty());
    }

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
    fn the_sprite_fragment_shaders_read_the_sprites_and_a_batch_of_sheets() {
        for (shader, draws_outlines) in [
            (SPRITE_SCENE_FRAG, false),
            (SPRITE_OVERLAY_LIGHT_FRAG, false),
            (SPRITE_FRAG, true),
        ] {
            let mut slots = shader
                .reflection
                .bindings
                .iter()
                .map(|binding| (binding.set, binding.binding))
                .collect::<Vec<_>>();
            slots.sort_unstable();

            let mut expected = sprite_fragment_slots();
            // which take their colors from a buffer of their own
            if draws_outlines {
                expected.insert(1, (0, 3));
            }

            assert_eq!(slots, expected);
        }
    }

    #[test]
    fn the_shaders_declare_the_constants_the_pass_specializes() {
        assert!(SPRITE_VERT_SPEC_IDS.contains(&spec::SHOW_AREAS));
        assert!(SPRITE_VERT_SPEC_IDS.contains(&spec::SHOW_AREA_OUTLINES));
        assert!(SPRITE_FRAG_SPEC_IDS.contains(&spec::SPRITE_EDGE_ONLY));
        assert!(SPRITE_FRAG_SPEC_IDS.contains(&spec::SHOW_AREAS));
    }
}
