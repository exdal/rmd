mod areas;
mod batch;
mod capture;
mod common;
mod cull;
mod guides;
mod interaction;
mod lights;
mod pipelines;
mod previews;
mod scene;
mod sprites;

#[cfg(test)]
mod fixtures;

use std::time::Instant;

use ash::vk;
use gir::{Access, BufferUsage, Domain};

use self::{
    areas::AreaColors,
    cull::{CullView, CulledSprites},
    interaction::{Interaction, VisibilityId, cursor},
    lights::{LightStore, LightingPush, lit},
    pipelines::Pipelines,
    previews::PreviewStore,
    scene::{CameraPush, Lights, Scene},
    sprites::SpriteStore,
};
use crate::{
    Frame, GpuError, PickRequest, PickResult,
    device::{Device, upload_frame},
    sheets::SheetCache,
};

pub(crate) struct MapPass {
    sprites: SpriteStore,
    previews: PreviewStore,
    lights: LightStore,
    pipelines: Pipelines,
    blur_sampler: vk::Sampler,
    pick_readback: gir::Buffer,
    area_colors: AreaColors,
    culled: Vec<CulledSprites>,
    highlight_started_at: Instant,
}

impl MapPass {
    pub(crate) fn new(device: &mut Device) -> Result<Self, GpuError> {
        let mut sprites = SpriteStore::new(device)?;
        let mut lights = LightStore::new(device).inspect_err(|_| sprites.destroy(device))?;
        let pipelines = Pipelines::new(device).inspect_err(|_| {
            sprites.destroy(device);
            lights.destroy(device);
        })?;
        let blur_sampler = device.create_sampler(vk::Filter::LINEAR).inspect_err(|_| {
            sprites.destroy(device);
            lights.destroy(device);
            pipelines.destroy(device);
        })?;
        let pick_readback = device
            .create_buffer(
                size_of::<u32>() as u64,
                BufferUsage::STORAGE,
                gir::MemoryLocation::GPU_TO_CPU,
                "pick readback",
            )
            .inspect_err(|_| {
                sprites.destroy(device);
                lights.destroy(device);
                pipelines.destroy(device);
                device.destroy_sampler(blur_sampler);
            })?;
        let area_colors = AreaColors::new(device).inspect_err(|_| {
            sprites.destroy(device);
            lights.destroy(device);
            pipelines.destroy(device);
            device.destroy_sampler(blur_sampler);
            device.destroy_buffer(pick_readback);
        })?;

        Ok(Self {
            sprites,
            previews: PreviewStore::new(),
            lights,
            pipelines,
            blur_sampler,
            pick_readback,
            area_colors,
            culled: Vec::new(),
            highlight_started_at: Instant::now(),
        })
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        self.sprites.destroy(device);
        self.previews.destroy(device);
        self.lights.destroy(device);
        self.area_colors.destroy(device);
        self.pipelines.destroy(device);
        device.destroy_sampler(self.blur_sampler);
        device.destroy_buffer(self.pick_readback);
    }

    pub(crate) fn sync(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<(), GpuError> {
        self.sprites.sync(device, frame, &mut self.area_colors.icons)?;
        self.lights.sync(device, frame)?;
        self.previews.sync(device, frame, &mut self.area_colors.icons)?;

        self.cull(frame)
    }

    pub(crate) fn settle(&mut self) {
        self.area_colors.icons.settle();
    }

    pub(crate) fn sheets(&self) -> impl Iterator<Item = u32> + '_ {
        self.sprites
            .sheets()
            .chain(self.previews.sheets())
            .chain(self.area_colors.icons.sheets())
    }

    pub(crate) fn forget_sheets(&mut self, from: usize) {
        self.area_colors.icons.forget_sheets(from);
    }

    pub(crate) fn pick(&self, frame: &Frame<'_>) -> Option<(usize, PickRequest)> {
        let index = frame.picking?;
        let view = frame.map_views.get(index)?;
        let request = view.interaction.mode.pick()?;

        cursor(view).map(|_| (index, request))
    }

    pub(crate) fn read_pick(&self, frame: &Frame<'_>, index: usize) -> Result<PickResult, GpuError> {
        let mut bytes = [0; 4];
        unsafe { self.pick_readback.read(0, &mut bytes) }?;
        let base = self
            .sprites
            .base(index)
            .ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
        let picked = VisibilityId::from_raw(u32::from_ne_bytes(bytes))
            .and_then(|id| id.sprite_index().checked_sub(base as usize))
            .and_then(|sprite| frame.map_views.get(index)?.sprite_instances.get(sprite))
            .map_or(PickResult::Miss, |sprite| PickResult::Hit(sprite.owner));

        Ok(picked)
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
    pub(crate) fn record(
        &self, module: &mut gir::Module<'_>, frame: &Frame<'_>, sheets: &SheetCache,
    ) -> gir::Result<Vec<gir::ValueId>> {
        let buffer = self.sprites.buffer();
        let sprites = module.import_buffer(
            &buffer,
            Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
        );
        module.set_name(sprites, "sprites");
        let area_colors = self.area_colors.import(module);
        self.area_colors
            .record(module, self.pipelines.area_color, area_colors, sheets);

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

        let picking = self.pick(frame).map(|(index, _)| index);
        let elapsed = self.highlight_started_at.elapsed();

        let mut images = Vec::with_capacity(self.culled.len());
        for (number, ((index, view), culled)) in drawn.zip(&self.culled).enumerate() {
            let name = format!("map view {number}");
            let visible = upload_frame(module, BufferUsage::STORAGE, &culled.visible)?;
            module.set_name(visible, &format!("{name} visible sprite indices"));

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

            let extent = gir::Extent3D::new(view.rect.width, view.rect.height, 1);
            let interaction = Interaction::new(view, picking == Some(index), elapsed);
            let scene = Scene {
                name: &name,
                extent,
                camera,
                sprites,
                visible,
                culled,
                sheets,
                area_colors,
                show_areas: frame.show_areas,
                show_area_outlines: frame.show_area_outlines,
                draws_area_outlines: frame.show_area_outlines || view.focused_area.is_some(),
                blur_sampler: self.blur_sampler,
                lights,
                visibility: interaction::visibility(module, &interaction, extent, &name),
                node_mode: interaction.node_mode,
            };
            let image = scene::record(module, &self.pipelines, &scene);
            interaction::record(module, &self.pipelines, &scene, image, &interaction, self.pick_readback)?;

            if let Some(preview) = view.preview.filter(|preview| !preview.sprites.is_empty()) {
                let uploaded = self.previews.get(number).ok_or(gir::Error::InvalidProgram)?;
                let camera = CameraPush::shifted(view.camera, preview.offset);
                previews::record(
                    module,
                    &self.pipelines,
                    sheets,
                    area_colors,
                    uploaded,
                    camera,
                    frame,
                    image,
                    &name,
                )?;
            }

            images.push(image);
        }

        if self.area_colors.icons.is_pending() {
            module.export(
                area_colors,
                Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
                Domain::GRAPHICS,
            );
        }

        Ok(images)
    }
}
