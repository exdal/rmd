use ash::vk;
use gir::Access;

use crate::{
    device::{BindlessTable, Device, Texture, TextureUpload},
    error::GpuError,
    map::SPRITE_TEXTURE_CAPACITY,
    texture::{TextureCatalog, TextureData},
};

const SHEET_RESERVE: usize = 8192;
const FALLBACK_EXTENT: vk::Extent2D = vk::Extent2D { width: 1, height: 1 };

pub(crate) struct SheetCache {
    sheets: Vec<Sheet>,
    fallback: Texture,
    sampler: vk::Sampler,
    table: BindlessTable,
}

struct Sheet {
    data: TextureData,
    texture: Option<Texture>,
}

impl SheetCache {
    pub(crate) fn new(device: &mut Device, requested: usize) -> Result<Self, GpuError> {
        let limit = device.limits.max_bindless_textures.min(SPRITE_TEXTURE_CAPACITY);
        let reserve = SHEET_RESERVE.min(limit as usize);
        let capacity = descriptor_capacity(requested.max(reserve), limit)?;

        let table = device.create_bindless_table(capacity)?;
        let sampler = device
            .create_sampler(vk::Filter::NEAREST)
            .inspect_err(|_| device.destroy_bindless_table(table))?;
        let fallback = device
            .create_texture(FALLBACK_EXTENT, gir::Format::RGBA8_SRGB, "fallback sheet")
            .inspect_err(|_| {
                device.destroy_sampler(sampler);
                device.destroy_bindless_table(table);
            })?;
        let mut cache = Self {
            sheets: Vec::new(),
            fallback,
            sampler,
            table,
        };

        let upload = TextureUpload {
            image: fallback.image,
            pixels: &[0; 4],
            offset: vk::Offset2D::default(),
            extent: FALLBACK_EXTENT,
            current: Access::NONE,
            resting: Access::FRAGMENT_SAMPLED | Access::COMPUTE_SAMPLED,
        };
        device
            .upload_textures(&[upload])
            .inspect_err(|_| cache.destroy(device))?;
        cache.write_descriptors(device);

        Ok(cache)
    }

    pub(crate) fn destroy(&mut self, device: &Device) {
        self.unload(device, 0);
        device.destroy_texture(self.fallback);
        device.destroy_sampler(self.sampler);
        device.destroy_bindless_table(self.table);
    }

    pub(crate) fn table(&self) -> &BindlessTable {
        &self.table
    }

    pub(crate) fn capacity(&self) -> usize {
        self.table.count() as usize
    }

    pub(crate) fn set_catalog(&mut self, device: &mut Device, catalog: &TextureCatalog) -> Result<(), GpuError> {
        let requested = u32::try_from(catalog.len()).map_err(|_| GpuError::TextureUploadTooLarge)?;
        if requested > self.table.count() {
            return Err(GpuError::TextureCapacityExceeded {
                requested,
                capacity: self.table.count(),
            });
        }

        let textures = catalog.textures();
        let kept = kept_sheets(self.sheets.iter().map(|sheet| &sheet.data), textures);
        if kept == self.sheets.len() && kept == textures.len() {
            return Ok(());
        }

        device.wait_idle()?;

        self.unload(device, kept);
        self.sheets.truncate(kept);
        self.sheets.extend(new_sheets(&textures[kept..]));

        let uploaded = self
            .upload_builtins(device, kept)
            .inspect_err(|_| self.unload(device, kept));
        self.write_descriptors(device);

        uploaded
    }

    pub(crate) fn image(&self, index: usize) -> Option<gir::Image> {
        let sheet = self.sheets.get(index)?;
        let texture = sheet.texture.unwrap_or(self.fallback);

        Some(texture.image)
    }

    fn upload_builtins(&mut self, device: &mut Device, from: usize) -> Result<(), GpuError> {
        let limit = device.limits.max_image_dimension_2d.min(u16::MAX.into());
        let mut uploads = Vec::new();

        for index in builtin_sheets(&self.sheets[from..])
            .into_iter()
            .map(|index| index + from)
        {
            let sheet = &mut self.sheets[index];
            let Some(pixels) = sheet.data.builtin_pixels() else {
                continue;
            };

            let (width, height) = (sheet.data.width(), sheet.data.height());
            if width > limit || height > limit {
                let error = GpuError::TextureSheetTooLarge {
                    path: sheet.data.source().to_string(),
                    width,
                    height,
                    limit,
                };
                log::warn!("sprite sheet unavailable: {error}");

                continue;
            }

            let extent = vk::Extent2D { width, height };
            let texture = device.create_texture(extent, gir::Format::RGBA8_SRGB, &format!("sprite sheet {index}"))?;
            sheet.texture = Some(texture);
            uploads.push(TextureUpload {
                image: texture.image,
                pixels,
                offset: vk::Offset2D::default(),
                extent,
                current: Access::NONE,
                resting: Access::FRAGMENT_SAMPLED | Access::COMPUTE_SAMPLED,
            });
        }

        if !uploads.is_empty() {
            device.upload_textures(&uploads)?;
        }

        Ok(())
    }

    fn unload(&mut self, device: &Device, from: usize) {
        for sheet in &mut self.sheets[from..] {
            if let Some(texture) = sheet.texture.take() {
                device.destroy_texture(texture);
            }
        }
    }

    fn write_descriptors(&self, device: &Device) {
        let info = vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(self.fallback.view)
            // gir keeps sampled images in the general layout
            .image_layout(vk::ImageLayout::GENERAL);
        let mut infos = vec![info; self.table.count() as usize];

        for (info, sheet) in infos.iter_mut().zip(&self.sheets) {
            if let Some(texture) = sheet.texture {
                info.image_view = texture.view;
            }
        }

        device.write_bindless_table(&self.table, &infos);
    }
}

impl Sheet {
    fn new(data: TextureData) -> Self {
        Self { data, texture: None }
    }
}

fn descriptor_capacity(requested: usize, limit: u32) -> Result<u32, GpuError> {
    let requested = u32::try_from(requested).map_err(|_| GpuError::TextureUploadTooLarge)?;
    if requested > limit {
        return Err(GpuError::TooManyTextures { requested, limit });
    }

    Ok(requested.max(1))
}

fn new_sheets(textures: &[TextureData]) -> Vec<Sheet> {
    textures.iter().cloned().map(Sheet::new).collect()
}

fn kept_sheets<'a>(old: impl IntoIterator<Item = &'a TextureData>, new: &[TextureData]) -> usize {
    old.into_iter().zip(new).take_while(|(old, new)| old == new).count()
}

fn builtin_sheets(sheets: &[Sheet]) -> Vec<usize> {
    sheets
        .iter()
        .enumerate()
        .filter(|(_, sheet)| sheet.data.builtin_pixels().is_some())
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use dmi::{
        IconFile, IconSource,
        metadata::{IconState, Metadata},
    };

    use super::*;

    fn sheet_catalog() -> TextureCatalog {
        let mut catalog = TextureCatalog::new();
        let file = IconFile {
            source: IconSource::Path(PathBuf::from("test.dmi")),
            metadata: Metadata {
                version: String::from("4.0"),
                width: 32,
                height: 32,
                states: vec![IconState {
                    name: String::from("a"),
                    dirs: 1,
                    frames: 1,
                    ..Default::default()
                }],
            },
            sheet_width: 32,
            sheet_height: 32,
            pixels: vec![0; 32 * 32 * 4],
        };
        catalog.insert("test.dmi", &file).expect("insert sheet");
        catalog.insert_missing_icon().expect("insert missing icon");
        catalog.insert("other.dmi", &file).expect("insert sheet");

        catalog
    }

    #[test]
    fn descriptor_capacity_matches_the_catalog_and_keeps_one_fallback_slot() {
        assert_eq!(descriptor_capacity(8, 10), Ok(8));
        assert_eq!(descriptor_capacity(0, 10), Ok(1));
        assert_eq!(
            descriptor_capacity(11, 10),
            Err(GpuError::TooManyTextures {
                requested: 11,
                limit: 10,
            })
        );
    }

    #[test]
    fn new_sheets_start_unloaded_and_only_builtins_are_uploaded() {
        let catalog = sheet_catalog();
        let sheets = new_sheets(catalog.textures());

        assert_eq!(sheets.len(), 3);
        assert!(sheets.iter().all(|sheet| sheet.texture.is_none()));
        assert_eq!(builtin_sheets(&sheets), [1]);
    }

    #[test]
    fn kept_sheets_is_the_common_prefix() {
        let catalog = sheet_catalog();
        let all = catalog.textures();

        assert_eq!(kept_sheets(&all[..2], all), 2);
        assert_eq!(kept_sheets(all, all), 3);
        assert_eq!(kept_sheets(all, &all[..1]), 1);
        assert_eq!(kept_sheets(all, &[all[0].clone(), all[0].clone(), all[2].clone()]), 1);
        assert_eq!(kept_sheets(all, &[all[1].clone()]), 0);
        assert_eq!(kept_sheets(&[], all), 0);
    }
}
