use std::ops::Range;

use super::{
    batch::{Batch, BatchSprite, Batcher, OverlapBins},
    common::{
        SPRITE_LIST_AREA_OUTLINE, SPRITE_LIST_OVERLAY_LIGHT, SPRITE_LIST_SCENE, SPRITE_LISTS, is_whole, owner_words,
    },
    scene::CameraPush,
    sprites::VisibleRange,
};
use crate::{AREA_EDGES_ALL, Frame, IDENTITY_TRANSFORM, MapViewFrame, SpriteInstance, SpriteLighting};

const LISTS: usize = SPRITE_LISTS as usize;
// size and transform reach the gpu as halves, within 2^-11 of these, so the bounds grow to cover that
// whole numbers up to this one are exact
const HALF_EXACT: f32 = 2048.0;
const HALF_SLACK: f32 = 1.0 / 256.0;
const SLACK_PIXELS: f32 = 1.0 / 16.0;

#[derive(Debug, Clone, Copy)]
pub(super) struct CullView {
    pub(super) center: [f32; 2],
    pub(super) viewport: [f32; 2],
    pub(super) zoom: f32,
    pub(super) focused_area_owner: [u32; 2],
    pub(super) show_areas: bool,
    pub(super) show_area_outlines: bool,
}

impl CullView {
    pub(super) fn new(view: &MapViewFrame<'_>, frame: &Frame<'_>) -> Self {
        Self::from_camera(&CameraPush::new(view), frame)
    }

    pub(super) fn from_camera(camera: &CameraPush, frame: &Frame<'_>) -> Self {
        Self {
            center: camera.center,
            viewport: camera.viewport,
            zoom: camera.zoom,
            focused_area_owner: camera.focused_area_owner,
            show_areas: frame.show_areas,
            show_area_outlines: frame.show_area_outlines,
        }
    }

    fn bounds(&self) -> ([f32; 2], [f32; 2]) {
        let scale = 0.5 / self.zoom.abs().max(0.000_001);
        let half = [self.viewport[0] * scale, self.viewport[1] * scale];

        (
            [self.center[0] - half[0], self.center[1] - half[1]],
            [self.center[0] + half[0], self.center[1] + half[1]],
        )
    }

    // the vertex shader hides these too, so culling them only skips their draws
    fn hides(&self, sprite: &SpriteInstance) -> bool {
        if is_area_outline(sprite) {
            if self.focused_area_owner != [0; 2] {
                return sprite.area_owner.map(owner_words).unwrap_or([0; 2]) != self.focused_area_owner;
            }

            return !self.show_area_outlines;
        }

        sprite.is_area && !self.show_areas
    }
}

pub(super) fn is_area_outline(sprite: &SpriteInstance) -> bool {
    sprite.is_area && sprite.area_edges & AREA_EDGES_ALL != 0
}

fn sprite_list(sprite: &SpriteInstance) -> u32 {
    if is_area_outline(sprite) {
        return SPRITE_LIST_AREA_OUTLINE;
    }

    match sprite.lighting {
        SpriteLighting::OverlayLight | SpriteLighting::OverlayLightSubtract => SPRITE_LIST_OVERLAY_LIGHT,
        _ => SPRITE_LIST_SCENE,
    }
}

// without the slack when the gpu places the sprite exactly, so neighbours on the tile grid stay apart
fn tight_bounds(sprite: &SpriteInstance) -> ([f32; 2], [f32; 2]) {
    let is_size = |value: f32| is_whole(value) && (0.0..=HALF_EXACT).contains(&value);
    let is_exact = sprite.transform == IDENTITY_TRANSFORM
        && is_whole(sprite.x)
        && is_whole(sprite.y)
        && is_size(sprite.width)
        && is_size(sprite.height);
    if is_exact {
        return (
            [sprite.x, sprite.y],
            [sprite.x + sprite.width, sprite.y + sprite.height],
        );
    }

    bounds(sprite)
}

fn bounds(sprite: &SpriteInstance) -> ([f32; 2], [f32; 2]) {
    let half = [sprite.width * 0.5, sprite.height * 0.5];
    let centre = [sprite.x + half[0], sprite.y + half[1]];
    let [a, b, d, e] = sprite.transform.map(f32::abs);
    let extent = [
        (a * half[0] + b * half[1]) * (1.0 + HALF_SLACK) + SLACK_PIXELS,
        (d * half[0] + e * half[1]) * (1.0 + HALF_SLACK) + SLACK_PIXELS,
    ];

    (
        [centre[0] - extent[0], centre[1] - extent[1]],
        [centre[0] + extent[0], centre[1] + extent[1]],
    )
}

// batches go list by list, underlays before the active level
#[derive(Debug, Default)]
pub(super) struct CulledSprites {
    // a sprite's index and its slot in the batch
    pub(super) visible: Vec<u32>,
    batches: Vec<Batch>,
    segments: [[Range<usize>; 2]; LISTS],
    // the sprites of each list, underlays then active, kept so a frame allocates nothing
    buckets: [Vec<BatchSprite>; 2 * LISTS],
    batcher: Batcher,
}

impl CulledSprites {
    pub(super) fn cull(
        &mut self, sprites: &[SpriteInstance], sprite_base: u32, visible: VisibleRange, view: &CullView,
    ) {
        self.buckets.iter_mut().for_each(Vec::clear);
        let (view_min, view_max) = view.bounds();
        let bins = OverlapBins::new(view_min, view_max);
        let start = (visible.base as usize).min(sprites.len());
        let end = start.saturating_add(visible.count as usize).min(sprites.len());
        let first = sprite_base.saturating_add(visible.base);

        for (relative, sprite) in (0u32..).zip(&sprites[start..end]) {
            if sprite.hidden || view.hides(sprite) {
                continue;
            }

            let (min, max) = bounds(sprite);
            if (0..2).any(|axis| max[axis] < view_min[axis] || min[axis] > view_max[axis]) {
                continue;
            }

            let (min, max) = tight_bounds(sprite);
            let is_active = relative >= visible.underlay_count;
            let list = sprite_list(sprite);
            // an outline is one flat color
            let sheet = (list != SPRITE_LIST_AREA_OUTLINE).then_some(sprite.texture.index);
            self.buckets[list as usize * 2 + usize::from(is_active)].push(BatchSprite {
                index: first + relative,
                sheet,
                span: bins.span(min, max),
            });
        }

        self.visible.clear();
        self.batches.clear();
        for (list, segments) in self.segments.iter_mut().enumerate() {
            for (is_active, segment) in segments.iter_mut().enumerate() {
                let bucket = &self.buckets[list * 2 + is_active];
                let start = self.batches.len();
                self.batcher.push(&bins, bucket, &mut self.visible, &mut self.batches);
                *segment = start..self.batches.len();
            }
        }
    }

    pub(super) fn batches(&self, list: u32, is_active: bool) -> &[Batch] {
        &self.batches[self.segments[list as usize][usize::from(is_active)].clone()]
    }
}

#[cfg(test)]
mod tests {
    use prefab::PrefabInstanceId;

    use super::*;
    use crate::{AREA_EDGE_NORTH, SpriteTexture, map::fixtures::sprite};

    const VIEW: CullView = CullView {
        center: [0.0, 0.0],
        viewport: [200.0, 100.0],
        zoom: 1.0,
        focused_area_owner: [0; 2],
        show_areas: true,
        show_area_outlines: true,
    };

    fn tile(x: f32, y: f32) -> SpriteInstance {
        SpriteInstance {
            x,
            y,
            width: 32.0,
            height: 32.0,
            ..sprite(1)
        }
    }

    fn everything(count: usize) -> VisibleRange {
        VisibleRange {
            base: 0,
            count: count as u32,
            underlay_count: 0,
        }
    }

    fn cull(sprites: &[SpriteInstance], visible: VisibleRange, view: &CullView) -> CulledSprites {
        let mut culled = CulledSprites::default();
        culled.cull(sprites, 0, visible, view);

        culled
    }

    // these sprites share one sheet, so each segment is one batch and its slots are zero
    fn segment(culled: &CulledSprites, list: u32, is_active: bool) -> (u32, u32) {
        match culled.batches(list, is_active) {
            [] => (0, 0),
            [batch] => (batch.offset, batch.count),
            batches => panic!("{} batches", batches.len()),
        }
    }

    fn active(culled: &CulledSprites, list: u32) -> &[u32] {
        let (offset, count) = segment(culled, list, true);

        &culled.visible[offset as usize..][..count as usize]
    }

    fn scene(culled: &CulledSprites) -> &[u32] {
        active(culled, SPRITE_LIST_SCENE)
    }

    #[test]
    fn sprites_off_screen_are_culled_and_partly_visible_ones_kept() {
        // the view spans -100..100 by -50..50
        let sprites = [
            tile(-10.0, -10.0),
            tile(90.0, 0.0),
            tile(-140.0, 0.0),
            tile(101.0, 0.0),
            tile(0.0, 49.0),
            tile(0.0, -83.0),
            tile(0.0, 51.0),
        ];

        assert_eq!(scene(&cull(&sprites, everything(sprites.len()), &VIEW)), [0, 1, 4]);
    }

    #[test]
    fn zoom_shrinks_the_view_around_its_center() {
        let sprites = [tile(-90.0, 0.0), tile(-20.0, 0.0), tile(60.0, 0.0)];
        let zoomed = CullView { zoom: 2.0, ..VIEW };

        assert_eq!(scene(&cull(&sprites, everything(3), &zoomed)), [1]);

        let panned = CullView {
            center: [80.0, 0.0],
            ..zoomed
        };
        assert_eq!(scene(&cull(&sprites, everything(3), &panned)), [2]);
    }

    #[test]
    fn a_transformed_sprite_is_tested_by_the_bounds_of_its_transform() {
        // 30 units past the right edge, until scaled about its center or turned a quarter
        let base = tile(130.0, 0.0);
        let scaled = SpriteInstance {
            transform: [3.0, 0.0, 0.0, 1.0],
            ..base
        };
        let turned = SpriteInstance {
            width: 4.0,
            height: 80.0,
            x: 128.0,
            transform: [0.0, -1.0, 1.0, 0.0],
            ..base
        };
        let flipped = SpriteInstance {
            transform: [-3.0, 0.0, 0.0, -1.0],
            ..base
        };
        let squashed = SpriteInstance {
            transform: [0.5, 0.0, 0.0, 1.0],
            ..base
        };

        assert_eq!(
            scene(&cull(&[base, scaled, turned, flipped, squashed], everything(5), &VIEW)),
            [1, 2, 3]
        );
    }

    #[test]
    fn half_rounding_at_the_edge_never_culls_a_visible_sprite() {
        // the gpu rounds the width up to 2048, which reaches 0.2 past the left edge
        let sprite = SpriteInstance {
            width: 2047.6,
            x: -2147.8,
            ..tile(0.0, 0.0)
        };

        assert_eq!(scene(&cull(&[sprite], everything(1), &VIEW)), [0]);
    }

    #[test]
    fn hidden_sprites_are_culled() {
        let sprites = [
            SpriteInstance {
                hidden: true,
                ..tile(0.0, 0.0)
            },
            tile(0.0, 0.0),
        ];

        assert_eq!(scene(&cull(&sprites, everything(2), &VIEW)), [1]);
    }

    fn area(area_owner: u64, edges: u32) -> SpriteInstance {
        SpriteInstance {
            is_area: true,
            area_edges: edges,
            area_owner: PrefabInstanceId::from_raw(area_owner),
            ..tile(0.0, 0.0)
        }
    }

    fn outlines(culled: &CulledSprites) -> &[u32] {
        active(culled, SPRITE_LIST_AREA_OUTLINE)
    }

    #[test]
    fn areas_and_outlines_follow_the_spec_values() {
        let sprites = [area(7, 0), area(7, AREA_EDGE_NORTH), tile(0.0, 0.0)];
        let shown = cull(&sprites, everything(3), &VIEW);
        assert_eq!(scene(&shown), [0, 2]);
        assert_eq!(outlines(&shown), [1]);

        let hidden = cull(
            &sprites,
            everything(3),
            &CullView {
                show_areas: false,
                show_area_outlines: false,
                ..VIEW
            },
        );
        assert_eq!(scene(&hidden), [2]);
        assert!(outlines(&hidden).is_empty());
    }

    #[test]
    fn a_focused_area_shows_only_its_own_outlines_whatever_the_spec_says() {
        let sprites = [
            area(7, AREA_EDGE_NORTH),
            area(8, AREA_EDGE_NORTH),
            SpriteInstance {
                area_owner: None,
                ..area(9, AREA_EDGE_NORTH)
            },
            area(7, 0),
        ];
        let focused = CullView {
            focused_area_owner: [8, 0],
            show_area_outlines: false,
            ..VIEW
        };
        let culled = cull(&sprites, everything(4), &focused);

        assert_eq!(outlines(&culled), [1]);
        assert_eq!(scene(&culled), [3], "focus leaves area fills alone");
    }

    #[test]
    fn sprites_split_into_the_list_that_shades_them() {
        let light = |lighting| SpriteInstance {
            lighting,
            ..tile(0.0, 0.0)
        };
        let sprites = [
            light(SpriteLighting::OverlayLight),
            tile(0.0, 0.0),
            area(7, AREA_EDGE_NORTH),
            light(SpriteLighting::Emissive),
            light(SpriteLighting::OverlayLightSubtract),
            light(SpriteLighting::Blocker),
            // edges make an outline whatever its lighting
            SpriteInstance {
                lighting: SpriteLighting::OverlayLight,
                ..area(7, AREA_EDGE_NORTH)
            },
        ];
        let culled = cull(&sprites, everything(sprites.len()), &VIEW);

        assert_eq!(scene(&culled), [1, 3, 5]);
        assert_eq!(active(&culled, SPRITE_LIST_OVERLAY_LIGHT), [0, 4]);
        assert_eq!(outlines(&culled), [2, 6]);
    }

    #[test]
    fn segments_go_list_by_list_with_underlays_first_and_keep_their_order() {
        let light = SpriteInstance {
            lighting: SpriteLighting::OverlayLight,
            ..tile(0.0, 0.0)
        };
        let sprites = [
            tile(0.0, 0.0),
            light,
            tile(500.0, 0.0),
            tile(0.0, 0.0),
            // the active level starts here
            light,
            tile(0.0, 0.0),
            tile(0.0, 0.0),
            light,
        ];
        let mut culled = CulledSprites::default();
        culled.cull(
            &sprites,
            1000,
            VisibleRange {
                base: 0,
                count: 8,
                underlay_count: 4,
            },
            &VIEW,
        );

        assert_eq!(culled.visible, [1000, 1003, 1005, 1006, 1001, 1004, 1007]);
        assert_eq!(segment(&culled, SPRITE_LIST_SCENE, false), (0, 2));
        assert_eq!(segment(&culled, SPRITE_LIST_SCENE, true), (2, 2));
        assert_eq!(segment(&culled, SPRITE_LIST_OVERLAY_LIGHT, false), (4, 1));
        assert_eq!(segment(&culled, SPRITE_LIST_OVERLAY_LIGHT, true), (5, 2));
        assert!(culled.batches(SPRITE_LIST_AREA_OUTLINE, false).is_empty());
        assert!(culled.batches(SPRITE_LIST_AREA_OUTLINE, true).is_empty());
    }

    #[test]
    fn only_the_visible_range_is_culled_and_indices_are_absolute() {
        let sprites = [tile(0.0, 0.0); 6];
        let mut culled = CulledSprites::default();
        culled.cull(
            &sprites,
            64,
            VisibleRange {
                base: 2,
                count: 3,
                underlay_count: 1,
            },
            &VIEW,
        );

        assert_eq!(culled.visible, [66, 67, 68]);
        assert_eq!(segment(&culled, SPRITE_LIST_SCENE, false), (0, 1));
        assert_eq!(segment(&culled, SPRITE_LIST_SCENE, true), (1, 2));

        // a range past the end of the list, as from stale level ranges, stops at the end
        culled.cull(
            &sprites,
            64,
            VisibleRange {
                base: 4,
                count: 9,
                underlay_count: 0,
            },
            &VIEW,
        );
        assert_eq!(culled.visible, [68, 69]);
    }

    #[test]
    fn outlines_sample_nothing_so_their_sheets_never_split_them() {
        let textured = |index: u32, sprite: SpriteInstance| SpriteInstance {
            texture: SpriteTexture {
                index,
                ..sprite.texture
            },
            ..sprite
        };
        let sprites = (0..20)
            .flat_map(|index| {
                [
                    textured(index, area(7, AREA_EDGE_NORTH)),
                    textured(index, tile(0.0, 0.0)),
                ]
            })
            .collect::<Vec<_>>();
        let culled = cull(&sprites, everything(sprites.len()), &VIEW);

        assert_eq!(culled.batches(SPRITE_LIST_SCENE, true).len(), 2);
        assert_eq!(outlines(&culled).len(), 20);
    }

    #[test]
    fn no_sprites_leave_every_segment_empty() {
        let mut culled = cull(&[tile(0.0, 0.0)], everything(1), &VIEW);
        culled.cull(&[], 0, VisibleRange::default(), &VIEW);

        assert!(culled.visible.is_empty());
        for list in [SPRITE_LIST_SCENE, SPRITE_LIST_OVERLAY_LIGHT, SPRITE_LIST_AREA_OUTLINE] {
            for is_active in [false, true] {
                assert!(culled.batches(list, is_active).is_empty());
            }
        }
    }
}
