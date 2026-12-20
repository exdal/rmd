use super::common::{GpuSprite, gpu_sprite_offset, gpu_sprite_range, payload_bytes};
use crate::{Frame, GpuError, MapViewFrame, SpriteInstance, UpdateRange, device::Device};

const MIN_VIEW_CAPACITY: usize = 1024;

pub(super) struct SpriteStore {
    buffer: gir::Buffer,
    capacity: usize,
    views: Vec<View>,
    pending_area_colors: Vec<UpdateRange>,
}

struct View {
    revision: u64,
    base: u32,
    count: usize,
    capacity: usize,
    ranges: Vec<LevelRange>,
    sheets: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LevelRange {
    z: u32,
    base: u32,
    count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct VisibleRange {
    pub(super) base: u32,
    pub(super) count: u32,
    pub(super) underlay_count: u32,
}

impl SpriteStore {
    pub(super) fn new(device: &Device) -> Result<Self, GpuError> {
        Ok(Self {
            buffer: allocate(device, MIN_VIEW_CAPACITY, "sprites")?,
            capacity: MIN_VIEW_CAPACITY,
            views: Vec::new(),
            pending_area_colors: Vec::new(),
        })
    }

    pub(super) fn buffer(&self) -> gir::Buffer {
        self.buffer
    }

    pub(super) fn destroy(&mut self, device: &Device) {
        device.destroy_buffer(self.buffer);
    }

    pub(super) fn sync(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<(), GpuError> {
        let is_aligned = self.views.len() == frame.map_views.len();
        if is_aligned
            && self
                .views
                .iter()
                .zip(frame.map_views)
                .all(|(uploaded, view)| uploaded.revision == view.revision)
        {
            return Ok(());
        }

        if is_aligned && self.update(device, frame)? {
            return Ok(());
        }

        let regions = view_regions(frame.map_views.iter().map(|view| view.sprite_instances.len()))?;
        let total = regions.last().map_or(0, |&(base, capacity)| base as usize + capacity);

        let mut payloads = Vec::with_capacity(frame.map_views.len());
        let mut views = Vec::with_capacity(frame.map_views.len());
        for (view, &(base, capacity)) in frame.map_views.iter().zip(&regions) {
            let count = view.sprite_instances.len();
            payloads.push(gpu_sprite_range(
                view.sprite_instances,
                UpdateRange { start: 0, end: count },
            )?);

            views.push(View {
                revision: view.revision,
                base,
                count,
                capacity,
                ranges: level_ranges(view.sprite_instances),
                sheets: sheet_indices(view.sprite_instances),
            });
        }

        let writes = views
            .iter()
            .zip(&payloads)
            .map(|(view, payload)| Ok((gpu_sprite_offset(view.base as usize)?, payload_bytes(payload))))
            .collect::<Result<Vec<_>, GpuError>>()?;

        device.wait_idle()?;
        self.views.clear();

        if self.capacity < total {
            let capacity = total
                .max(MIN_VIEW_CAPACITY)
                .checked_next_power_of_two()
                .ok_or(GpuError::SpriteUploadTooLarge)?;
            let buffer = allocate(device, capacity, "sprites")?;
            device
                .upload_buffer(buffer, &writes)
                .inspect_err(|_| device.destroy_buffer(buffer))?;

            device.destroy_buffer(self.buffer);
            self.buffer = buffer;
            self.capacity = capacity;
        } else {
            device.upload_buffer(self.buffer, &writes)?;
        }

        self.pending_area_colors = views
            .iter()
            .map(|view| UpdateRange {
                start: view.base as usize,
                end: view.base as usize + view.count,
            })
            .collect();
        self.views = views;

        Ok(())
    }

    pub(super) fn pending_area_colors(&self) -> &[UpdateRange] {
        &self.pending_area_colors
    }

    pub(super) fn settle(&mut self) {
        self.pending_area_colors.clear();
    }

    pub(super) fn sheets(&self) -> impl Iterator<Item = u32> + '_ {
        self.views.iter().flat_map(|view| view.sheets.iter().copied())
    }

    pub(super) fn base(&self, view: usize) -> Option<u32> {
        self.views.get(view).map(|view| view.base)
    }

    pub(super) fn is_uploaded(&self, view: usize, revision: u64) -> bool {
        self.views.get(view).is_some_and(|view| view.revision == revision)
    }

    // where the view's sprites start in the buffer and which of them its level shows
    pub(super) fn visible(&self, view: usize, active_z: u32, underlay_depth: u32) -> Option<(u32, VisibleRange)> {
        let view = self.views.get(view)?;

        Some((view.base, visible_range(&view.ranges, active_z, underlay_depth)))
    }

    fn update(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<bool, GpuError> {
        let mut plans = Vec::new();
        for (index, (uploaded, view)) in self.views.iter().zip(frame.map_views).enumerate() {
            if uploaded.revision == view.revision {
                continue;
            }

            let Some(ranges) = plan_sprite_update(uploaded, view) else {
                return Ok(false);
            };
            plans.push((index, ranges));
        }

        let mut payloads = Vec::new();
        for (index, ranges) in &plans {
            let view = &frame.map_views[*index];
            let base = self.views[*index].base as usize;

            for range in ranges {
                let local = UpdateRange {
                    start: range.start - base,
                    end: range.end - base,
                };
                payloads.push((*range, gpu_sprite_range(view.sprite_instances, local)?));
            }
        }

        let writes = payloads
            .iter()
            .map(|(range, payload)| Ok((gpu_sprite_offset(range.start)?, payload_bytes(payload))))
            .collect::<Result<Vec<_>, GpuError>>()?;

        if payloads.iter().any(|(_, payload)| !payload.is_empty()) {
            device.wait_submitted()?;
        }

        device.upload_buffer(self.buffer, &writes)?;

        self.pending_area_colors = merged_ranges(
            self.pending_area_colors
                .iter()
                .copied()
                .chain(plans.iter().flat_map(|(_, ranges)| ranges.iter().copied())),
        );

        for (index, _) in &plans {
            let view = &frame.map_views[*index];
            let uploaded = &mut self.views[*index];
            if uploaded.count != view.sprite_instances.len() {
                uploaded.ranges = level_ranges(view.sprite_instances);
            }

            uploaded.revision = view.revision;
            uploaded.count = view.sprite_instances.len();
        }

        for (index, ranges) in &plans {
            let sprites = frame.map_views[*index].sprite_instances;
            let uploaded = &mut self.views[*index];
            let base = uploaded.base as usize;

            for range in ranges {
                note_sheets(&mut uploaded.sheets, &sprites[range.start - base..range.end - base]);
            }
        }

        Ok(true)
    }
}

pub(super) fn allocate(device: &Device, capacity: usize, name: &str) -> Result<gir::Buffer, GpuError> {
    let size = capacity
        .checked_mul(size_of::<GpuSprite>())
        .and_then(|size| u64::try_from(size).ok())
        .ok_or(GpuError::SpriteUploadTooLarge)?;

    device.create_buffer(
        size,
        gir::BufferUsage::STORAGE | gir::BufferUsage::TRANSFER_DST,
        gir::MemoryLocation::GPU_ONLY,
        name,
    )
}

fn view_regions(counts: impl Iterator<Item = usize>) -> Result<Vec<(u32, usize)>, GpuError> {
    let mut regions = Vec::new();
    let mut next = 0usize;
    for count in counts {
        let capacity = count
            .checked_add(count / 4)
            .ok_or(GpuError::SpriteUploadTooLarge)?
            .max(MIN_VIEW_CAPACITY);
        let base = u32::try_from(next).map_err(|_| GpuError::SpriteUploadTooLarge)?;
        next = next.checked_add(capacity).ok_or(GpuError::SpriteUploadTooLarge)?;
        u32::try_from(next).map_err(|_| GpuError::SpriteUploadTooLarge)?;

        regions.push((base, capacity));
    }

    Ok(regions)
}

fn plan_sprite_update(uploaded: &View, view: &MapViewFrame<'_>) -> Option<Vec<UpdateRange>> {
    let updates = updates_since(view.pending_updates, uploaded.revision, |update| {
        update.previous_revision
    })?;
    let len = view.sprite_instances.len();
    let ranges = merged_ranges(updates.iter().flat_map(|update| update.sprites.iter().copied()));
    let is_valid = len <= uploaded.capacity
        && ranges.iter().all(|range| valid_update_range(Some(*range), len))
        && (uploaded.count == len || !ranges.is_empty());
    if !is_valid {
        return None;
    }

    let base = uploaded.base as usize;

    Some(
        ranges
            .into_iter()
            .map(|range| UpdateRange {
                start: base + range.start,
                end: base + range.end,
            })
            .collect(),
    )
}

pub(super) fn updates_since<T>(updates: &[T], uploaded: u64, previous_revision: impl Fn(&T) -> u64) -> Option<&[T]> {
    let start = updates
        .iter()
        .position(|update| previous_revision(update) == uploaded)?;

    Some(&updates[start..])
}

pub(super) fn merged_ranges(ranges: impl Iterator<Item = UpdateRange>) -> Vec<UpdateRange> {
    let mut ranges = ranges.collect::<Vec<_>>();
    ranges.sort_unstable_by_key(|range| range.start);
    ranges.dedup_by(|next, kept| {
        let is_joined = next.start <= kept.end;
        if is_joined {
            kept.end = kept.end.max(next.end);
        }

        is_joined
    });

    ranges
}

pub(super) fn valid_update_range(range: Option<UpdateRange>, len: usize) -> bool {
    range.is_none_or(|range| range.start <= range.end && range.end <= len)
}

pub(super) fn sheet_indices(sprites: &[SpriteInstance]) -> Vec<u32> {
    let mut sheets = Vec::new();
    note_sheets(&mut sheets, sprites);

    sheets
}

fn note_sheets(sheets: &mut Vec<u32>, sprites: &[SpriteInstance]) {
    sheets.extend(sprites.iter().map(|sprite| sprite.texture.index));
    sheets.sort_unstable();
    sheets.dedup();
}

fn level_ranges(sprite_instances: &[SpriteInstance]) -> Vec<LevelRange> {
    let mut ranges: Vec<LevelRange> = Vec::new();

    for (index, sprite) in sprite_instances.iter().enumerate() {
        if let Some(range) = ranges.last_mut()
            && range.z == sprite.z
        {
            range.count += 1;
        } else {
            ranges.push(LevelRange {
                z: sprite.z,
                base: index as u32,
                count: 1,
            });
        }
    }

    ranges
}

fn visible_range(ranges: &[LevelRange], active_z: u32, underlay_depth: u32) -> VisibleRange {
    let minimum_z = active_z.saturating_sub(underlay_depth).max(1);
    let mut underlays = (0, 0);
    let mut active = (0, 0);

    for range in ranges {
        if (minimum_z..active_z).contains(&range.z) {
            if underlays.1 == 0 {
                underlays.0 = range.base;
            }
            underlays.1 += range.count;
        } else if range.z == active_z {
            active = (range.base, range.count);
        }
    }

    VisibleRange {
        base: if underlays.1 == 0 { active.0 } else { underlays.0 },
        count: underlays.1 + active.1,
        underlay_count: underlays.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        FrameUpdate, SpriteInstance,
        map::fixtures::{map_view, sprite},
    };

    #[test]
    fn update_ranges_must_fit_their_current_buffer() {
        assert!(valid_update_range(None, 2));
        assert!(valid_update_range(Some(UpdateRange { start: 1, end: 2 }), 2));
        assert!(valid_update_range(Some(UpdateRange { start: 2, end: 2 }), 2));
        assert!(!valid_update_range(Some(UpdateRange { start: 2, end: 1 }), 2));
        assert!(!valid_update_range(Some(UpdateRange { start: 0, end: 3 }), 2));
    }

    #[test]
    fn pending_updates_resume_from_the_uploaded_revision() {
        let chain = [(10, 'a'), (11, 'b'), (12, 'c')];
        let previous_revision = |update: &(u64, char)| update.0;

        assert_eq!(updates_since(&chain, 11, previous_revision), Some(&chain[1..]));
        assert_eq!(updates_since(&chain, 10, previous_revision), Some(&chain[..]));
        assert_eq!(
            updates_since(&chain, 9, previous_revision),
            None,
            "the chain no longer reaches back to what the renderer has"
        );
        assert_eq!(updates_since(&[], 10, previous_revision), None);
    }

    #[test]
    fn update_ranges_merge_where_they_overlap_or_touch() {
        let range = |start, end| UpdateRange { start, end };

        assert_eq!(
            merged_ranges(
                [
                    range(512, 768),
                    range(0, 256),
                    range(256, 512),
                    range(1024, 1280),
                    range(600, 700)
                ]
                .into_iter()
            ),
            [range(0, 768), range(1024, 1280)]
        );
        assert!(merged_ranges(std::iter::empty()).is_empty());
    }

    #[test]
    fn adjacent_instances_are_grouped_into_level_ranges() {
        let sprites = [sprite(1), sprite(1), sprite(2), sprite(4), sprite(4), sprite(4)];

        assert_eq!(
            level_ranges(&sprites),
            [
                LevelRange {
                    z: 1,
                    base: 0,
                    count: 2
                },
                LevelRange {
                    z: 2,
                    base: 2,
                    count: 1
                },
                LevelRange {
                    z: 4,
                    base: 3,
                    count: 3
                },
            ]
        );
    }

    #[test]
    fn visible_ranges_select_only_the_active_level_and_configured_underlays() {
        let ranges = [
            LevelRange {
                z: 1,
                base: 0,
                count: 2,
            },
            LevelRange {
                z: 2,
                base: 2,
                count: 3,
            },
            LevelRange {
                z: 3,
                base: 5,
                count: 4,
            },
            LevelRange {
                z: 4,
                base: 9,
                count: 5,
            },
        ];

        assert_eq!(
            visible_range(&ranges, 3, 2),
            VisibleRange {
                base: 0,
                count: 9,
                underlay_count: 5,
            }
        );
    }

    #[test]
    fn a_view_without_underlays_starts_at_the_active_level() {
        let ranges = [
            LevelRange {
                z: 1,
                base: 0,
                count: 2,
            },
            LevelRange {
                z: 2,
                base: 2,
                count: 3,
            },
        ];

        assert_eq!(
            visible_range(&ranges, 2, 0),
            VisibleRange {
                base: 2,
                count: 3,
                underlay_count: 0,
            }
        );
        assert_eq!(visible_range(&ranges, 9, 2), VisibleRange::default());
    }

    #[test]
    fn underlay_depth_clamps_at_the_bottom_and_can_be_disabled() {
        let ranges = [
            LevelRange {
                z: 1,
                base: 0,
                count: 2,
            },
            LevelRange {
                z: 2,
                base: 2,
                count: 3,
            },
        ];

        assert_eq!(
            visible_range(&ranges, 2, 9),
            VisibleRange {
                base: 0,
                count: 5,
                underlay_count: 2,
            }
        );
        assert_eq!(
            visible_range(&ranges, 2, 0),
            VisibleRange {
                base: 2,
                count: 3,
                underlay_count: 0,
            }
        );
    }

    fn update(previous_revision: u64, start: usize, end: usize) -> FrameUpdate {
        FrameUpdate {
            previous_revision,
            sprites: vec![UpdateRange { start, end }],
        }
    }

    fn no_ranges(previous_revision: u64) -> FrameUpdate {
        FrameUpdate {
            previous_revision,
            sprites: Vec::new(),
        }
    }

    fn uploaded_view(base: u32, count: usize, capacity: usize) -> View {
        View {
            revision: 5,
            base,
            count,
            capacity,
            ranges: Vec::new(),
            sheets: Vec::new(),
        }
    }

    fn changed_view<'a>(sprites: &'a [SpriteInstance], updates: &'a [FrameUpdate]) -> MapViewFrame<'a> {
        MapViewFrame {
            revision: 6,
            pending_updates: updates,
            ..map_view(sprites)
        }
    }

    #[test]
    fn noted_sheets_stay_sorted_and_unique() {
        let sprite = |index| {
            let mut sprite = sprite(1);
            sprite.texture.index = index;

            sprite
        };
        let mut sheets = sheet_indices(&[sprite(4), sprite(1), sprite(4)]);
        assert_eq!(sheets, [1, 4]);

        note_sheets(&mut sheets, &[sprite(9), sprite(1)]);
        assert_eq!(sheets, [1, 4, 9]);
    }

    #[test]
    fn view_regions_are_ascending_and_leave_slack() {
        let regions = view_regions([0, 10, 4000, 1024].into_iter()).unwrap();

        assert_eq!(regions, [(0, 1024), (1024, 1024), (2048, 5000), (7048, 1280)]);
        for (pair, count) in regions.windows(2).zip([0, 10, 4000]) {
            assert_eq!(pair[0].0 as usize + pair[0].1, pair[1].0 as usize);
            assert!(pair[0].1 >= count);
        }
    }

    #[test]
    fn view_regions_reject_u32_overflow() {
        assert!(view_regions([u32::MAX as usize].into_iter()).is_err());
    }

    #[test]
    fn a_later_view_updates_at_its_own_base() {
        let sprites = [sprite(1), sprite(1), sprite(1)];
        let updates = [update(5, 1, 3)];

        assert_eq!(
            plan_sprite_update(&uploaded_view(1024, 3, 1024), &changed_view(&sprites, &updates)),
            Some(vec![UpdateRange { start: 1025, end: 1027 }])
        );
    }

    #[test]
    fn growth_inside_the_region_is_accepted_and_past_it_is_not() {
        let sprites = vec![sprite(1); 5];
        let updates = [update(5, 3, 5)];

        assert!(plan_sprite_update(&uploaded_view(0, 3, 5), &changed_view(&sprites, &updates)).is_some());
        assert_eq!(
            plan_sprite_update(&uploaded_view(0, 3, 4), &changed_view(&sprites, &updates)),
            None
        );
    }

    #[test]
    fn sprite_updates_fall_back_when_they_cannot_be_applied() {
        let sprites = [sprite(1), sprite(1)];
        let uploaded = uploaded_view(0, 2, 1024);

        assert_eq!(
            plan_sprite_update(&uploaded, &changed_view(&sprites, &[update(4, 0, 1)])),
            None
        );
        assert_eq!(
            plan_sprite_update(&uploaded_view(0, 1, 1024), &changed_view(&sprites, &[no_ranges(5)])),
            None
        );
        assert_eq!(
            plan_sprite_update(&uploaded_view(0, 1, 1024), &changed_view(&sprites, &[])),
            None
        );
        assert_eq!(
            plan_sprite_update(&uploaded, &changed_view(&sprites, &[update(5, 1, 3)])),
            None
        );
    }
}
