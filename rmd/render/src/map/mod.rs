mod areas;
mod common;
mod cull;
mod lights;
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
    lights::{LightStore, LightingPush, lit},
    pipelines::Pipelines,
    scene::{CameraPush, Lights, Scene},
    sprites::SpriteStore,
};
use crate::{
    Frame, GpuError,
    device::{BindlessTable, Device},
};

pub(crate) struct MapPass {
    sprites: SpriteStore,
    lights: LightStore,
    pipelines: Pipelines,
    blur_sampler: vk::Sampler,
    area_group_limit: u32,
    culled: Vec<CulledSprites>,
}

impl MapPass {
    pub(crate) fn new(device: &Device, table: &BindlessTable) -> Result<Self, GpuError> {
        let mut sprites = SpriteStore::new(device)?;
        let mut lights = LightStore::new(device).inspect_err(|_| sprites.destroy(device))?;
        let pipelines = Pipelines::new(device, table).inspect_err(|_| {
            sprites.destroy(device);
            lights.destroy(device);
        })?;
        let blur_sampler = device.create_sampler(vk::Filter::LINEAR).inspect_err(|_| {
            sprites.destroy(device);
            lights.destroy(device);
            pipelines.destroy(device);
        })?;

        Ok(Self {
            sprites,
            lights,
            pipelines,
            blur_sampler,
            area_group_limit: device.limits.max_compute_work_group_count_x,
            culled: Vec::new(),
        })
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        self.sprites.destroy(device);
        self.lights.destroy(device);
        self.pipelines.destroy(device);
        device.destroy_sampler(self.blur_sampler);
    }

    pub(crate) fn sync(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<(), GpuError> {
        self.sprites.sync(device, frame)?;
        self.lights.sync(device, frame)?;

        self.cull(frame)
    }

    pub(crate) fn settle(&mut self) {
        self.sprites.settle();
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
        areas::record(
            module,
            self.pipelines.area_color,
            sprites,
            self.area_group_limit,
            self.sprites.pending_area_colors(),
        )?;

        let drawn = frame
            .map_views
            .iter()
            .enumerate()
            .filter(|(_, view)| !view.rect.is_empty());
        let tiles = drawn.clone().any(|(_, view)| lit(view).is_some()).then(|| {
            let tiles = module.import_buffer(
                &self.lights.buffer(),
                Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
            );
            module.set_name(tiles, "static light tiles");

            tiles
        });

        let mut images = Vec::with_capacity(self.culled.len());
        for (number, ((index, view), culled)) in drawn.zip(&self.culled).enumerate() {
            let camera = CameraPush::new(view);
            let lights = match (lit(view), tiles) {
                (Some(lighting), Some(tiles)) => {
                    let base = self.lights.base(index).ok_or(gir::Error::InvalidProgram)?;

                    Some(Lights {
                        tiles,
                        push: LightingPush::new(&camera, &lighting, base),
                    })
                },
                _ => None,
            };

            images.push(scene::record(
                module,
                &self.pipelines,
                &Scene {
                    name: &format!("map view {number}"),
                    extent: gir::Extent3D::new(view.rect.width, view.rect.height, 1),
                    camera,
                    sprites,
                    culled,
                    show_areas: frame.show_areas,
                    show_area_outlines: frame.show_area_outlines,
                    draws_area_outlines: frame.show_area_outlines || view.focused_area.is_some(),
                    blur_underlays: frame.underlay_depth > 0,
                    blur_sampler: self.blur_sampler,
                    lights,
                },
            )?);
        }

        Ok(images)
    }
}
