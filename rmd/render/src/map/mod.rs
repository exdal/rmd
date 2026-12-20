mod sprites;
mod wire;

#[cfg(test)]
mod fixtures;

use self::sprites::SpriteStore;
pub(crate) use self::wire::SPRITE_TEXTURE_CAPACITY;
use crate::{Frame, GpuError, device::Device, renderer::BLACK};

pub(crate) struct MapPass {
    sprites: SpriteStore,
}

impl MapPass {
    pub(crate) fn new(device: &Device) -> Result<Self, GpuError> {
        Ok(Self {
            sprites: SpriteStore::new(device)?,
        })
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        self.sprites.destroy(device);
    }

    pub(crate) fn sync(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<(), GpuError> {
        self.sprites.sync(device, frame)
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
