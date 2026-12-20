mod common;
mod cull;
mod pipelines;
mod scene;
mod sprites;

#[cfg(test)]
mod fixtures;

use ash::vk;
use gir::Access;

pub(crate) use self::common::SPRITE_TEXTURE_CAPACITY;
use self::{
    cull::{CullView, CulledSprites},
    pipelines::Pipelines,
    scene::{CameraPush, Scene},
    sprites::SpriteStore,
};
use crate::{
    Frame, GpuError,
    device::{BindlessTable, Device},
};

pub(crate) struct MapPass {
    sprites: SpriteStore,
    pipelines: Pipelines,
    blur_sampler: vk::Sampler,
    culled: Vec<CulledSprites>,
}

impl MapPass {
    pub(crate) fn new(device: &Device, table: &BindlessTable) -> Result<Self, GpuError> {
        let mut sprites = SpriteStore::new(device)?;
        let pipelines = Pipelines::new(device, table).inspect_err(|_| sprites.destroy(device))?;
        let blur_sampler = device.create_sampler(vk::Filter::LINEAR).inspect_err(|_| {
            sprites.destroy(device);
            pipelines.destroy(device);
        })?;

        Ok(Self {
            sprites,
            pipelines,
            blur_sampler,
            culled: Vec::new(),
        })
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        self.sprites.destroy(device);
        self.pipelines.destroy(device);
        device.destroy_sampler(self.blur_sampler);
    }

    pub(crate) fn sync(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<(), GpuError> {
        self.sprites.sync(device, frame)?;

        self.cull(frame)
    }

    pub(crate) fn sheets(&self) -> impl Iterator<Item = u32> + '_ {
        self.sprites.sheets()
    }

    fn cull(&mut self, frame: &Frame<'_>) -> Result<(), GpuError> {
        let drawn = frame
            .map_views
            .iter()
            .enumerate()
            .filter(|(_, view)| !view.rect.is_empty());
        self.culled.resize_with(drawn.clone().count(), CulledSprites::default);

        for (culled, (index, view)) in self.culled.iter_mut().zip(drawn) {
            let (base, visible) = self
                .sprites
                .visible(index, view.active_z, frame.underlay_depth)
                .ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
            culled.cull(view.sprite_instances, base, visible, &CullView::new(view, frame));
        }

        Ok(())
    }

    // one image per drawn map view, in the order the interface numbers them
    pub(crate) fn record(&self, module: &mut gir::Module<'_>, frame: &Frame<'_>) -> gir::Result<Vec<gir::ValueId>> {
        let buffer = self.sprites.buffer();
        let sprites = module.import_buffer(
            &buffer,
            Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
        );
        module.set_name(sprites, "sprites");

        let drawn = frame.map_views.iter().filter(|view| !view.rect.is_empty());
        let mut images = Vec::with_capacity(self.culled.len());
        for (index, (view, culled)) in drawn.zip(&self.culled).enumerate() {
            images.push(scene::record(
                module,
                &self.pipelines,
                &Scene {
                    name: &format!("map view {index}"),
                    extent: gir::Extent3D::new(view.rect.width, view.rect.height, 1),
                    camera: CameraPush::new(view),
                    sprites,
                    culled,
                    show_areas: frame.show_areas,
                    show_area_outlines: frame.show_area_outlines,
                    blur_underlays: frame.underlay_depth > 0,
                    blur_sampler: self.blur_sampler,
                },
            )?);
        }

        Ok(images)
    }
}
