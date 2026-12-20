use crate::{
    GpuError,
    device::{BindlessTable, Device},
    shaders,
};

pub(super) struct Pipelines {
    pub(super) scene: gir::PipelineId,
    pub(super) overlay_light: gir::PipelineId,
    pub(super) lighting: gir::PipelineId,
    pub(super) resolve: gir::PipelineId,
    pub(super) blur: gir::PipelineId,
    pub(super) sprite: gir::PipelineId,
    pub(super) area_color: gir::PipelineId,
    pub(super) visibility: gir::PipelineId,
    pub(super) interaction: gir::PipelineId,
    pub(super) guide: gir::PipelineId,
    pub(super) pick: gir::PipelineId,
    pub(super) capture: gir::PipelineId,
}

impl Pipelines {
    pub(super) fn new(device: &Device, table: &BindlessTable) -> Result<Self, GpuError> {
        let scene = device.create_pipeline(
            "sprite scene",
            &[shaders::SPRITE_VERT, shaders::SPRITE_SCENE_FRAG],
            Some(table),
        )?;
        let overlay_light = device
            .create_pipeline(
                "sprite overlay light",
                &[shaders::SPRITE_VERT, shaders::SPRITE_OVERLAY_LIGHT_FRAG],
                Some(table),
            )
            .inspect_err(|_| device.destroy_pipeline(scene))?;
        let lighting = device
            .create_pipeline("lighting", &[shaders::LIGHTING_VERT, shaders::LIGHTING_FRAG], None)
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
            })?;
        let resolve = device
            .create_pipeline(
                "scene resolve",
                &[shaders::LIGHTING_VERT, shaders::SCENE_RESOLVE_FRAG],
                None,
            )
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
            })?;
        let blur = device
            .create_pipeline("blur", &[shaders::BLUR_VERT, shaders::BLUR_FRAG], None)
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
            })?;
        let sprite = device
            .create_pipeline("sprite", &[shaders::SPRITE_VERT, shaders::SPRITE_FRAG], Some(table))
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
            })?;
        let area_color = device
            .create_pipeline("area color", &[shaders::AREA_COLOR_COMP], Some(table))
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
                device.destroy_pipeline(sprite);
            })?;
        let visibility = device
            .create_pipeline(
                "sprite visibility",
                &[shaders::SPRITE_VERT, shaders::SPRITE_VISIBILITY_FRAG],
                Some(table),
            )
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
                device.destroy_pipeline(sprite);
                device.destroy_pipeline(area_color);
            })?;
        let interaction = device
            .create_pipeline(
                "interaction",
                &[shaders::INTERACTION_VERT, shaders::INTERACTION_FRAG],
                None,
            )
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
                device.destroy_pipeline(sprite);
                device.destroy_pipeline(area_color);
                device.destroy_pipeline(visibility);
            })?;
        let guide = device
            .create_pipeline("guide", &[shaders::GUIDE_VERT, shaders::GUIDE_FRAG], None)
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
                device.destroy_pipeline(sprite);
                device.destroy_pipeline(area_color);
                device.destroy_pipeline(visibility);
                device.destroy_pipeline(interaction);
            })?;
        let pick = device
            .create_pipeline("pick", &[shaders::PICK_COMP], None)
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
                device.destroy_pipeline(sprite);
                device.destroy_pipeline(area_color);
                device.destroy_pipeline(visibility);
                device.destroy_pipeline(interaction);
                device.destroy_pipeline(guide);
            })?;
        let capture = device
            .create_pipeline("capture", &[shaders::CAPTURE_COMP], None)
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(overlay_light);
                device.destroy_pipeline(lighting);
                device.destroy_pipeline(resolve);
                device.destroy_pipeline(blur);
                device.destroy_pipeline(sprite);
                device.destroy_pipeline(area_color);
                device.destroy_pipeline(visibility);
                device.destroy_pipeline(interaction);
                device.destroy_pipeline(guide);
                device.destroy_pipeline(pick);
            })?;

        Ok(Self {
            scene,
            overlay_light,
            lighting,
            resolve,
            blur,
            sprite,
            area_color,
            visibility,
            interaction,
            guide,
            pick,
            capture,
        })
    }

    pub(super) fn destroy(&self, device: &Device) {
        device.destroy_pipeline(self.scene);
        device.destroy_pipeline(self.overlay_light);
        device.destroy_pipeline(self.lighting);
        device.destroy_pipeline(self.resolve);
        device.destroy_pipeline(self.blur);
        device.destroy_pipeline(self.sprite);
        device.destroy_pipeline(self.area_color);
        device.destroy_pipeline(self.visibility);
        device.destroy_pipeline(self.interaction);
        device.destroy_pipeline(self.guide);
        device.destroy_pipeline(self.pick);
        device.destroy_pipeline(self.capture);
    }
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use crate::shaders::{LIGHTING_FRAG, LIGHTING_VERT, SCENE_RESOLVE_FRAG};

    #[test]
    fn the_lighting_shader_reads_the_scene_the_tiles_and_the_light_attachments() {
        let mut slots = LIGHTING_FRAG
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding))
            .collect::<Vec<_>>();
        slots.sort_unstable();

        assert_eq!(slots, [(0, 0), (0, 1), (0, 2), (0, 3), (0, 4)]);
    }

    #[test]
    fn the_scene_resolve_reads_only_the_scene() {
        let bindings = SCENE_RESOLVE_FRAG.reflection.bindings;

        assert_eq!(bindings.len(), 1);
        assert_eq!((bindings[0].set, bindings[0].binding), (0, 0));
        assert_eq!(bindings[0].descriptor_type, DescriptorType::SAMPLED_IMAGE);
        assert_eq!(bindings[0].usage, DescriptorUsage::SAMPLED);
        assert_eq!(SCENE_RESOLVE_FRAG.reflection.push_constant_size, 0);
        assert!(LIGHTING_VERT.reflection.bindings.is_empty());
    }
}
