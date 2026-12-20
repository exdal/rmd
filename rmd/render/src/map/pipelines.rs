use crate::{
    GpuError,
    device::{BindlessTable, Device},
    shaders,
};

pub(super) struct Pipelines {
    pub(super) scene: gir::PipelineId,
    pub(super) resolve: gir::PipelineId,
    pub(super) blur: gir::PipelineId,
}

impl Pipelines {
    pub(super) fn new(device: &Device, table: &BindlessTable) -> Result<Self, GpuError> {
        let scene = device.create_pipeline(
            "sprite scene",
            &[shaders::SPRITE_VERT, shaders::SPRITE_SCENE_FRAG],
            Some(table),
        )?;
        let resolve = device
            .create_pipeline(
                "scene resolve",
                &[shaders::LIGHTING_VERT, shaders::SCENE_RESOLVE_FRAG],
                None,
            )
            .inspect_err(|_| device.destroy_pipeline(scene))?;
        let blur = device
            .create_pipeline("blur", &[shaders::BLUR_VERT, shaders::BLUR_FRAG], None)
            .inspect_err(|_| {
                device.destroy_pipeline(scene);
                device.destroy_pipeline(resolve);
            })?;

        Ok(Self { scene, resolve, blur })
    }

    pub(super) fn destroy(&self, device: &Device) {
        device.destroy_pipeline(self.scene);
        device.destroy_pipeline(self.resolve);
        device.destroy_pipeline(self.blur);
    }
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use crate::shaders::{LIGHTING_VERT, SCENE_RESOLVE_FRAG};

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
