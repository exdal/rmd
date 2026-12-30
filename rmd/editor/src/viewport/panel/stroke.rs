use std::collections::HashSet;

use base::coord::Coord;
use prefab::{Prefab, PrefabInstanceId};
use render::PlacementFlash;

use crate::{
    document::{DocumentId, command::EditGroupId},
    tool::Tool,
};

const PLACEMENT_FLASH_DURATION: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ActivePlacementFlash {
    pub(super) owner: PrefabInstanceId,
    pub(super) coord: Coord,
    pub(super) started_at: f64,
}

impl ActivePlacementFlash {
    pub(super) fn sample(self, now: f64) -> Option<PlacementFlash> {
        let elapsed = (now - self.started_at).max(0.0);
        if !elapsed.is_finite() || elapsed >= PLACEMENT_FLASH_DURATION {
            return None;
        }

        Some(PlacementFlash {
            owner: self.owner,
            strength: (1.0 - elapsed / PLACEMENT_FLASH_DURATION) as f32,
        })
    }
}

pub(super) fn active_placement_flash(
    active: &mut Option<ActivePlacementFlash>, now: f64, enabled: bool,
) -> Option<(Coord, PlacementFlash)> {
    if !enabled {
        *active = None;

        return None;
    }

    let placement = (*active)?;
    let Some(flash) = placement.sample(now) else {
        *active = None;

        return None;
    };

    Some((placement.coord, flash))
}

#[derive(Debug)]
struct TileStroke {
    z: u32,
    group: EditGroupId,
    visited: HashSet<Coord>,
}

impl TileStroke {
    fn new(z: u32) -> Self {
        Self {
            z,
            group: EditGroupId::new(),
            visited: HashSet::new(),
        }
    }

    fn visit(&mut self, coord: Coord) -> Option<EditGroupId> {
        (coord.z == self.z && self.visited.insert(coord)).then_some(self.group)
    }
}

#[derive(Debug)]
pub(crate) struct PlacementStroke {
    prefab: Prefab,
    tiles: TileStroke,
}

impl PlacementStroke {
    pub(super) fn new(prefab: Prefab, z: u32) -> Self {
        Self {
            prefab,
            tiles: TileStroke::new(z),
        }
    }

    pub(super) fn matches_context(&self, tool: Tool, prefab: Option<&Prefab>, z: u32) -> bool {
        tool == Tool::Place && prefab == Some(&self.prefab) && z == self.tiles.z
    }

    pub(super) fn visit(&mut self, coord: Coord) -> Option<EditGroupId> {
        self.tiles.visit(coord)
    }
}

#[derive(Debug)]
pub(crate) struct PickStroke {
    cursor: [u32; 2],
    pressed: Coord,
    has_left_pressed: bool,
    tiles: TileStroke,
}

impl PickStroke {
    pub(super) fn new(cursor: [u32; 2], pressed: Coord) -> Self {
        Self {
            cursor,
            pressed,
            has_left_pressed: false,
            tiles: TileStroke::new(pressed.z),
        }
    }

    pub(super) fn clear(&mut self, coord: Coord) -> Option<EditGroupId> {
        self.tiles.visit(coord)
    }

    pub(super) fn move_to(&mut self, cursor: [u32; 2], coord: Coord) -> bool {
        let moved = self.cursor != cursor;
        self.cursor = cursor;
        self.has_left_pressed |= coord != self.pressed;

        moved && self.has_left_pressed
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum MoveStroke {
    Pressed {
        document: DocumentId,
        press: Coord,
    },
    Dragging {
        document: DocumentId,
        picked: PrefabInstanceId,
        press: Coord,
        origin: Coord,
        group: EditGroupId,
    },
}

impl MoveStroke {
    pub(super) const fn is_dragging(&self) -> bool {
        matches!(self, Self::Dragging { .. })
    }
}
