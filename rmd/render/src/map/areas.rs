use std::collections::{HashMap, hash_map::Entry};

use gir::{Access, BufferUsage};

use crate::{GpuError, SpriteTexture, device::Device, sheets::SheetCache};

const CAPACITY: u32 = 1 << 16;
const WHITE_INDEX: u32 = 0;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct AreaColorPush {
    source_position: [u32; 2],
    source_size: [u32; 2],
    icon: u32,
}

// a packed color per area icon, the average the area's outline is drawn with
pub(super) struct AreaColors {
    buffer: gir::Buffer,
    pub(super) icons: AreaIcons,
}

impl AreaColors {
    pub(super) fn new(device: &mut Device) -> Result<Self, GpuError> {
        let buffer = device.create_buffer(
            u64::from(CAPACITY) * size_of::<u32>() as u64,
            BufferUsage::STORAGE | BufferUsage::TRANSFER_DST,
            gir::MemoryLocation::GPU_ONLY,
            "area colors",
        )?;
        device
            .upload_buffer(buffer, &[(u64::from(WHITE_INDEX), &[u8::MAX; size_of::<u32>()])])
            .inspect_err(|_| device.destroy_buffer(buffer))?;

        Ok(Self {
            buffer,
            icons: AreaIcons::default(),
        })
    }

    pub(super) fn destroy(&self, device: &Device) {
        device.destroy_buffer(self.buffer);
    }

    pub(super) fn import(&self, module: &mut gir::Module<'_>) -> gir::ValueId {
        let colors = module.import_buffer(
            &self.buffer,
            Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
        );
        module.set_name(colors, "area colors");

        colors
    }

    // averages the pending icons
    pub(super) fn record(
        &self, module: &mut gir::Module<'_>, pipeline: gir::PipelineId, colors: gir::ValueId, sheets: &SheetCache,
    ) {
        if !self.icons.is_pending() {
            return;
        }

        let icons = self
            .icons
            .pending
            .iter()
            .map(|&(texture, icon)| {
                let sheet = module.import_image(
                    &sheets.image_or_fallback(texture.index),
                    Access::FRAGMENT_SAMPLED | Access::COMPUTE_SAMPLED,
                );
                let push = AreaColorPush {
                    source_position: texture.source_position,
                    source_size: [texture.width, texture.height],
                    icon,
                };

                (sheet, push)
            })
            .collect::<Vec<_>>();
        let mut sampled = icons.iter().map(|&(sheet, _)| sheet).collect::<Vec<_>>();
        sampled.sort_unstable();
        sampled.dedup();

        let mut attachments = vec![(colors, Access::COMPUTE_RW)];
        attachments.extend(sampled.into_iter().map(|sheet| (sheet, Access::COMPUTE_SAMPLED)));
        let sampler = gir::Sampler::from(sheets.sampler());
        module
            .begin_compute(&attachments)
            .with_name("area colors")
            .bind_compute_pipeline(pipeline)
            .bind_buffer(0, 1, colors)
            .record(move |recorder| {
                for (sheet, push) in &icons {
                    let Some((sheet, _)) = recorder.image(*sheet) else {
                        log::error!("the area color pass lost one of its sheets");
                        return;
                    };

                    recorder
                        .bind_texture(0, 0, &sheet, sampler)
                        .push_constants(0, push)
                        .dispatch(1, 1, 1);
                }
            })
            .end_compute();
    }
}

#[derive(Default)]
pub(super) struct AreaIcons {
    colors: HashMap<SpriteTexture, AreaColor>,
    // the icons the next frame averages, with their indices
    pending: Vec<(SpriteTexture, u32)>,
}

struct AreaColor {
    index: u32,
    // its sheet was replaced since it was averaged
    is_stale: bool,
}

impl AreaIcons {
    pub(super) fn index(&mut self, texture: SpriteTexture) -> u32 {
        if texture.width == 0 || texture.height == 0 {
            return WHITE_INDEX;
        }

        let next = self.colors.len() as u32 + 1;
        let index = match self.colors.entry(texture) {
            Entry::Occupied(held) if !held.get().is_stale => return held.get().index,
            Entry::Occupied(held) => {
                let color = held.into_mut();
                color.is_stale = false;

                color.index
            },
            Entry::Vacant(free) => {
                let index = if next < CAPACITY {
                    next
                } else {
                    log::warn!("too many area icons, an outline stays white");

                    WHITE_INDEX
                };

                free.insert(AreaColor { index, is_stale: false }).index
            },
        };

        if index != WHITE_INDEX {
            self.pending.push((texture, index));
        }

        index
    }

    pub(super) fn forget_sheets(&mut self, from: usize) {
        for (texture, color) in &mut self.colors {
            let is_pending = self.pending.iter().any(|(held, _)| held == texture);
            color.is_stale |= texture.index as usize >= from && !is_pending;
        }
    }

    pub(super) fn sheets(&self) -> impl Iterator<Item = u32> + '_ {
        self.pending.iter().map(|(texture, _)| texture.index)
    }

    pub(super) fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn settle(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use super::*;
    use crate::shaders::AREA_COLOR_COMP;

    fn icon(index: u32, x: u32) -> SpriteTexture {
        SpriteTexture {
            index,
            source_position: [x, 0],
            width: 32,
            height: 32,
        }
    }

    #[test]
    fn an_icon_is_averaged_once_however_many_sprites_use_it() {
        let mut icons = AreaIcons::default();
        let first = icons.index(icon(3, 0));

        assert_eq!(icons.index(icon(3, 0)), first);
        assert_ne!(icons.index(icon(3, 32)), first);
        assert_ne!(icons.index(icon(4, 0)), first);
        assert_eq!(icons.sheets().collect::<Vec<_>>(), [3, 3, 4]);

        icons.settle();
        assert_eq!(icons.index(icon(3, 0)), first);
        assert_eq!(icons.sheets().count(), 0);
    }

    #[test]
    fn an_area_without_an_icon_takes_the_white_color() {
        let mut icons = AreaIcons::default();

        assert_eq!(icons.index(SpriteTexture::default()), WHITE_INDEX);
        assert_eq!(icons.sheets().count(), 0);
        assert_ne!(icons.index(icon(0, 0)), WHITE_INDEX);
    }

    #[test]
    fn a_replaced_sheet_averages_its_icons_again_in_place() {
        let mut icons = AreaIcons::default();
        let kept = icons.index(icon(1, 0));
        let replaced = icons.index(icon(2, 0));
        icons.settle();
        icons.forget_sheets(2);

        assert_eq!(icons.index(icon(1, 0)), kept);
        assert_eq!(icons.index(icon(2, 0)), replaced);
        assert_eq!(icons.index(icon(2, 0)), replaced);
        assert_eq!(icons.sheets().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_sheet_replaced_before_its_icon_was_averaged_adds_nothing() {
        let mut icons = AreaIcons::default();
        let index = icons.index(icon(2, 0));
        icons.forget_sheets(0);

        assert_eq!(icons.index(icon(2, 0)), index);
        assert_eq!(icons.sheets().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_full_buffer_leaves_further_icons_white() {
        let mut icons = AreaIcons::default();
        let last = CAPACITY - 1;
        for x in 1..last {
            icons.index(icon(0, x));
        }

        assert_eq!(icons.index(icon(0, last)), last);
        icons.settle();
        assert_eq!(icons.index(icon(0, last + 1)), WHITE_INDEX);
        icons.forget_sheets(0);
        assert_eq!(icons.index(icon(0, last + 1)), WHITE_INDEX);
        assert_eq!(icons.sheets().count(), 0);
    }

    #[test]
    fn area_color_compute_layout_matches_the_host() {
        assert_eq!(AREA_COLOR_COMP.reflection.local_size, [64, 1, 1]);
        assert_eq!(AREA_COLOR_COMP.reflection.push_constant_offset, 0);
        assert_eq!(
            AREA_COLOR_COMP.reflection.push_constant_size as usize,
            size_of::<AreaColorPush>()
        );

        let mut usages = AREA_COLOR_COMP
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding, binding.descriptor_type, binding.usage))
            .collect::<Vec<_>>();
        usages.sort_unstable_by_key(|usage| (usage.0, usage.1));

        assert_eq!(
            usages,
            [
                (0, 0, DescriptorType::COMBINED_IMAGE_SAMPLER, DescriptorUsage::SAMPLED),
                (0, 1, DescriptorType::STORAGE_BUFFER, DescriptorUsage::READ_WRITE),
            ]
        );
    }
}
