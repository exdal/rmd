use prefab::PrefabInstanceId;

use super::batch::{TEXTURE_SET, TEXTURE_SLOTS};
use crate::{Camera, IDENTITY_TRANSFORM, MapViewFrame, MapViewRect, SpriteInstance, SpriteLighting, SpriteTexture};

// the sprites, then a sheet per slot
pub(super) fn sprite_fragment_slots() -> Vec<(u32, u32)> {
    let sheets = (0..TEXTURE_SLOTS as u32).map(|slot| (TEXTURE_SET, slot));

    std::iter::once((0, 1)).chain(sheets).collect()
}

pub(super) fn sprite(z: u32) -> SpriteInstance {
    SpriteInstance {
        owner: PrefabInstanceId::from_raw(1).expect("nonzero prefab instance ID"),
        area_owner: None,
        texture: SpriteTexture::default(),
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
        z,
        is_area: false,
        hidden: false,
        click_through: false,
        node_pickable: false,
        area_edges: 0,
        lighting: SpriteLighting::Normal,
        color: [1.0; 4],
        depth: 0.0,
        transform: IDENTITY_TRANSFORM,
    }
}

pub(super) fn map_view(sprites: &[SpriteInstance]) -> MapViewFrame<'_> {
    MapViewFrame {
        rect: MapViewRect::default(),
        camera: Camera::default(),
        sprite_instances: sprites,
        focused_area: None,
        active_z: 1,
        level_count: 1,
        revision: 1,
        pending_updates: &[],
        lighting: None,
        guide_lines: &[],
        connected: &[],
        picked: &[],
        interaction: Default::default(),
        preview: None,
    }
}
