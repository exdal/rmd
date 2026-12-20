use std::ops::Range;

use ash::vk;
use dmi::IconFile;
use gir::Access;

use crate::{
    device::{BindlessTable, Device, Texture, TextureUpload},
    error::GpuError,
    map::SPRITE_TEXTURE_CAPACITY,
    texture::{TextureCatalog, TextureData},
};

const SHEET_RESERVE: usize = 8192;
const SHEET_BUDGET_BYTES: usize = 512 * 1024 * 1024;
const UPLOAD_BATCH_BYTES: usize = 64 * 1024 * 1024;
const FALLBACK_EXTENT: vk::Extent2D = vk::Extent2D { width: 1, height: 1 };

pub(crate) struct SheetCache {
    sheets: Vec<Sheet>,
    frame: u64,
    fallback: Texture,
    sampler: vk::Sampler,
    table: BindlessTable,
}

struct Sheet {
    data: TextureData,
    state: SheetState,
}

enum SheetState {
    Unloaded,
    Loaded { texture: Texture, last_used: u64 },
    Failed,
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
            frame: 0,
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

        let builtins = builtin_sheets(&self.sheets[kept..])
            .into_iter()
            .map(|index| index + kept)
            .collect::<Vec<_>>();
        let uploaded = self
            .upload(device, &builtins)
            .inspect_err(|_| self.unload(device, kept));
        self.write_descriptors(device);

        uploaded
    }

    pub(crate) fn load(&mut self, device: &mut Device, requested: &[u32]) -> Result<(), GpuError> {
        self.frame += 1;

        for &index in requested {
            if let Some(Sheet {
                state: SheetState::Loaded { last_used, .. },
                ..
            }) = self.sheets.get_mut(index as usize)
            {
                *last_used = self.frame;
            }
        }

        let unloaded = unloaded_sheets(&self.sheets, requested);
        if unloaded.is_empty() {
            return Ok(());
        }

        device.wait_idle()?;
        self.evict(device, &unloaded, requested);

        let uploaded = self.upload(device, &unloaded);
        self.write_descriptors(device);

        uploaded
    }

    pub(crate) fn image(&self, index: usize) -> Option<gir::Image> {
        let sheet = self.sheets.get(index)?;
        let texture = match sheet.state {
            SheetState::Loaded { texture, .. } => texture,
            SheetState::Unloaded | SheetState::Failed => self.fallback,
        };

        Some(texture.image)
    }

    fn evict(&mut self, device: &Device, incoming: &[usize], requested: &[u32]) {
        let incoming_bytes = incoming.iter().fold(0usize, |total, &index| {
            total.saturating_add(self.sheets[index].data.decoded_bytes())
        });
        let mut pinned = vec![false; self.sheets.len()];
        for &index in requested {
            if let Some(is_pinned) = pinned.get_mut(index as usize) {
                *is_pinned = true;
            }
        }

        for (is_pinned, sheet) in pinned.iter_mut().zip(&self.sheets) {
            *is_pinned |= sheet.data.builtin_pixels().is_some();
        }

        let usages = sheet_usages(&self.sheets, &pinned);
        for index in sheets_to_evict(&usages, incoming_bytes, SHEET_BUDGET_BYTES) {
            let state = std::mem::replace(&mut self.sheets[index].state, SheetState::Unloaded);
            if let SheetState::Loaded { texture, .. } = state {
                device.destroy_texture(texture);
            }
        }
    }

    fn upload(&mut self, device: &mut Device, indices: &[usize]) -> Result<(), GpuError> {
        let limit = device.limits.max_image_dimension_2d.min(u16::MAX.into());
        let sizes = indices
            .iter()
            .map(|&index| self.sheets[index].data.decoded_bytes())
            .collect::<Vec<_>>();
        let ranges = batch_ranges(&sizes, UPLOAD_BATCH_BYTES).ok_or(GpuError::TextureUploadTooLarge)?;

        for range in ranges {
            self.upload_batch(device, &indices[range], limit)?;
        }

        Ok(())
    }

    fn upload_batch(&mut self, device: &mut Device, batch: &[usize], limit: u32) -> Result<(), GpuError> {
        let mut files = Vec::with_capacity(batch.len());
        for &index in batch {
            let sheet = &mut self.sheets[index];
            match read_sheet(&sheet.data, limit) {
                Ok(file) => files.push((index, file)),
                Err(error) => {
                    log::warn!("sprite sheet unavailable: {error}");
                    sheet.state = SheetState::Failed;
                },
            }
        }

        let mut created: Vec<(usize, Texture)> = Vec::with_capacity(files.len());
        let mut uploads = Vec::with_capacity(files.len());
        for (index, file) in &files {
            let data = &self.sheets[*index].data;
            let Some(pixels) = data
                .builtin_pixels()
                .or(file.as_ref().map(|file| file.pixels.as_slice()))
            else {
                continue;
            };

            let extent = vk::Extent2D {
                width: data.width(),
                height: data.height(),
            };
            let texture = device
                .create_texture(extent, gir::Format::RGBA8_SRGB, &format!("sprite sheet {index}"))
                .inspect_err(|_| destroy_textures(device, &created))?;
            created.push((*index, texture));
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
            device
                .upload_textures(&uploads)
                .inspect_err(|_| destroy_textures(device, &created))?;
        }

        for (index, texture) in created {
            self.sheets[index].state = SheetState::Loaded {
                texture,
                last_used: self.frame,
            };
        }

        Ok(())
    }

    fn unload(&mut self, device: &Device, from: usize) {
        for sheet in &mut self.sheets[from..] {
            let state = std::mem::replace(&mut sheet.state, SheetState::Unloaded);
            if let SheetState::Loaded { texture, .. } = state {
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
            if let SheetState::Loaded { texture, .. } = sheet.state {
                info.image_view = texture.view;
            }
        }

        device.write_bindless_table(&self.table, &infos);
    }
}

impl Sheet {
    fn new(data: TextureData) -> Self {
        Self {
            data,
            state: SheetState::Unloaded,
        }
    }

    fn is_unloaded(&self) -> bool {
        matches!(self.state, SheetState::Unloaded)
    }
}

#[derive(Debug, Clone, Copy)]
struct SheetUsage {
    bytes: usize,
    last_used: Option<u64>,
    is_pinned: bool,
}

fn destroy_textures(device: &Device, textures: &[(usize, Texture)]) {
    for &(_, texture) in textures {
        device.destroy_texture(texture);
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

fn unloaded_sheets(sheets: &[Sheet], requested: &[u32]) -> Vec<usize> {
    let mut indices: Vec<usize> = requested
        .iter()
        .map(|&index| index as usize)
        .filter(|&index| sheets.get(index).is_some_and(Sheet::is_unloaded))
        .collect();
    indices.sort_unstable();
    indices.dedup();

    indices
}

fn read_sheet(data: &TextureData, dimension_limit: u32) -> Result<Option<IconFile>, GpuError> {
    if data.width() > dimension_limit || data.height() > dimension_limit {
        return Err(GpuError::TextureSheetTooLarge {
            path: data.source().to_string(),
            width: data.width(),
            height: data.height(),
            limit: dimension_limit,
        });
    }

    if data.builtin_pixels().is_some() {
        return Ok(None);
    }

    let file = IconFile::load_source(data.source().clone()).map_err(|error| GpuError::TextureLoad {
        path: data.source().to_string(),
        message: error.to_string(),
    })?;
    if file.sheet_width != data.width() || file.sheet_height != data.height() {
        return Err(GpuError::TextureSourceChanged {
            path: data.source().to_string(),
            expected_width: data.width(),
            expected_height: data.height(),
            actual_width: file.sheet_width,
            actual_height: file.sheet_height,
        });
    }

    Ok(Some(file))
}

fn sheet_usages(sheets: &[Sheet], pinned: &[bool]) -> Vec<SheetUsage> {
    sheets
        .iter()
        .zip(pinned)
        .map(|(sheet, &is_pinned)| SheetUsage {
            bytes: sheet.data.decoded_bytes(),
            last_used: match sheet.state {
                SheetState::Loaded { last_used, .. } => Some(last_used),
                SheetState::Unloaded | SheetState::Failed => None,
            },
            is_pinned,
        })
        .collect()
}

fn loaded_bytes(sheets: &[SheetUsage]) -> usize {
    sheets
        .iter()
        .filter(|sheet| sheet.last_used.is_some())
        .fold(0usize, |total, sheet| total.saturating_add(sheet.bytes))
}

fn sheets_to_evict(sheets: &[SheetUsage], incoming_bytes: usize, budget: usize) -> Vec<usize> {
    let mut total = loaded_bytes(sheets).saturating_add(incoming_bytes);
    if total <= budget {
        return Vec::new();
    }

    let mut candidates = sheets
        .iter()
        .enumerate()
        .filter(|(_, sheet)| !sheet.is_pinned)
        .filter_map(|(index, sheet)| Some((index, sheet.last_used?)))
        .collect::<Vec<(_, _)>>();
    candidates.sort_by_key(|&(index, last_used)| (last_used, index));

    let mut evicted = Vec::new();
    for (index, _) in candidates {
        if total <= budget {
            break;
        }

        total = total.saturating_sub(sheets[index].bytes);
        evicted.push(index);
    }

    evicted
}

fn batch_ranges(sizes: &[usize], budget: usize) -> Option<Vec<Range<usize>>> {
    if budget == 0 && !sizes.is_empty() {
        return None;
    }

    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut bytes = 0usize;

    for (index, size) in sizes.iter().copied().enumerate() {
        let next = bytes.checked_add(size)?;
        if index > start && next > budget {
            ranges.push(start..index);
            start = index;
            bytes = size;
        } else {
            bytes = next;
        }
    }

    if start < sizes.len() {
        ranges.push(start..sizes.len());
    }

    Some(ranges)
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
        assert!(sheets.iter().all(|sheet| matches!(sheet.state, SheetState::Unloaded)));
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

    fn usage(last_used: Option<u64>, is_pinned: bool) -> SheetUsage {
        SheetUsage {
            bytes: 100,
            last_used,
            is_pinned,
        }
    }

    #[test]
    fn nothing_is_evicted_while_under_budget() {
        let sheets = [usage(Some(1), false), usage(Some(2), false)];

        assert!(sheets_to_evict(&sheets, 100, 300).is_empty());
        assert_eq!(loaded_bytes(&sheets), 200);
    }

    #[test]
    fn eviction_takes_least_recently_used_until_under_budget() {
        let sheets = [
            usage(Some(5), false),
            usage(Some(1), false),
            usage(Some(3), false),
            usage(Some(2), false),
        ];

        assert_eq!(sheets_to_evict(&sheets, 100, 300), [1, 3]);
    }

    #[test]
    fn pinned_unloaded_and_failed_sheets_are_never_evicted() {
        let sheets = [
            usage(Some(1), true),
            usage(None, false),
            usage(Some(2), false),
            usage(Some(3), true),
        ];

        assert_eq!(sheets_to_evict(&sheets, 500, 100), [2]);
    }

    #[test]
    fn requested_sheets_keep_only_unloaded_in_range_unique_indices() {
        let catalog = sheet_catalog();
        let mut sheets = new_sheets(catalog.textures());
        sheets[0].state = SheetState::Failed;

        assert_eq!(unloaded_sheets(&sheets, &[2, 1, 2, 0, 3, u32::MAX]), [1, 2]);
        assert!(unloaded_sheets(&sheets, &[0, 7]).is_empty());
        assert!(unloaded_sheets(&sheets, &[]).is_empty());
    }

    #[test]
    fn large_uploads_are_split_at_texture_boundaries() {
        let half = UPLOAD_BATCH_BYTES / 2;
        let ranges = batch_ranges(&[half, half, 4], UPLOAD_BATCH_BYTES).expect("valid ranges");

        assert_eq!(ranges, vec![0..2, 2..3]);
    }

    #[test]
    fn one_oversized_texture_gets_its_own_batch() {
        let ranges = batch_ranges(&[UPLOAD_BATCH_BYTES + 4, 4], UPLOAD_BATCH_BYTES).expect("valid ranges");

        assert_eq!(ranges, vec![0..1, 1..2]);
    }
}
