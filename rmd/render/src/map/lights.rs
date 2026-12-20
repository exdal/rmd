use ash::vk;

use super::{
    common::{GpuLightTile, gpu_light_offset, gpu_light_tile, payload_bytes},
    scene::CameraPush,
    sprites::{merged_ranges, updates_since, valid_update_range},
};
use crate::{Frame, GpuError, LightingFrame, MapViewFrame, UpdateRange, device::Device};

const MIN_CAPACITY: usize = 1024;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct LightingPush {
    center: [f32; 2],
    viewport: [f32; 2],
    zoom: f32,
    tile_size: f32,
    map_size: [u32; 2],
    level_count: u32,
    base: u32,
    minimum_brightness: f32,
}

impl LightingPush {
    pub(super) fn new(camera: &CameraPush, lighting: &LightingFrame<'_>, base: u32) -> Self {
        Self {
            center: camera.center,
            viewport: camera.viewport,
            zoom: camera.zoom,
            tile_size: lighting.tile_size.max(1) as f32,
            map_size: [lighting.size[0], lighting.size[1]],
            level_count: lighting.size[2],
            base,
            minimum_brightness: lighting.minimum_brightness.clamp(0.0, 1.0),
        }
    }
}

pub(super) struct LightStore {
    buffer: gir::Buffer,
    capacity: usize,
    views: Vec<View>,
}

#[derive(Default)]
struct View {
    revision: Option<u64>,
    base: u32,
    count: usize,
    size: [u32; 3],
}

// a view is lit only when it has tiles
pub(super) fn lit<'a>(view: &MapViewFrame<'a>) -> Option<LightingFrame<'a>> {
    view.lighting.filter(|lighting| !lighting.tiles.is_empty())
}

impl LightStore {
    pub(super) fn new(device: &Device) -> Result<Self, GpuError> {
        Ok(Self {
            buffer: allocate(device, MIN_CAPACITY)?,
            capacity: MIN_CAPACITY,
            views: Vec::new(),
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
                .all(|(uploaded, view)| uploaded.revision == lit(view).map(|lighting| lighting.revision))
        {
            return Ok(());
        }

        if is_aligned && self.update(device, frame)? {
            return Ok(());
        }

        let total = frame
            .map_views
            .iter()
            .filter_map(lit)
            .try_fold(0usize, |total, lighting| total.checked_add(lighting.tiles.len()))
            .ok_or(GpuError::SpriteUploadTooLarge)?;
        u32::try_from(total).map_err(|_| GpuError::SpriteUploadTooLarge)?;

        let mut payload = Vec::with_capacity(total);
        let mut views = Vec::with_capacity(frame.map_views.len());
        for view in frame.map_views {
            let base = u32::try_from(payload.len()).map_err(|_| GpuError::SpriteUploadTooLarge)?;
            let Some(lighting) = lit(view) else {
                views.push(View {
                    base,
                    ..Default::default()
                });

                continue;
            };

            let expected = lighting
                .size
                .into_iter()
                .try_fold(1usize, |length, value| length.checked_mul(value as usize));
            if expected != Some(lighting.tiles.len()) {
                return Err(vk::Result::ERROR_INITIALIZATION_FAILED.into());
            }

            for (index, tile) in lighting.tiles.iter().enumerate() {
                payload.push(gpu_light_tile(index, tile)?);
            }

            views.push(View {
                revision: Some(lighting.revision),
                base,
                count: lighting.tiles.len(),
                size: lighting.size,
            });
        }

        device.wait_idle()?;
        self.views.clear();

        if self.capacity < total {
            let capacity = total
                .max(MIN_CAPACITY)
                .checked_next_power_of_two()
                .ok_or(GpuError::SpriteUploadTooLarge)?;
            let buffer = allocate(device, capacity)?;
            device
                .upload_buffer(buffer, &[(0, payload_bytes(&payload))])
                .inspect_err(|_| device.destroy_buffer(buffer))?;

            device.destroy_buffer(self.buffer);
            self.buffer = buffer;
            self.capacity = capacity;
        } else {
            device.upload_buffer(self.buffer, &[(0, payload_bytes(&payload))])?;
        }

        self.views = views;

        Ok(())
    }

    // where the lit view's tiles start in the buffer
    pub(super) fn base(&self, view: usize) -> Option<u32> {
        let view = self.views.get(view)?;

        view.revision.map(|_| view.base)
    }

    pub(super) fn is_uploaded(&self, view: usize, lighting: &LightingFrame<'_>) -> bool {
        self.views
            .get(view)
            .is_some_and(|view| view.revision == Some(lighting.revision) && view.size == lighting.size)
    }

    fn update(&mut self, device: &mut Device, frame: &Frame<'_>) -> Result<bool, GpuError> {
        let mut plans = Vec::new();
        for (index, (uploaded, view)) in self.views.iter().zip(frame.map_views).enumerate() {
            if uploaded.revision == lit(view).map(|lighting| lighting.revision) {
                continue;
            }

            let Some(ranges) = plan_lighting_update(uploaded, view) else {
                return Ok(false);
            };
            if uploaded.base as usize + uploaded.count > self.capacity {
                return Ok(false);
            }

            plans.push((index, ranges));
        }

        let mut payloads = Vec::new();
        for (index, ranges) in &plans {
            let Some(lighting) = lit(&frame.map_views[*index]) else {
                return Ok(false);
            };
            let base = self.views[*index].base as usize;

            for range in ranges {
                let payload = (range.start - base..range.end - base)
                    .map(|local| gpu_light_tile(local, &lighting.tiles[local]))
                    .collect::<Result<Vec<_>, _>>()?;
                payloads.push((*range, payload));
            }
        }

        let writes = payloads
            .iter()
            .map(|(range, payload)| Ok((gpu_light_offset(range.start)?, payload_bytes(payload))))
            .collect::<Result<Vec<_>, GpuError>>()?;

        if payloads.iter().any(|(_, payload)| !payload.is_empty()) {
            device.wait_submitted()?;
        }

        device.upload_buffer(self.buffer, &writes)?;

        for (index, _) in &plans {
            self.views[*index].revision = lit(&frame.map_views[*index]).map(|lighting| lighting.revision);
        }

        Ok(true)
    }
}

fn allocate(device: &Device, capacity: usize) -> Result<gir::Buffer, GpuError> {
    let size = capacity
        .checked_mul(size_of::<GpuLightTile>())
        .and_then(|size| u64::try_from(size).ok())
        .ok_or(GpuError::SpriteUploadTooLarge)?;

    device.create_buffer(
        size,
        gir::BufferUsage::STORAGE | gir::BufferUsage::TRANSFER_DST,
        gir::MemoryLocation::GPU_ONLY,
        "static light tiles",
    )
}

fn plan_lighting_update(uploaded: &View, view: &MapViewFrame<'_>) -> Option<Vec<UpdateRange>> {
    let lighting = lit(view)?;
    let updates = updates_since(lighting.pending_updates, uploaded.revision?, |update| {
        update.previous_revision
    })?;
    let ranges = merged_ranges(updates.iter().map(|update| update.tiles));
    let is_valid = uploaded.size == lighting.size
        && uploaded.count == lighting.tiles.len()
        && ranges
            .iter()
            .all(|range| valid_update_range(Some(*range), lighting.tiles.len()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LightTile, LightingUpdate, map::fixtures::map_view, shaders::LIGHTING_FRAG};

    const TILES: [LightTile; 4] = [LightTile { corners: [[0.0; 3]; 4] }; 4];

    fn lit_view(revision: u64, size: [u32; 3], updates: &'static [LightingUpdate]) -> MapViewFrame<'static> {
        MapViewFrame {
            lighting: Some(LightingFrame {
                size,
                tiles: &TILES,
                tile_size: 32,
                minimum_brightness: 0.0,
                revision,
                pending_updates: updates,
            }),
            ..map_view(&[])
        }
    }

    fn uploaded(base: u32, revision: Option<u64>, size: [u32; 3]) -> View {
        View {
            revision,
            base,
            count: 4,
            size,
        }
    }

    static UPDATES: [LightingUpdate; 1] = [LightingUpdate {
        previous_revision: 5,
        tiles: UpdateRange { start: 1, end: 3 },
    }];

    #[test]
    fn the_lighting_push_fills_the_fragment_push_constant_block() {
        assert_eq!(LIGHTING_FRAG.reflection.push_constant_offset, 0);
        assert_eq!(
            LIGHTING_FRAG.reflection.push_constant_size as usize,
            size_of::<LightingPush>()
        );
    }

    #[test]
    fn a_view_without_tiles_is_not_lit() {
        let mut view = map_view(&[]);
        assert!(lit(&view).is_none());

        view.lighting = Some(LightingFrame {
            size: [0; 3],
            tiles: &[],
            tile_size: 32,
            minimum_brightness: 0.0,
            revision: 1,
            pending_updates: &[],
        });
        assert!(lit(&view).is_none());
        assert!(lit(&lit_view(1, [2, 2, 1], &[])).is_some());
    }

    #[test]
    fn a_later_view_updates_at_its_own_base() {
        let view = lit_view(6, [2, 2, 1], &UPDATES);

        assert_eq!(
            plan_lighting_update(&uploaded(100, Some(5), [2, 2, 1]), &view),
            Some(vec![UpdateRange { start: 101, end: 103 }])
        );
    }

    #[test]
    fn lighting_updates_fall_back_when_the_layout_changes() {
        let view = lit_view(6, [2, 2, 1], &UPDATES);

        assert_eq!(plan_lighting_update(&uploaded(0, Some(5), [4, 1, 1]), &view), None);
        assert_eq!(plan_lighting_update(&uploaded(0, Some(4), [2, 2, 1]), &view), None);
        assert_eq!(plan_lighting_update(&uploaded(0, None, [2, 2, 1]), &view), None);
        assert_eq!(
            plan_lighting_update(&uploaded(0, Some(5), [2, 2, 1]), &map_view(&[])),
            None
        );
    }
}
