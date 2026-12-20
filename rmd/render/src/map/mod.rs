mod cull;
mod sprites;
mod wire;

#[cfg(test)]
mod fixtures;

use ash::vk;

pub(crate) use self::wire::SPRITE_TEXTURE_CAPACITY;
use self::{
    cull::{CullView, CulledSprites},
    sprites::SpriteStore,
};
use crate::{Frame, GpuError, device::Device, renderer::BLACK};

pub(crate) struct MapPass {
    sprites: SpriteStore,
    culled: Vec<CulledSprites>,
}

impl MapPass {
    pub(crate) fn new(device: &Device) -> Result<Self, GpuError> {
        Ok(Self {
            sprites: SpriteStore::new(device)?,
            culled: Vec::new(),
        })
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        self.sprites.destroy(device);
    }

    pub(crate) fn sync(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<(), GpuError> {
        self.sprites.sync(device, frame)?;

        self.cull(frame)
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
    pub(crate) fn record(&self, module: &mut gir::Module<'_>, frame: &Frame<'_>) -> Vec<gir::ValueId> {
        frame
            .map_views
            .iter()
            .filter(|view| !view.rect.is_empty())
            .enumerate()
            .map(|(index, view)| {
                let scene = module.transient_image(&gir::ImageInfo {
                    extent: gir::Extent3D::new(view.rect.width, view.rect.height, 1),
                    format: gir::Format::RGBA8_SRGB,
                    usage: gir::ImageUsage::COLOR_ATTACHMENT | gir::ImageUsage::SAMPLED,
                    name: Some(&format!("map view {index} scene")),
                    ..Default::default()
                });
                module.clear(scene, &BLACK);

                scene
            })
            .collect()
    }
}
