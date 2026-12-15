use defines::{COLORSPACE_HCY, COLORSPACE_HSL, COLORSPACE_HSV};
use rustc_hash::FxHashMap;
use std::ops::Range;

use crate::world::Position;

const CORNER_SW: usize = 0;
const CORNER_SE: usize = 1;
const CORNER_NW: usize = 2;
const CORNER_NE: usize = 3;
const EPSILON: f32 = 1.0e-6;
const BUCKET: usize = 16;
const MAX_REGIONS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightTile {
    pub corners: [[f32; 3]; 4],
}

impl Default for LightTile {
    fn default() -> Self {
        Self { corners: [[0.0; 3]; 4] }
    }
}

/// An edit re-solves only the corners its atoms can reach. Sources are summed in id order, which
/// keeps that bit for bit equal to solving the whole level again.
#[derive(Debug, Clone)]
pub struct LightingMap {
    pub size: [u32; 3],
    pub tiles: Vec<LightTile>,
    atoms: FxHashMap<u64, LightingAtom>,
    cells: Vec<Cell>,
    points: Vec<[f32; 3]>,
    buckets: Vec<Vec<u64>>,
    transparent: Vec<u32>,
    reach: Vec<i32>,
    ambient: FxHashMap<usize, Vec<u64>>,
    dirty: Vec<Vec<Rect>>,
    corner_step: f32,
}

impl PartialEq for LightingMap {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && self.tiles == other.tiles
    }
}

impl LightingMap {
    fn new(size: [i32; 3], corner_step: f32) -> Self {
        let size = size.map(|value| u32::try_from(value.max(0)).unwrap_or(0));
        let [width, height, levels] = size.map(|value| value as usize);
        let lengths = width.checked_mul(height).and_then(|plane| {
            let corners = width.checked_add(1)?.checked_mul(height.checked_add(1)?)?;

            Some((plane.checked_mul(levels)?, corners.checked_mul(levels)?))
        });
        let Some((tiles, points)) = lengths else {
            return Self::new([0; 3], corner_step);
        };
        let buckets = width
            .div_ceil(BUCKET)
            .saturating_mul(height.div_ceil(BUCKET))
            .saturating_mul(levels);

        Self {
            size,
            tiles: vec![LightTile::default(); tiles],
            atoms: FxHashMap::default(),
            cells: vec![Cell::default(); tiles],
            points: vec![[0.0; 3]; points],
            buckets: vec![Vec::new(); buckets],
            transparent: vec![0; buckets],
            reach: vec![0; levels],
            ambient: FxHashMap::default(),
            dirty: vec![Vec::new(); levels],
            corner_step,
        }
    }

    pub(crate) fn build(
        size: [i32; 3], corner_step: f32, atoms: impl IntoIterator<Item = (u64, LightingAtom)>,
    ) -> Self {
        let mut map = Self::new(size, corner_step);
        for (id, atom) in atoms {
            map.replace(id, Some(atom), false);
        }

        for level in 0..map.reach.len() {
            map.solve(level, map.corner_bounds());
        }

        map
    }

    pub(crate) fn append_level(&mut self) {
        let plane = self.plane();
        let corners = (self.width() + 1) * (self.height() + 1);
        let buckets = self.width().div_ceil(BUCKET) * self.height().div_ceil(BUCKET);

        self.size[2] += 1;
        self.tiles.resize(self.tiles.len() + plane, LightTile::default());
        self.cells.resize(self.cells.len() + plane, Cell::default());
        self.points.resize(self.points.len() + corners, [0.0; 3]);
        self.buckets.resize(self.buckets.len() + buckets, Vec::new());
        self.transparent.resize(self.transparent.len() + buckets, 0);
        self.reach.push(0);
        self.dirty.push(Vec::new());
    }

    pub fn level_range(&self, z: u32) -> Option<Range<usize>> {
        if z == 0 || z > self.size[2] {
            return None;
        }

        let start = usize::try_from(z - 1).ok()?.checked_mul(self.plane())?;

        Some(start..start.checked_add(self.plane())?)
    }

    pub fn tile(&self, position: Position) -> Option<&LightTile> {
        tile_index(self.size, position).and_then(|index| self.tiles.get(index))
    }

    pub(crate) fn set(&mut self, id: u64, atom: Option<LightingAtom>) {
        self.replace(id, atom, true);
    }

    pub(crate) fn solve_dirty(&mut self) -> Option<Range<usize>> {
        let mut changed: Option<Range<usize>> = None;
        for level in 0..self.dirty.len() {
            let Some(regions) = self.dirty.get_mut(level).map(std::mem::take) else {
                continue;
            };

            for region in merge_regions(regions) {
                if let Some(range) = self.solve(level, region) {
                    changed = Some(match changed {
                        Some(current) => current.start.min(range.start)..current.end.max(range.end),
                        None => range,
                    });
                }
            }
        }

        changed
    }

    fn width(&self) -> usize {
        self.size[0] as usize
    }

    fn levels(&self) -> usize {
        self.reach.len()
    }

    fn height(&self) -> usize {
        self.size[1] as usize
    }

    fn plane(&self) -> usize {
        self.width() * self.height()
    }

    fn corner_bounds(&self) -> Rect {
        Rect {
            x0: 0,
            y0: 0,
            x1: i32::try_from(self.size[0]).unwrap_or(i32::MAX),
            y1: i32::try_from(self.size[1]).unwrap_or(i32::MAX),
        }
    }

    fn cell_bounds(&self) -> Rect {
        Rect {
            x0: 1,
            y0: 1,
            ..self.corner_bounds()
        }
    }

    fn cell_index(&self, level: usize, x: i32, y: i32) -> Option<usize> {
        let x = usize::try_from(x.checked_sub(1)?).ok()?;
        let y = usize::try_from(y.checked_sub(1)?).ok()?;

        (x < self.width() && y < self.height() && level < self.reach.len())
            .then(|| level * self.plane() + y * self.width() + x)
    }

    fn cell(&self, level: usize, x: i32, y: i32) -> Option<&Cell> {
        self.cells.get(self.cell_index(level, x, y)?)
    }

    fn point(&self, level: usize, x: i32, y: i32) -> Option<[f32; 3]> {
        let x = usize::try_from(x).ok()?;
        let y = usize::try_from(y).ok()?;
        let row = self.width() + 1;
        if x >= row || y > self.height() {
            return None;
        }

        let index = level.checked_mul(row * (self.height() + 1))?.checked_add(y * row + x)?;

        self.points.get(index).copied()
    }

    /// Origins pushed off the map by pixel offsets clamp into the nearest edge bucket.
    fn bucket(&self, level: usize, x: i32, y: i32) -> Option<usize> {
        let columns = self.width().div_ceil(BUCKET);
        let rows = self.height().div_ceil(BUCKET);

        (columns > 0 && rows > 0 && level < self.reach.len())
            .then(|| level * columns * rows + bucket_of(y).min(rows - 1) * columns + bucket_of(x).min(columns - 1))
    }

    /// Ascending, which is the order a full solve sums them in.
    fn sources_near(&self, level: usize, cells: Rect) -> Vec<u64> {
        let reach = self.reach.get(level).copied().unwrap_or(0);
        let (Some(area), Some(first)) = (
            cells.expand(reach).intersect(self.cell_bounds()),
            self.bucket(level, 1, 1),
        ) else {
            return Vec::new();
        };

        let columns = self.width().div_ceil(BUCKET);
        let mut ids = Vec::new();
        for row in bucket_of(area.y0)..=bucket_of(area.y1) {
            let start = first + row * columns;
            let buckets = self
                .buckets
                .get(start + bucket_of(area.x0)..=start + bucket_of(area.x1))
                .unwrap_or_default();
            for bucket in buckets {
                ids.extend_from_slice(bucket);
            }
        }

        ids.sort_unstable();
        ids
    }

    fn any_transparent(&self, level: usize, cells: Rect) -> bool {
        let (Some(area), Some(first)) = (cells.intersect(self.cell_bounds()), self.bucket(level, 1, 1)) else {
            return false;
        };

        let columns = self.width().div_ceil(BUCKET);
        (bucket_of(area.y0)..=bucket_of(area.y1)).any(|row| {
            let start = first + row * columns;
            self.transparent
                .get(start + bucket_of(area.x0)..=start + bucket_of(area.x1))
                .unwrap_or_default()
                .iter()
                .any(|count| *count > 0)
        })
    }

    fn reaches(&self, from: usize, to: usize, cells: Rect, bound: i32) -> bool {
        if from == to {
            return true;
        }

        usize::try_from(bound).is_ok_and(|bound| from.abs_diff(to) <= bound)
            && (from.min(to) + 1..=from.max(to)).all(|level| self.any_transparent(level, cells))
    }

    fn column_open(&self, x: i32, y: i32, from: usize, to: usize) -> bool {
        let (low, high) = (from.min(to), from.max(to));
        let open = if to < from { low..high } else { low + 1..high + 1 };

        (low + 1..=high).all(|level| self.cell(level, x, y).is_some_and(|cell| cell.transparent > 0))
            && open
                .into_iter()
                .all(|level| self.cell(level, x, y).is_some_and(|cell| !cell.blocked()))
    }

    fn replace(&mut self, id: u64, atom: Option<LightingAtom>, track: bool) {
        let atom = atom.filter(|atom| atom.affects_lighting());
        if self.atoms.get(&id) == atom.as_ref() {
            return;
        }

        if let Some(old) = self.atoms.remove(&id) {
            self.apply(id, old, false, track);
        }

        if let Some(atom) = atom {
            self.atoms.insert(id, atom);
            self.apply(id, atom, true, track);
        }
    }

    fn apply(&mut self, id: u64, atom: LightingAtom, attach: bool, track: bool) {
        let Some(cell) = tile_index(self.size, atom.position) else {
            return;
        };
        let Some(level) = cell.checked_div(self.plane()) else {
            return;
        };
        let Position { x, y, .. } = atom.position;

        // Both sides of a transparency change are counted when the source marks its reach.
        if attach {
            self.apply_transparent(level, cell, atom, attach, track);
        }

        if let Some(source) = atom.source {
            let (source_x, source_y, bound) = source.footprint();
            if let Some(bucket) = self
                .bucket(level, source_x, source_y)
                .and_then(|bucket| self.buckets.get_mut(bucket))
            {
                match bucket.binary_search(&id) {
                    Ok(index) if !attach => {
                        bucket.remove(index);
                    },
                    Err(index) if attach => bucket.insert(index, id),
                    _ => {},
                }
            }

            if attach && let Some(reach) = self.reach.get_mut(level) {
                *reach = (*reach).max(bound);
            }

            if track {
                self.mark_source(level, source);
            }
        }

        if !attach {
            self.apply_transparent(level, cell, atom, attach, track);
        }

        if atom.blocks
            && let Some(state) = self.cells.get_mut(cell)
        {
            let before = state.blocked();
            state.blockers = step(state.blockers, attach);
            if track && before != state.blocked() {
                self.mark_shadows(level, x, y);
            }
        }

        if atom.fullbright
            && let Some(state) = self.cells.get_mut(cell)
        {
            let before = state.fullbright > 0;
            state.fullbright = step(state.fullbright, attach);
            if track && before != (state.fullbright > 0) {
                self.mark(level, Rect::cell(x, y).corners());
                self.mark_edges(level, x, y);
            }
        }

        if atom.ambient != [0.0; 3] {
            let members = self.ambient.entry(cell).or_default();
            match members.binary_search(&id) {
                Ok(index) if !attach => {
                    members.remove(index);
                },
                Err(index) if attach => members.insert(index, id),
                _ => {},
            }

            let mut ambient = [0.0f32; 3];
            for member in members.iter().filter_map(|member| self.atoms.get(member)) {
                for (slot, value) in ambient.iter_mut().zip(member.ambient) {
                    *slot += value;
                }
            }

            if members.is_empty() {
                self.ambient.remove(&cell);
            }

            if let Some(state) = self.cells.get_mut(cell) {
                state.ambient = ambient;
            }

            if track {
                self.mark(level, Rect::cell(x, y).corners());
            }
        }
    }

    fn apply_transparent(&mut self, level: usize, cell: usize, atom: LightingAtom, attach: bool, track: bool) {
        let Some(state) = atom.transparent.then(|| self.cells.get_mut(cell)).flatten() else {
            return;
        };

        let before = state.transparent > 0;
        state.transparent = step(state.transparent, attach);
        let after = state.transparent > 0;
        if before == after {
            return;
        }

        let Position { x, y, .. } = atom.position;
        if let Some(count) = self
            .bucket(level, x, y)
            .and_then(|bucket| self.transparent.get_mut(bucket))
        {
            *count = step(*count, after);
        }

        if track {
            self.mark_column(x, y);
        }
    }

    fn mark(&mut self, level: usize, corners: Rect) {
        let Some(corners) = corners.intersect(self.corner_bounds()) else {
            return;
        };

        if let Some(regions) = self.dirty.get_mut(level) {
            regions.push(corners);
        }
    }

    fn mark_source(&mut self, level: usize, source: LightSource) {
        let (x, y, bound) = source.footprint();
        let reach = Rect::reach(x, y, bound);
        for target in 0..self.levels() {
            if self.reaches(level, target, reach, bound) {
                self.mark(target, reach.corners());
            }
        }
    }

    fn sources_over(&self, x: i32, y: i32) -> Vec<(usize, LightSource)> {
        let mut sources = Vec::new();
        for level in 0..self.levels() {
            for id in self.sources_near(level, Rect::cell(x, y)) {
                let Some(source) = self.atoms.get(&id).and_then(|atom| atom.source) else {
                    continue;
                };

                let (source_x, source_y, bound) = source.footprint();
                if Rect::reach(source_x, source_y, bound).contains(x, y) {
                    sources.push((level, source));
                }
            }
        }

        sources
    }

    /// A blocker at `(x, y)` shades whatever lies behind it for every source that reaches it, and
    /// cuts the column light crosses levels through.
    fn mark_shadows(&mut self, level: usize, x: i32, y: i32) {
        for (source_level, source) in self.sources_over(x, y) {
            let (source_x, source_y, bound) = source.footprint();
            if self.reaches(source_level, level, Rect::reach(source_x, source_y, bound), bound) {
                self.mark_source(source_level, source);
            }
        }
    }

    /// Transparency at `(x, y)` decides which levels the sources over it land on, so this can't
    /// go by the buckets that just changed.
    fn mark_column(&mut self, x: i32, y: i32) {
        for (source_level, source) in self.sources_over(x, y) {
            let (source_x, source_y, bound) = source.footprint();
            let corners = Rect::reach(source_x, source_y, bound).corners();
            for target in 0..self.levels() {
                if usize::try_from(bound).is_ok_and(|bound| source_level.abs_diff(target) <= bound) {
                    self.mark(target, corners);
                }
            }
        }
    }

    /// `demir_light_edge_only` sources beside `(x, y)` depend on whether it is fullbright.
    fn mark_edges(&mut self, level: usize, x: i32, y: i32) {
        for id in self.sources_near(level, Rect::cell(x, y)) {
            let Some(source) = self.atoms.get(&id).and_then(|atom| atom.source) else {
                continue;
            };

            let (source_x, source_y, _) = source.footprint();
            if source.edge_only && source_x.abs_diff(x) + source_y.abs_diff(y) == 1 {
                self.mark_source(level, source);
            }
        }
    }

    fn solve(&mut self, level: usize, corners: Rect) -> Option<Range<usize>> {
        let corners = corners.intersect(self.corner_bounds())?;
        let targets = corners.cells().intersect(self.cell_bounds())?;
        let span = usize::try_from(corners.x1 - corners.x0).ok()? + 1;
        let rows = usize::try_from(corners.y1 - corners.y0).ok()? + 1;
        let count = span.checked_mul(rows)?;
        let local = |x: i32, y: i32| {
            corners.contains(x, y).then(|| {
                usize::try_from(y - corners.y0).unwrap_or(0) * span + usize::try_from(x - corners.x0).unwrap_or(0)
            })
        };

        let mut regular = vec![[0.0f32; 3]; count];
        let mut peaks = vec![[0.0f32; 3]; count];
        let mut stamps = vec![0usize; count];
        let mut candidates = Vec::new();
        for source_level in 0..self.levels() {
            let reach = self.reach.get(source_level).copied().unwrap_or(0);
            if self.reaches(source_level, level, targets.expand(reach), reach) {
                candidates.extend(
                    self.sources_near(source_level, targets)
                        .into_iter()
                        .map(|id| (id, source_level)),
                );
            }
        }
        candidates.sort_unstable();

        for (stamp, (id, source_level)) in candidates.into_iter().enumerate() {
            let stamp = stamp + 1;
            let Some(source) = self.atoms.get(&id).and_then(|atom| atom.source) else {
                continue;
            };

            let (source_x, source_y, bound) = source.footprint();
            let Some(area) = Rect::reach(source_x, source_y, bound).intersect(targets) else {
                continue;
            };

            if !self.reaches(source_level, level, area, bound)
                || source.edge_only && !self.touches_dark_cell(source_level, source_x, source_y)
            {
                continue;
            }

            let dz = level as f32 - source_level as f32;
            for target_y in area.y0..=area.y1 {
                for target_x in area.x0..=area.x1 {
                    if self.cell(source_level, target_x, target_y).is_none_or(Cell::blocked)
                        || (source_level != level && !self.column_open(target_x, target_y, source_level, level))
                        || !self.line_of_sight(source_level, source_x, source_y, target_x, target_y)
                    {
                        continue;
                    }

                    let neighbors = [
                        (target_x - 1, target_y - 1),
                        (target_x, target_y - 1),
                        (target_x - 1, target_y),
                        (target_x, target_y),
                    ];
                    for (corner_x, corner_y) in neighbors {
                        let Some(index) = local(corner_x, corner_y) else {
                            continue;
                        };
                        let (Some(seen), Some(regular), Some(peak)) =
                            (stamps.get_mut(index), regular.get_mut(index), peaks.get_mut(index))
                        else {
                            continue;
                        };

                        if *seen == stamp {
                            continue;
                        }

                        *seen = stamp;
                        let strength = source.strength(
                            corner_x as f32 - source.origin[0],
                            corner_y as f32 - source.origin[1],
                            dz,
                        );
                        if strength == 0.0 || !strength.is_finite() {
                            continue;
                        }

                        let contribution = source.color.map(|channel| channel * strength);
                        if source.peak {
                            for (slot, value) in peak.iter_mut().zip(contribution) {
                                *slot = slot.max(value);
                            }
                        } else {
                            for (slot, value) in regular.iter_mut().zip(contribution) {
                                *slot += value;
                            }
                        }
                    }
                }
            }
        }

        let row = self.width() + 1;
        let base = level.checked_mul(row * (self.height() + 1))?;
        let step = self.corner_step;
        let first = usize::try_from(corners.y0).ok()? * row + usize::try_from(corners.x0).ok()?;
        for line in 0..rows {
            for column in 0..span {
                let index = line * span + column;
                let (Some(regular), Some(peak)) = (regular.get(index), peaks.get(index)) else {
                    continue;
                };

                if let Some(slot) = self.points.get_mut(base + first + line * row + column) {
                    let color = normalize_color([regular[0] + peak[0], regular[1] + peak[1], regular[2] + peak[2]]);
                    *slot = round_to_step(color, step);
                }
            }
        }

        for y in targets.y0..=targets.y1 {
            for x in targets.x0..=targets.x1 {
                let tile = self.sample(level, x, y);
                if let Some(slot) = self.cell_index(level, x, y).and_then(|index| self.tiles.get_mut(index)) {
                    *slot = tile;
                }
            }
        }

        let start = self.cell_index(level, targets.x0, targets.y0)?;
        let end = self.cell_index(level, targets.x1, targets.y1)? + 1;

        Some(start..end)
    }

    fn sample(&self, level: usize, x: i32, y: i32) -> LightTile {
        let cell = self.cell(level, x, y).copied().unwrap_or_default();
        if cell.fullbright > 0 {
            return LightTile { corners: [[1.0; 3]; 4] };
        }

        let corner = |corner_x: i32, corner_y: i32| {
            let point = self.point(level, corner_x, corner_y).unwrap_or_default();
            [
                (point[0] + cell.ambient[0]).clamp(0.0, 1.0),
                (point[1] + cell.ambient[1]).clamp(0.0, 1.0),
                (point[2] + cell.ambient[2]).clamp(0.0, 1.0),
            ]
        };

        let mut corners = [[0.0; 3]; 4];
        corners[CORNER_SW] = corner(x - 1, y - 1);
        corners[CORNER_SE] = corner(x, y - 1);
        corners[CORNER_NW] = corner(x - 1, y);
        corners[CORNER_NE] = corner(x, y);

        LightTile { corners }
    }

    fn touches_dark_cell(&self, level: usize, x: i32, y: i32) -> bool {
        [(0, 1), (1, 0), (0, -1), (-1, 0)].into_iter().any(|(dx, dy)| {
            self.cell(level, x.saturating_add(dx), y.saturating_add(dy))
                .is_some_and(|cell| cell.fullbright == 0)
        })
    }

    fn line_of_sight(&self, level: usize, from_x: i32, from_y: i32, to_x: i32, to_y: i32) -> bool {
        let (from_x, from_y, to_x, to_y) = (i64::from(from_x), i64::from(from_y), i64::from(to_x), i64::from(to_y));
        let dx = (to_x - from_x).abs();
        let dy = (to_y - from_y).abs();
        let sx = (to_x - from_x).signum();
        let sy = (to_y - from_y).signum();
        let mut x = from_x;
        let mut y = from_y;
        let mut error = dx - dy;

        while x != to_x || y != to_y {
            let doubled = error * 2;
            if doubled > -dy {
                error -= dy;
                x += sx;
            }

            if doubled < dx {
                error += dx;
                y += sy;
            }

            if x == to_x && y == to_y {
                break;
            }

            let blocked = i32::try_from(x)
                .ok()
                .zip(i32::try_from(y).ok())
                .and_then(|(x, y)| self.cell(level, x, y))
                .is_some_and(Cell::blocked);

            if blocked {
                return false;
            }
        }

        true
    }
}

fn bucket_of(coordinate: i32) -> usize {
    usize::try_from(coordinate.saturating_sub(1)).unwrap_or(0) / BUCKET
}

fn step(count: u32, attach: bool) -> u32 {
    if attach {
        count.saturating_add(1)
    } else {
        count.saturating_sub(1)
    }
}

fn merge_regions(mut regions: Vec<Rect>) -> Vec<Rect> {
    let mut merged: Vec<Rect> = Vec::with_capacity(regions.len());
    while let Some(mut region) = regions.pop() {
        while let Some(index) = merged.iter().position(|other| other.intersect(region).is_some()) {
            region = region.union(merged.swap_remove(index));
        }
        merged.push(region);
    }

    if merged.len() > MAX_REGIONS {
        let first = merged.first().copied();
        return first
            .map(|first| vec![merged.iter().fold(first, |bounds, region| bounds.union(*region))])
            .unwrap_or_default();
    }

    merged
}

/// Inclusive bounds, in one-based cells or zero-based corners depending on the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Rect {
    fn cell(x: i32, y: i32) -> Self {
        Self {
            x0: x,
            y0: y,
            x1: x,
            y1: y,
        }
    }

    fn reach(x: i32, y: i32, bound: i32) -> Self {
        Self::cell(x, y).expand(bound)
    }

    fn expand(self, by: i32) -> Self {
        Self {
            x0: self.x0.saturating_sub(by),
            y0: self.y0.saturating_sub(by),
            x1: self.x1.saturating_add(by),
            y1: self.y1.saturating_add(by),
        }
    }

    fn corners(self) -> Self {
        Self {
            x0: self.x0.saturating_sub(1),
            y0: self.y0.saturating_sub(1),
            ..self
        }
    }

    fn cells(self) -> Self {
        Self {
            x1: self.x1.saturating_add(1),
            y1: self.y1.saturating_add(1),
            ..self
        }
    }

    fn contains(self, x: i32, y: i32) -> bool {
        (self.x0..=self.x1).contains(&x) && (self.y0..=self.y1).contains(&y)
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let rect = Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        };

        (rect.x0 <= rect.x1 && rect.y0 <= rect.y1).then_some(rect)
    }

    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LightingAtom {
    pub position: Position,
    pub source: Option<LightSource>,
    pub blocks: bool,
    pub transparent: bool,
    pub ambient: [f32; 3],
    pub fullbright: bool,
}

impl LightingAtom {
    pub(crate) fn affects_lighting(self) -> bool {
        self.source.is_some()
            || self.blocks
            || self.transparent
            || self.fullbright
            || self.ambient.iter().any(|value| *value != 0.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LightSource {
    /// Zero-based map coordinates, where integer coordinates are tile corners.
    pub origin: [f32; 2],
    /// One-based turf coordinates used for visibility and spatial indexing.
    pub cell: [i32; 2],
    pub range: f32,
    pub inner_range: f32,
    pub power: f32,
    pub color: [f32; 3],
    pub angle: f32,
    pub direction: f32,
    pub height: f32,
    pub curve: f32,
    pub peak: bool,
    pub edge_only: bool,
    pub quadratic: f32,
    pub constant: f32,
}

impl LightSource {
    fn strength(self, dx: f32, dy: f32, dz: f32) -> f32 {
        let distance_squared = (dx * dx + dy * dy + dz * dz + self.height).max(0.0);
        if !self.in_cone(dx, dy) {
            return 0.0;
        }

        let cone = self.cone_strength(dx, dy);
        if self.quadratic != 0.0 {
            let attenuation = self.constant + self.quadratic / distance_squared.max(EPSILON);
            return attenuation.max(0.0) * self.power * cone;
        }

        let distance = distance_squared.sqrt();
        if distance > self.range {
            return 0.0;
        }

        let span = (self.range - self.inner_range).max(EPSILON);
        let normalized = ((distance - self.inner_range) / span).clamp(0.0, 1.0);
        (1.0 - normalized).powf(self.curve.max(EPSILON)) * self.power * cone
    }

    fn footprint(self) -> (i32, i32, i32) {
        let center = [self.cell[0] as f32 - 0.5, self.cell[1] as f32 - 0.5];
        let offset = (self.origin[0] - center[0])
            .abs()
            .max((self.origin[1] - center[1]).abs())
            .ceil();
        (self.cell[0], self.cell[1], (self.range + offset).ceil().max(0.0) as i32)
    }

    fn in_cone(self, dx: f32, dy: f32) -> bool {
        self.cone_strength(dx, dy) > 0.0
    }

    fn cone_strength(self, dx: f32, dy: f32) -> f32 {
        if self.angle >= 360.0 || self.angle <= 0.0 || (dx == 0.0 && dy == 0.0) {
            return 1.0;
        }
        let coordinate = dx.atan2(dy).to_degrees().rem_euclid(360.0);
        let mut delta = (self.direction - coordinate).abs();
        if delta > 180.0 {
            delta = 360.0 - delta;
        }
        (1.0 - (delta - self.angle * 0.5).max(0.0) / 30.0).max(0.0)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Cell {
    blockers: u32,
    transparent: u32,
    fullbright: u32,
    ambient: [f32; 3],
}

impl Cell {
    fn blocked(&self) -> bool {
        self.blockers > 0
    }
}

fn tile_index(size: [u32; 3], position: Position) -> Option<usize> {
    let width = usize::try_from(size[0]).ok()?;
    let height = usize::try_from(size[1]).ok()?;
    let z = usize::try_from(position.z.checked_sub(1)?).ok()?;
    let y = usize::try_from(position.y.checked_sub(1)?).ok()?;
    let x = usize::try_from(position.x.checked_sub(1)?).ok()?;
    if x >= width || y >= height || z >= size[2] as usize {
        return None;
    }
    z.checked_mul(width.checked_mul(height)?)?
        .checked_add(y.checked_mul(width)?)?
        .checked_add(x)
}

fn normalize_color(mut color: [f32; 3]) -> [f32; 3] {
    let largest = color.iter().copied().fold(0.0f32, f32::max);
    if largest > 1.0 {
        for channel in &mut color {
            *channel /= largest;
        }
    }
    color.map(|channel| channel.max(0.0))
}

fn round_to_step(color: [f32; 3], step: f32) -> [f32; 3] {
    if step <= 0.0 || !step.is_finite() {
        return color;
    }

    color.map(|channel| (channel / step + 0.5).floor() * step)
}

pub(crate) fn color_bytes(text: &str) -> Option<([u8; 4], bool)> {
    let text = text.trim();
    let Some(hex) = text.strip_prefix('#') else {
        let [r, g, b] = match text.to_ascii_lowercase().as_str() {
            "black" => [0, 0, 0],
            "red" => [255, 0, 0],
            "green" => [0, 192, 0],
            "lime" => [0, 255, 0],
            "blue" => [0, 0, 255],
            "yellow" => [255, 255, 0],
            "cyan" | "aqua" => [0, 255, 255],
            "magenta" | "fuchsia" => [255, 0, 255],
            "white" => [255; 3],
            _ => return None,
        };

        return Some(([r, g, b, 255], false));
    };

    let mut out = [255u8; 4];
    match hex.len() {
        3 | 4 => {
            for (slot, digit) in out.iter_mut().zip(hex.chars()) {
                *slot = digit.to_digit(16)? as u8 * 17;
            }
        },
        6 | 8 => {
            for (slot, pair) in out.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
                *slot = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
            }
        },
        _ => return None,
    }

    Some((out, matches!(hex.len(), 4 | 8)))
}

/// BYOND weighs green with 0.557, not the usual 0.587 (of course)
const HCY_WEIGHTS: [f32; 3] = [0.299, 0.557, 0.114];

/// A color from 0 to 1. `None` when `space` is RGB.
pub(crate) fn color_from_space(space: u32, [hue, colorfulness, brightness]: [f32; 3]) -> Option<[f32; 3]> {
    let hue = hue.rem_euclid(360.0) / 60.0;
    let pure = [0.0, 4.0, 2.0].map(|shift| (((hue + shift) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0));
    let percent = |value: f32| match space {
        COLORSPACE_HCY => value / 100.0,
        _ => value.clamp(0.0, 100.0) / 100.0,
    };
    let (colorfulness, brightness) = (percent(colorfulness), percent(brightness));

    let (middle, range) = match space {
        COLORSPACE_HSV => (1.0, brightness * colorfulness),
        COLORSPACE_HSL => (0.5, colorfulness * (1.0 - (2.0 * brightness - 1.0).abs())),
        COLORSPACE_HCY => {
            let luma = pure
                .iter()
                .zip(HCY_WEIGHTS)
                .map(|(channel, weight)| channel * weight)
                .sum::<f32>();
            let limit = match brightness < luma {
                true => brightness / luma,
                false => (1.0 - brightness) / (1.0 - luma),
            };

            (luma, colorfulness * limit)
        },
        _ => return None,
    };

    Some(pure.map(|channel| brightness + (channel - middle) * range))
}

pub(crate) fn parse_color(text: Option<&str>) -> [f32; 3] {
    let Some((bytes, _)) = text.and_then(color_bytes) else {
        return [1.0; 3];
    };
    let alpha = f32::from(bytes[3]) / 255.0;
    [
        f32::from(bytes[0]) / 255.0 * alpha,
        f32::from(bytes[1]) / 255.0 * alpha,
        f32::from(bytes[2]) / 255.0 * alpha,
    ]
}

pub(crate) fn direction_angle(direction: f32) -> f32 {
    match direction as i32 {
        1 => 0.0,
        5 => 45.0,
        4 => 90.0,
        6 => 135.0,
        2 => 180.0,
        10 => 225.0,
        8 => 270.0,
        9 => 315.0,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solved(size: [i32; 3], atoms: &[LightingAtom]) -> LightingMap {
        LightingMap::build(size, 0.0, (0u64..).zip(atoms.iter().copied()))
    }

    fn blocker(position: Position) -> LightingAtom {
        LightingAtom {
            position,
            source: None,
            blocks: true,
            transparent: false,
            ambient: [0.0; 3],
            fullbright: false,
        }
    }

    fn source(position: Position) -> LightingAtom {
        LightingAtom {
            position,
            source: Some(LightSource {
                origin: [position.x as f32 - 0.5, position.y as f32 - 0.5],
                cell: [position.x, position.y],
                range: 3.0,
                inner_range: 0.0,
                power: 1.0,
                color: [1.0; 3],
                angle: 360.0,
                direction: 0.0,
                height: 0.0,
                curve: 1.0,
                peak: false,
                edge_only: false,
                quadratic: 0.0,
                constant: 0.0,
            }),
            blocks: false,
            transparent: false,
            ambient: [0.0; 3],
            fullbright: false,
        }
    }

    #[test]
    fn corner_step_rounds_every_corner_to_its_nearest_multiple() {
        let atoms = [source(Position::new(2, 2, 1))];
        let exact = solved([3, 3, 1], &atoms);
        let rounded = LightingMap::build([3, 3, 1], 0.25, (0u64..).zip(atoms));

        let pairs = rounded.tiles.iter().zip(&exact.tiles);
        for (rounded, exact) in pairs.flat_map(|(a, b)| a.corners.iter().flatten().zip(b.corners.iter().flatten())) {
            assert_eq!(*rounded, (exact / 0.25 + 0.5).floor() * 0.25);
        }

        assert_ne!(rounded.tiles, exact.tiles);
    }

    #[test]
    fn radial_light_falls_off_across_shared_corners() {
        let atoms = [source(Position::new(2, 2, 1))];
        let map = solved([3, 3, 1], &atoms);

        let center = map.tile(Position::new(2, 2, 1)).unwrap();
        let edge = map.tile(Position::new(3, 3, 1)).unwrap();
        assert!(center.corners[CORNER_SW][0] > edge.corners[CORNER_NE][0]);
        assert_eq!(center.corners[CORNER_NE], edge.corners[CORNER_SW]);
    }

    #[test]
    fn wall_fixture_offset_keeps_its_own_tile_inside_the_cone() {
        let mut centered = source(Position::new(2, 2, 1));
        let light = centered.source.as_mut().unwrap();
        light.range = 8.0;
        light.angle = 170.0;
        light.direction = 180.0;
        light.height = 1.0;
        let centered_map = solved([3, 3, 1], &[centered]);
        let centered_tile = centered_map.tile(Position::new(2, 2, 1)).unwrap();
        assert_eq!(centered_tile.corners[CORNER_NW], [0.0; 3]);
        assert_eq!(centered_tile.corners[CORNER_NE], [0.0; 3]);

        let mut wall_offset = centered;
        wall_offset.source.as_mut().unwrap().origin[1] += 0.5;
        let offset_map = solved([3, 3, 1], &[wall_offset]);
        let offset_tile = offset_map.tile(Position::new(2, 2, 1)).unwrap();
        assert!(offset_tile.corners.iter().all(|corner| corner[0] > 0.0));
    }

    #[test]
    fn quadratic_light_uses_native_attenuation_throughout_its_planar_footprint() {
        let mut atom = source(Position::new(3, 3, 1));
        let light = atom.source.as_mut().unwrap();
        light.range = 3.0;
        light.power = 1.6;
        light.height = 2.4f32.powi(2);
        light.quadratic = 1.6 * 2.2;
        light.constant = -0.11;

        let expected = 1.6 * ((1.6 * 2.2) / (2.5f32.powi(2) + 0.5f32.powi(2) + 2.4f32.powi(2)) - 0.11);
        assert!((light.strength(2.5, 0.5, 0.0) - expected).abs() < 1e-6);
        assert_eq!(light.strength(10.0, 10.0, 0.0), 0.0);
        assert_eq!(light.footprint(), (3, 3, 3));
    }

    #[test]
    fn zero_radius_quadratic_light_illuminates_its_own_turf_corners() {
        let mut atom = source(Position::new(2, 2, 1));
        let light = atom.source.as_mut().unwrap();
        light.range = 0.0;
        light.power = 0.5;
        light.height = 2.4f32.powi(2);
        light.quadratic = 0.5 * 2.2;
        light.constant = -0.11;

        let map = solved([3, 3, 1], &[atom]);
        let center = map.tile(Position::new(2, 2, 1)).unwrap();
        assert!(center.corners.iter().all(|corner| corner[0] > 0.0));
        assert_eq!(map.tile(Position::new(1, 1, 1)).unwrap().corners[CORNER_SW], [0.0; 3]);
        assert_eq!(map.tile(Position::new(3, 3, 1)).unwrap().corners[CORNER_NE], [0.0; 3]);
    }

    #[test]
    fn blockers_shadow_cells_behind_them() {
        let atoms = [
            source(Position::new(1, 2, 1)),
            LightingAtom {
                position: Position::new(2, 2, 1),
                source: None,
                blocks: true,
                transparent: false,
                ambient: [0.0; 3],
                fullbright: false,
            },
        ];
        let map = solved([4, 3, 1], &atoms);

        let shadow = map.tile(Position::new(3, 2, 1)).unwrap();
        assert!(shadow.corners[CORNER_SW][0] > 0.0);
        assert_eq!(shadow.corners[CORNER_SE], [0.0; 3]);
        assert_eq!(shadow.corners[CORNER_NE], [0.0; 3]);
    }

    fn transparent(position: Position) -> LightingAtom {
        LightingAtom {
            blocks: false,
            transparent: true,
            ..blocker(position)
        }
    }

    #[test]
    fn light_falls_through_a_transparent_cell_to_the_level_below() {
        let lamp = source(Position::new(2, 2, 2));
        let closed = solved([3, 3, 2], &[lamp]);
        assert_eq!(closed.tile(Position::new(2, 2, 1)).unwrap().corners, [[0.0; 3]; 4]);

        let open = solved([3, 3, 2], &[lamp, transparent(Position::new(2, 2, 2))]);
        let below = open.tile(Position::new(2, 2, 1)).unwrap();
        let level = open.tile(Position::new(2, 2, 2)).unwrap();
        assert!(below.corners.iter().all(|corner| corner[0] > 0.0));
        assert!(below.corners[CORNER_NE][0] < level.corners[CORNER_NE][0]);
        assert_eq!(open.tile(Position::new(3, 3, 1)).unwrap().corners[CORNER_NE], [0.0; 3]);
    }

    #[test]
    fn light_rises_into_transparent_cells_above() {
        let lamp = source(Position::new(2, 2, 1));
        let open = solved([3, 3, 2], &[lamp, transparent(Position::new(2, 2, 2))]);
        let hole = open.tile(Position::new(2, 2, 2)).unwrap();
        assert!(hole.corners.iter().all(|corner| corner[0] > 0.0));
        assert_eq!(
            open.tile(Position::new(3, 3, 2)).unwrap().corners[CORNER_SW],
            hole.corners[CORNER_NE]
        );
        assert_eq!(open.tile(Position::new(3, 3, 2)).unwrap().corners[CORNER_NE], [0.0; 3]);

        let covered = solved(
            [3, 3, 2],
            &[
                lamp,
                transparent(Position::new(2, 2, 2)),
                blocker(Position::new(2, 2, 2)),
            ],
        );
        assert_eq!(covered.tile(Position::new(2, 2, 2)).unwrap().corners, [[0.0; 3]; 4]);
    }

    #[test]
    fn peak_sources_do_not_sum_with_each_other() {
        let mut left = source(Position::new(1, 1, 1));
        left.source.as_mut().unwrap().peak = true;
        let mut right = source(Position::new(2, 1, 1));
        right.source.as_mut().unwrap().peak = true;
        let one = solved([2, 1, 1], &[left]);
        let both = solved([2, 1, 1], &[left, right]);

        assert!(both.tile(Position::new(1, 1, 1)).unwrap().corners[CORNER_SW][0] <= 1.0);
        assert!(
            both.tile(Position::new(1, 1, 1)).unwrap().corners[CORNER_SW][0]
                >= one.tile(Position::new(1, 1, 1)).unwrap().corners[CORNER_SW][0]
        );
    }

    #[test]
    fn fullbright_and_ambient_are_cell_local() {
        let atoms = [
            LightingAtom {
                position: Position::new(1, 1, 1),
                source: None,
                blocks: false,
                transparent: false,
                ambient: [0.1, 0.2, 0.3],
                fullbright: false,
            },
            LightingAtom {
                position: Position::new(2, 1, 1),
                source: None,
                blocks: false,
                transparent: false,
                ambient: [0.0; 3],
                fullbright: true,
            },
        ];
        let map = solved([2, 1, 1], &atoms);

        assert_eq!(map.tile(Position::new(1, 1, 1)).unwrap().corners[0], [0.1, 0.2, 0.3]);
        assert_eq!(map.tile(Position::new(2, 1, 1)).unwrap().corners, [[1.0; 3]; 4]);
    }

    #[test]
    fn colors_parse_alpha_and_byond_directions() {
        assert_eq!(parse_color(Some("#ff000080")), [128.0 / 255.0, 0.0, 0.0]);
        assert_eq!(color_bytes("#f3fffac4"), Some(([0xf3, 0xff, 0xfa, 0xc4], true)));
        assert_eq!(color_bytes("#0f8"), Some(([0x00, 0xff, 0x88, 0xff], false)));
        assert_eq!(color_bytes("teal-ish"), None);
        assert_eq!(direction_angle(5.0), 45.0);
        assert_eq!(direction_angle(8.0), 270.0);
    }

    fn assert_edit_matches_full_solve(
        map: &mut LightingMap, atoms: &mut std::collections::BTreeMap<u64, LightingAtom>, id: u64,
        atom: Option<LightingAtom>,
    ) {
        let before = map.tiles.clone();
        match atom {
            Some(atom) => atoms.insert(id, atom),
            None => atoms.remove(&id),
        };
        map.set(id, atom);
        let changed = map.solve_dirty().unwrap_or(0..0);

        let expected = LightingMap::build(
            [map.size[0] as i32, map.size[1] as i32, map.size[2] as i32],
            map.corner_step,
            atoms.iter().map(|(id, atom)| (*id, *atom)),
        );
        assert!(map.tiles == expected.tiles, "edit to {id} diverged from a full solve");
        for (index, (before, after)) in before.iter().zip(&map.tiles).enumerate() {
            assert!(
                changed.contains(&index) || before == after,
                "tile {index} changed outside {changed:?}"
            );
        }
    }

    #[test]
    fn incremental_edits_match_a_full_solve() {
        let mut atoms = std::collections::BTreeMap::new();
        let mut next = 0u64;
        let mut add = |atoms: &mut std::collections::BTreeMap<u64, LightingAtom>, atom| {
            next += 1;
            atoms.insert(next, atom);
            next
        };

        for z in 1..=2 {
            for y in 1..=30 {
                add(&mut atoms, blocker(Position::new(20, y, z)));
            }
            for x in 22..=40 {
                for y in 1..=30 {
                    let mut sun = source(Position::new(x, y, z));
                    if let Some(light) = sun.source.as_mut() {
                        light.peak = true;
                        light.height = -0.5;
                        light.color = [0.9, 0.8, 0.7];
                    }
                    add(&mut atoms, sun);
                }
            }
        }
        let lamp = add(&mut atoms, source(Position::new(10, 10, 1)));
        let mut edge = source(Position::new(5, 25, 1));
        if let Some(light) = edge.source.as_mut() {
            light.edge_only = true;
            light.range = 5.0;
        }
        add(&mut atoms, edge);
        for (x, y) in [(5, 26), (5, 24), (4, 25)] {
            add(
                &mut atoms,
                LightingAtom {
                    blocks: false,
                    fullbright: true,
                    ..blocker(Position::new(x, y, 1))
                },
            );
        }
        let ambient = add(
            &mut atoms,
            LightingAtom {
                blocks: false,
                ambient: [0.1, 0.0, 0.2],
                ..blocker(Position::new(12, 12, 1))
            },
        );

        let mut map = LightingMap::build([40, 30, 2], 0.0, atoms.iter().map(|(id, atom)| (*id, *atom)));
        let mut moved = source(Position::new(11, 10, 1));
        assert_edit_matches_full_solve(&mut map, &mut atoms, lamp, Some(moved));

        if let Some(light) = moved.source.as_mut() {
            light.origin[0] += 0.5;
            light.range = 7.0;
            light.color = [0.2, 0.4, 1.0];
        }
        assert_edit_matches_full_solve(&mut map, &mut atoms, lamp, Some(moved));
        assert_edit_matches_full_solve(&mut map, &mut atoms, lamp, Some(source(Position::new(19, 15, 1))));

        let wall = next + 1;
        assert_edit_matches_full_solve(&mut map, &mut atoms, wall, Some(blocker(Position::new(17, 15, 1))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, wall, Some(blocker(Position::new(20, 5, 2))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, 1, None);
        assert_edit_matches_full_solve(&mut map, &mut atoms, ambient, None);
        assert_edit_matches_full_solve(
            &mut map,
            &mut atoms,
            next + 2,
            Some(LightingAtom {
                blocks: false,
                fullbright: true,
                ..blocker(Position::new(6, 25, 1))
            }),
        );
        assert_edit_matches_full_solve(&mut map, &mut atoms, lamp, None);

        let hole = next + 3;
        assert_edit_matches_full_solve(&mut map, &mut atoms, hole, Some(transparent(Position::new(10, 10, 2))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, lamp, Some(source(Position::new(9, 10, 1))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, lamp, Some(source(Position::new(12, 11, 1))));
        let glass = next + 4;
        assert_edit_matches_full_solve(&mut map, &mut atoms, glass, Some(transparent(Position::new(11, 11, 2))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, hole, None);
        let upstairs = next + 5;
        assert_edit_matches_full_solve(&mut map, &mut atoms, upstairs, Some(source(Position::new(13, 11, 2))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, wall, Some(blocker(Position::new(11, 11, 1))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, wall, Some(blocker(Position::new(11, 11, 2))));
        assert_edit_matches_full_solve(&mut map, &mut atoms, glass, None);
        assert_edit_matches_full_solve(&mut map, &mut atoms, upstairs, None);
    }

    #[test]
    fn an_appended_level_lights_like_a_full_solve() {
        let below = [source(Position::new(2, 2, 1)), blocker(Position::new(3, 3, 1))];
        let above = [transparent(Position::new(2, 2, 2)), source(Position::new(1, 3, 2))];
        let mut map = solved([3, 3, 1], &below);

        map.append_level();
        for (id, atom) in (below.len() as u64..).zip(above) {
            map.set(id, Some(atom));
        }
        map.solve_dirty();

        assert_eq!(map, solved([3, 3, 2], &[below, above].concat()));
        assert!(map.tile(Position::new(2, 2, 2)).unwrap().corners[0][0] > 0.0);
    }

    #[test]
    fn moving_a_light_rewrites_only_its_neighborhood() {
        let mut map = solved([200, 200, 1], &[source(Position::new(100, 100, 1))]);
        map.set(0, Some(source(Position::new(101, 100, 1))));
        let changed = map.solve_dirty().expect("the move relights tiles");

        assert!(changed.len() < 200 * 12, "{changed:?}");
        assert_eq!(map, solved([200, 200, 1], &[source(Position::new(101, 100, 1))]));
    }
}
