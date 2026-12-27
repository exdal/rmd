use std::{collections::HashMap, ops::Range};

use gir::Access;

use super::{common::is_whole, scene::CameraPush};
use crate::sheets::SheetCache;

// every device lets a stage sample this many textures
pub(super) const TEXTURE_SLOTS: usize = 16;
pub(super) const TEXTURE_SET: u32 = 1;
// a visible index keeps the sprite's slot in the bits above its index
const VISIBLE_SLOT_SHIFT: u32 = 28;
pub(super) const MAX_SPRITES: u32 = 1 << VISIBLE_SLOT_SHIFT;

// a set of visible sprites whose sheets fit one descriptor set
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Batch {
    pub(super) offset: u32,
    pub(super) count: u32,
    sheets: [u32; TEXTURE_SLOTS],
    sheet_count: usize,
}

impl Batch {
    const EMPTY: Self = Self {
        offset: 0,
        count: 0,
        sheets: [0; TEXTURE_SLOTS],
        sheet_count: 0,
    };

    pub(super) fn sheets(&self) -> &[u32] {
        &self.sheets[..self.sheet_count]
    }

    fn add(&mut self, sheet: u32) -> u8 {
        let offset = self.sheet_count;
        self.sheets[offset] = sheet;
        self.sheet_count += 1;

        offset as u8
    }
}

// splits the view into bins, sprites that share none cannot overlap
#[derive(Debug, Clone, Copy)]
pub(super) struct OverlapBins {
    origin: [f32; 2],
    bins_per_pixel: f32,
    size: [u16; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BinSpan {
    min: [u16; 2],
    max: [u16; 2],
}

const MIN_BIN: f32 = 32.0;
const MAX_BINS: f32 = 512.0;

impl BinSpan {
    fn is_one(self) -> bool {
        self.min == self.max
    }
}

impl OverlapBins {
    pub(super) fn new(view_min: [f32; 2], view_max: [f32; 2]) -> Self {
        let extent = (view_max[0] - view_min[0]).max(view_max[1] - view_min[1]);
        let mut bin = MIN_BIN;
        while bin * MAX_BINS < extent {
            bin *= 2.0;
        }

        let origin = view_min.map(|min| (min / bin).floor() * bin);
        let size = [0, 1].map(|axis| ((view_max[axis] - origin[axis]) / bin).ceil().max(1.0) as u16);

        Self {
            origin,
            bins_per_pixel: bin.recip(),
            size,
        }
    }

    pub(super) fn span(&self, min: [f32; 2], max: [f32; 2]) -> BinSpan {
        let mut span = BinSpan {
            min: [0; 2],
            max: [0; 2],
        };

        for axis in 0..2 {
            let start = (min[axis] - self.origin[axis]) * self.bins_per_pixel;
            let end = (max[axis] - self.origin[axis]) * self.bins_per_pixel;
            let edge = i32::from(self.size[axis]) - 1;
            // below zero is the first bin anyway, so truncating does for floor
            let first = (start as i32).clamp(0, edge);
            let last = end as i32 - i32::from(is_whole(end));

            span.min[axis] = first as u16;
            span.max[axis] = last.clamp(first, edge) as u16;
        }

        span
    }

    fn len(&self) -> usize {
        usize::from(self.size[0]) * usize::from(self.size[1])
    }

    fn first(&self, span: BinSpan) -> usize {
        usize::from(span.min[1]) * usize::from(self.size[0]) + usize::from(span.min[0])
    }

    fn rows(&self, span: BinSpan) -> impl Iterator<Item = Range<usize>> + use<> {
        let width = usize::from(self.size[0]);

        (span.min[1]..=span.max[1]).map(move |row| {
            let row = usize::from(row) * width;

            row + usize::from(span.min[0])..row + usize::from(span.max[0]) + 1
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct BatchSprite {
    pub(super) index: u32,
    // none for one that samples nothing
    pub(super) sheet: Option<u32>,
    pub(super) span: BinSpan,
}

// as many as a mask has bits
const OPEN_BATCHES: usize = u64::BITS as usize;

// where the open batches have a sheet
#[derive(Debug, Clone, Copy)]
struct HeldSheet {
    batches: u64,
    // by batch, only meaningful for those
    slots: [u8; OPEN_BATCHES],
}

impl HeldSheet {
    const NOWHERE: Self = Self {
        batches: 0,
        slots: [0; OPEN_BATCHES],
    };
}

// draw order only matters between sprites that overlap, so one may join any batch from the last its bins were drawn in
#[derive(Debug, Default)]
pub(super) struct Batcher {
    // the last batch drawn in each bin
    last: Vec<u8>,
    held: Vec<HeldSheet>,
    // visible entries and their batch
    placed: Vec<(u32, u8)>,
}

impl Batcher {
    pub(super) fn push(
        &mut self, bins: &OverlapBins, sprites: &[BatchSprite], visible: &mut Vec<u32>, batches: &mut Vec<Batch>,
    ) {
        if sprites.is_empty() {
            return;
        }

        self.last.clear();
        self.last.resize(bins.len(), 0);
        let mut first = batches.len();
        let mut full = 0u64;

        for sprite in sprites {
            debug_assert!(sprite.index < MAX_SPRITES);

            let mut batch = self.earliest(bins, sprite, full);
            if batch == OPEN_BATCHES {
                self.close(&mut batches[first..], visible);
                self.last.fill(0);
                first = batches.len();
                full = 0;
                batch = 0;
            }

            if first + batch == batches.len() {
                batches.push(Batch::EMPTY);
            }

            let open = &mut batches[first + batch];
            let mut slot = 0;
            if let Some(sheet) = sprite.sheet {
                let sheet_index = sheet as usize;
                if sheet_index >= self.held.len() {
                    self.held.resize(sheet_index + 1, HeldSheet::NOWHERE);
                }

                let held = &mut self.held[sheet_index];
                if held.batches & (1 << batch) == 0 {
                    held.batches |= 1 << batch;
                    held.slots[batch] = open.add(sheet);
                    full |= u64::from(open.sheet_count == TEXTURE_SLOTS) << batch;
                }

                slot = u32::from(held.slots[batch]);
            }

            open.count += 1;
            self.placed
                .push((sprite.index | (slot << VISIBLE_SLOT_SHIFT), batch as u8));
            if sprite.span.is_one() {
                self.last[bins.first(sprite.span)] = batch as u8;
            } else {
                for row in bins.rows(sprite.span) {
                    self.last[row].fill(batch as u8);
                }
            }
        }

        self.close(&mut batches[first..], visible);
    }

    // one that has the sheet if it can, OPEN_BATCHES when none has room
    fn earliest(&self, bins: &OverlapBins, sprite: &BatchSprite, full: u64) -> usize {
        // most sprites are one tile
        let from = if sprite.span.is_one() {
            self.last[bins.first(sprite.span)]
        } else {
            bins.rows(sprite.span)
                .flat_map(|row| &self.last[row])
                .copied()
                .max()
                .unwrap_or(0)
        };
        let from = usize::from(from);
        let Some(sheet) = sprite.sheet else {
            return from;
        };

        let after = u64::MAX << from;
        let holding = self.held.get(sheet as usize).map_or(0, |held| held.batches) & after;
        let usable = if holding == 0 { !full & after } else { holding };

        usable.trailing_zeros() as usize
    }

    // lines the placed sprites up batch by batch, each in draw order
    fn close(&mut self, open: &mut [Batch], visible: &mut Vec<u32>) {
        let mut ends = [0; OPEN_BATCHES];
        let mut next = visible.len();
        for (batch, end) in open.iter_mut().zip(&mut ends) {
            batch.offset = next as u32;
            *end = next;
            next += batch.count as usize;

            for &sheet in batch.sheets() {
                self.held[sheet as usize].batches = 0;
            }
        }

        visible.resize(next, 0);
        for (entry, batch) in self.placed.drain(..) {
            let end = &mut ends[usize::from(batch)];
            visible[*end] = entry;
            *end += 1;
        }
    }
}

pub(super) struct SpriteDraws {
    draws: Vec<SpriteDraw>,
    // the fallback, then every other sheet the draws sample
    images: Vec<gir::ValueId>,
    sampler: gir::Sampler,
}

struct SpriteDraw {
    offset: u32,
    count: u32,
    // into the images, by slot
    images: [usize; TEXTURE_SLOTS],
}

impl SpriteDraws {
    pub(super) fn new<'b>(
        module: &mut gir::Module<'_>, sheets: &SheetCache, batches: impl IntoIterator<Item = &'b Batch>,
    ) -> Self {
        let mut images =
            vec![module.import_image(&sheets.fallback(), Access::FRAGMENT_SAMPLED | Access::COMPUTE_SAMPLED)];
        let mut by_sheet = HashMap::new();
        let draws = batches
            .into_iter()
            .map(|batch| {
                // a slot the batch leaves empty still has to hold an image
                let mut slots = [0; TEXTURE_SLOTS];
                for (slot, &sheet) in slots.iter_mut().zip(batch.sheets()) {
                    *slot = *by_sheet.entry(sheet).or_insert_with(|| {
                        let image = module.import_image(
                            &sheets.image_or_fallback(sheet),
                            Access::FRAGMENT_SAMPLED | Access::COMPUTE_SAMPLED,
                        );

                        // every sheet that failed to load is the fallback
                        if image == images[0] {
                            return 0;
                        }

                        images.push(image);

                        images.len() - 1
                    });
                }

                SpriteDraw {
                    offset: batch.offset,
                    count: batch.count,
                    images: slots,
                }
            })
            .collect();

        Self {
            draws,
            images,
            sampler: sheets.sampler().into(),
        }
    }

    // the pass has to list what its draws sample
    pub(super) fn attachments(&self) -> impl Iterator<Item = (gir::ValueId, Access)> + '_ {
        self.images.iter().map(|&image| (image, Access::FRAGMENT_SAMPLED))
    }

    pub(super) fn record(self, camera: CameraPush) -> impl FnMut(&mut gir::Recorder<'_>) + 'static {
        move |recorder| {
            let views = self
                .images
                .iter()
                .map(|&image| recorder.image(image).map(|(view, _)| view))
                .collect::<Option<Vec<_>>>();
            let Some(views) = views else {
                log::error!("a sprite pass lost one of its sheets");
                return;
            };

            for draw in &self.draws {
                for (slot, &image) in (0u32..).zip(&draw.images) {
                    recorder.bind_texture(TEXTURE_SET, slot, &views[image], self.sampler);
                }

                recorder
                    .push_constants(
                        0,
                        &CameraPush {
                            base: draw.offset,
                            ..camera
                        },
                    )
                    .draw(4, draw.count, 0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINS: OverlapBins = OverlapBins {
        origin: [0.0; 2],
        bins_per_pixel: 1.0 / 32.0,
        size: [8, 8],
    };

    fn sprite(index: u32, sheet: u32, x: f32, y: f32) -> BatchSprite {
        BatchSprite {
            index,
            sheet: Some(sheet),
            span: BINS.span([x, y], [x + 32.0, y + 32.0]),
        }
    }

    fn batch(sprites: &[BatchSprite]) -> (Vec<(u32, u32)>, Vec<Batch>) {
        let (mut visible, mut batches) = (Vec::new(), Vec::new());
        Batcher::default().push(&BINS, sprites, &mut visible, &mut batches);
        let visible = visible
            .into_iter()
            .map(|entry| (entry & (MAX_SPRITES - 1), entry >> VISIBLE_SLOT_SHIFT))
            .collect();

        (visible, batches)
    }

    fn ranges(batches: &[Batch]) -> Vec<(u32, u32)> {
        batches.iter().map(|batch| (batch.offset, batch.count)).collect()
    }

    #[test]
    fn sprites_keep_their_order_and_share_the_slot_of_their_sheet() {
        let last = MAX_SPRITES - 1;
        let sprites = [(4, 70), (9, 3), (2, 70), (last, 3)].map(|(index, sheet)| sprite(index, sheet, 0.0, 0.0));
        let (visible, batches) = batch(&sprites);

        assert_eq!(visible, [(4, 0), (9, 1), (2, 0), (last, 1)]);
        assert_eq!(ranges(&batches), [(0, 4)]);
        assert_eq!(batches[0].sheets(), [70, 3]);
    }

    #[test]
    fn a_sprite_over_a_later_batch_stays_after_it() {
        let slots = TEXTURE_SLOTS as u32;
        let mut sprites = (0..=slots)
            .map(|sheet| sprite(sheet, sheet, 0.0, 0.0))
            .collect::<Vec<_>>();
        sprites.push(sprite(100, 0, 0.0, 0.0));
        let (visible, batches) = batch(&sprites);

        assert_eq!(ranges(&batches), [(0, slots), (slots, 2)]);
        assert_eq!(visible[TEXTURE_SLOTS..], [(slots, 0), (100, 1)]);
        assert_eq!(batches[1].sheets(), [slots, 0]);
    }

    #[test]
    fn a_sprite_clear_of_a_later_batch_joins_the_one_with_its_sheet() {
        let slots = TEXTURE_SLOTS as u32;
        let mut sprites = (0..=slots)
            .map(|sheet| sprite(sheet, sheet, 0.0, 0.0))
            .collect::<Vec<_>>();
        sprites.push(sprite(100, 0, 32.0, 0.0));
        let (visible, batches) = batch(&sprites);

        assert_eq!(ranges(&batches), [(0, slots + 1), (slots + 1, 1)]);
        assert_eq!(visible[TEXTURE_SLOTS..], [(100, 0), (slots, 0)]);
    }

    #[test]
    fn sprites_that_sample_nothing_never_split_a_batch() {
        let sprites = (0..40)
            .map(|index| BatchSprite {
                sheet: None,
                ..sprite(index, 0, 0.0, 0.0)
            })
            .collect::<Vec<_>>();
        let (visible, batches) = batch(&sprites);

        assert!(visible.iter().all(|&(_, slot)| slot == 0));
        assert_eq!(ranges(&batches), [(0, 40)]);
        assert!(batches[0].sheets().is_empty());
    }

    #[test]
    fn nothing_visible_makes_no_batch() {
        assert_eq!(batch(&[]), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_second_list_starts_its_own_batch_after_the_first() {
        let mut batcher = Batcher::default();
        let (mut visible, mut batches) = (Vec::new(), Vec::new());
        batcher.push(&BINS, &[sprite(0, 5, 0.0, 0.0); 2], &mut visible, &mut batches);
        batcher.push(&BINS, &[sprite(2, 5, 0.0, 0.0)], &mut visible, &mut batches);

        assert_eq!(ranges(&batches), [(0, 2), (2, 1)]);
        assert_eq!(batches[1].sheets(), [5]);
    }

    #[test]
    fn a_span_reaches_past_a_shared_edge_only_when_the_sprite_does() {
        let span = |min, max| BINS.span(min, max);
        let one = BinSpan {
            min: [1; 2],
            max: [1; 2],
        };

        assert_eq!(span([32.0; 2], [64.0; 2]), one);
        assert_eq!(span([32.0; 2], [64.1; 2]).max, [2; 2]);
        assert_eq!(span([31.9; 2], [64.0; 2]).min, [0; 2]);
        // outside the view counts as the nearest bin
        assert_eq!(
            span([-90.0; 2], [-40.0; 2]),
            BinSpan {
                min: [0; 2],
                max: [0; 2]
            }
        );
        assert_eq!(
            span([900.0; 2], [990.0; 2]),
            BinSpan {
                min: [7; 2],
                max: [7; 2]
            }
        );
    }

    #[test]
    fn the_bins_cover_their_view_however_far_out() {
        for extent in [1.0, 1920.0, 16_384.0, 16_385.0, 1.0e9] {
            let bins = OverlapBins::new([-extent, 0.0], [extent, extent]);
            let end = bins.span([extent, extent], [extent, extent]).max;

            assert!(bins.len() <= 514 * 514, "{extent}");
            assert_eq!(end, bins.size.map(|size| size - 1), "{extent}");
        }
    }

    // enough sheets in one place to run out of open batches too
    #[test]
    fn overlapping_sprites_are_never_reordered() {
        let mut seed = 7u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

            (seed >> 8) % below
        };

        for (sheets, spread) in [(10, 224), (60, 224), (400, 224), (3000, 40)] {
            let boxes = (0..3000)
                .map(|_| {
                    let [x, y] = [random(spread) as f32, random(spread) as f32];
                    let [width, height] = [1 + random(64), 1 + random(64)].map(|size| size as f32);

                    ([x, y], [x + width, y + height], random(sheets))
                })
                .collect::<Vec<_>>();
            let sprites = (0u32..)
                .zip(&boxes)
                .map(|(index, &(min, max, sheet))| BatchSprite {
                    index,
                    sheet: Some(sheet),
                    span: BINS.span(min, max),
                })
                .collect::<Vec<_>>();
            let (visible, batches) = batch(&sprites);

            let mut drawn_at = vec![usize::MAX; boxes.len()];
            let mut next = 0;
            for batch in &batches {
                assert_eq!(batch.offset as usize, next);
                next += batch.count as usize;

                for (at, &(index, slot)) in (batch.offset as usize..next).zip(&visible[batch.offset as usize..next]) {
                    assert_eq!(batch.sheets()[slot as usize], boxes[index as usize].2);
                    assert_eq!(drawn_at[index as usize], usize::MAX);
                    drawn_at[index as usize] = at;
                }
            }

            assert_eq!(next, boxes.len());
            for (later, b) in boxes.iter().enumerate() {
                for (earlier, a) in boxes[..later].iter().enumerate() {
                    let is_overlapping = (0..2).all(|axis| a.0[axis] < b.1[axis] && b.0[axis] < a.1[axis]);
                    assert!(!is_overlapping || drawn_at[earlier] < drawn_at[later]);
                }
            }
        }
    }
}
