import common;
import spec;
import sprite_shared;

[[vk::binding(0, 1)]]
Sampler2D sheet_0;
[[vk::binding(1, 1)]]
Sampler2D sheet_1;
[[vk::binding(2, 1)]]
Sampler2D sheet_2;
[[vk::binding(3, 1)]]
Sampler2D sheet_3;
[[vk::binding(4, 1)]]
Sampler2D sheet_4;
[[vk::binding(5, 1)]]
Sampler2D sheet_5;
[[vk::binding(6, 1)]]
Sampler2D sheet_6;
[[vk::binding(7, 1)]]
Sampler2D sheet_7;
[[vk::binding(8, 1)]]
Sampler2D sheet_8;
[[vk::binding(9, 1)]]
Sampler2D sheet_9;
[[vk::binding(10, 1)]]
Sampler2D sheet_10;
[[vk::binding(11, 1)]]
Sampler2D sheet_11;
[[vk::binding(12, 1)]]
Sampler2D sheet_12;
[[vk::binding(13, 1)]]
Sampler2D sheet_13;
[[vk::binding(14, 1)]]
Sampler2D sheet_14;
[[vk::binding(15, 1)]]
Sampler2D sheet_15;

[[vk::binding(1, 0)]]
StructuredBuffer<Sprite> sprites;

[[vk::binding(2, 0)]]
StructuredBuffer<u32> visible_sprite_indices;

[[vk::binding(3, 0)]]
StructuredBuffer<u32> area_colors;

struct VSOutput {
    f32x4 position : SV_Position;
    f32x2 uv;
    f32x2 local;
    nointerpolation u32 sprite_id;
    nointerpolation u32 sheet_slot;
    nointerpolation f32 focus_brightness;
    nointerpolation f32 placement_flash_strength;
};

static const f32x2 CORNERS[4] = {
    f32x2(0.0, 0.0),
    f32x2(1.0, 0.0),
    f32x2(0.0, 1.0),
    f32x2(1.0, 1.0),
};

[shader("vertex")]
func vs_main(
    u32 vertex_id : SV_VulkanVertexID,
    u32 instance_id : SV_VulkanInstanceID,
    uniform f32x2 center,
    uniform f32x2 viewport,
    uniform f32 zoom,
    uniform u32 base,
    uniform u32x2 focused_area_owner,
    uniform u32x2 placement_flash_owner,
    uniform f32 placement_flash_strength
) -> VSOutput {
    let visible = visible_sprite_indices[instance_id + base];
    let sprite_index = visible & VISIBLE_INDEX_MASK;
    let sprite = sprites[sprite_index];
    let corner = CORNERS[vertex_id & 3];
    let position_size = sprite.position_size();
    let flags = sprite.flags();

    let half_size = position_size.zw * 0.5;
    let map = position_size.xy + half_size + sprite.turned(corner * position_size.zw - half_size);
    let view = (map - center) * zoom;
    let clip = view / (viewport * 0.5);

    VSOutput output;
    output.position = f32x4(clip.x, -clip.y, f32(sprite.z) / LEVEL_DEPTH_SCALE, 1.0);
    let local_uv = f32x2(corner.x, 1.0 - corner.y);
    output.uv = f32x2(sprite.source_position()) + local_uv * f32x2(sprite.source_size());
    output.local = corner;
    let is_area = (flags & SPRITE_FLAG_AREA) != 0;
    let is_area_outline = (flags & SPRITE_AREA_EDGE_MASK) != 0;
    let focus_active = any(focused_area_owner != u32x2(0));
    let inside_focus = all(sprite.area_owner == focused_area_owner);
    let hidden = (is_area_outline && (focus_active ? !inside_focus : !SHOW_AREA_OUTLINES)) ||
        (is_area && !is_area_outline && !SHOW_AREAS);
    output.sprite_id = hidden ? 0 : sprite_index + 1;
    output.sheet_slot = visible >> VISIBLE_SLOT_SHIFT;
    output.focus_brightness = focus_active && !inside_focus ? 0.33 : 1.0;
    output.placement_flash_strength = all(sprite.owner == placement_flash_owner)
        ? saturate(placement_flash_strength)
        : 0.0;

    return output;
}

func apply_placement_flash(f32x4 color, f32 strength) -> f32x4 {
    let green = f32x4(0.0, color.a, 0.0, color.a);

    return lerp(color, green, strength);
}

func apply_focus_brightness(f32x4 color, f32 brightness) -> f32x4 {
    return f32x4(color.rgb * brightness, color.a);
}

func sample_sheet(Sampler2D sheet, f32x2 position) -> f32x4 {
    u32 width;
    u32 height;
    sheet.GetDimensions(width, height);

    return sheet.SampleLevel(position / f32x2(width, height), 0.0);
}

func sample_slot(u32 slot, f32x2 position) -> f32x4 {
    switch (slot) {
    case 0:
        return sample_sheet(sheet_0, position);
    case 1:
        return sample_sheet(sheet_1, position);
    case 2:
        return sample_sheet(sheet_2, position);
    case 3:
        return sample_sheet(sheet_3, position);
    case 4:
        return sample_sheet(sheet_4, position);
    case 5:
        return sample_sheet(sheet_5, position);
    case 6:
        return sample_sheet(sheet_6, position);
    case 7:
        return sample_sheet(sheet_7, position);
    case 8:
        return sample_sheet(sheet_8, position);
    case 9:
        return sample_sheet(sheet_9, position);
    case 10:
        return sample_sheet(sheet_10, position);
    case 11:
        return sample_sheet(sheet_11, position);
    case 12:
        return sample_sheet(sheet_12, position);
    case 13:
        return sample_sheet(sheet_13, position);
    case 14:
        return sample_sheet(sheet_14, position);
    default:
        return sample_sheet(sheet_15, position);
    }
}

// gamma returns raw texel values so blending matches byond
func sample_sprite_I_FUCKING_HATE_BYOND(VSOutput input, bool gamma) -> f32x4 {
    if (input.sprite_id == 0) {
        discard;
    }

    let color = sprites[input.sprite_id - 1].color();
    let brightness = gamma ? linear_to_srgb(f32x3(input.focus_brightness)).x : input.focus_brightness;

    var texel = sample_slot(input.sheet_slot, input.uv);
    if (gamma) {
        texel.rgb = linear_to_srgb(texel.rgb);
    }

    let shaded = f32x4(texel.rgb * color.rgb * texel.a, texel.a * color.a);

    if (shaded.a <= 0.0) {
        discard;
    }

    return apply_focus_brightness(
        apply_placement_flash(shaded, input.placement_flash_strength),
        brightness
    );
}

func area_outline(VSOutput input) -> f32x4 {
    let sprite = sprites[input.sprite_id - 1];
    let flags = sprite.flags();
    let pixel = fwidth(input.local);
    let on_outline =
        ((flags & SPRITE_AREA_EDGE_NORTH) != 0 && input.local.y >= 1.0 - pixel.y) ||
        ((flags & SPRITE_AREA_EDGE_EAST) != 0 && input.local.x >= 1.0 - pixel.x) ||
        ((flags & SPRITE_AREA_EDGE_SOUTH) != 0 && input.local.y <= pixel.y) ||
        ((flags & SPRITE_AREA_EDGE_WEST) != 0 && input.local.x <= pixel.x);
    if (!on_outline) {
        discard;
    }

    let color = SHOW_AREAS ? f32x4(1.0) : unpack_unorm4x8(area_colors[sprite.area_icon()]);

    return apply_focus_brightness(
        apply_placement_flash(color, input.placement_flash_strength),
        input.focus_brightness
    );
}

[shader("fragment")]
func fs_main(VSOutput input) -> f32x4 {
    if (SPRITE_EDGE_ONLY) {
        if (input.sprite_id == 0) {
            discard;
        }

        let flags = sprites[input.sprite_id - 1].flags();
        if ((flags & SPRITE_AREA_EDGE_MASK) == 0) {
            discard;
        }
    }

    if (input.sprite_id == 0) {
        discard;
    }

    let flags = sprites[input.sprite_id - 1].flags();
    if ((flags & (SPRITE_FLAG_EMISSIVE_MASK | SPRITE_FLAG_EMISSIVE_BLOCKER |
                  SPRITE_FLAG_OVERLAY_LIGHT | SPRITE_FLAG_OVERLAY_LIGHT_SUBTRACT)) != 0) {
        discard;
    }

    if ((flags & SPRITE_AREA_EDGE_MASK) != 0) {
        return area_outline(input);
    }

    return to_linear(sample_sprite_I_FUCKING_HATE_BYOND(input, true));
}

struct SceneOutput {
    f32x4 color : SV_Target0;
    f32x4 emissive : SV_Target1;
};

func scene(VSOutput input) -> SceneOutput {
    if (input.sprite_id == 0) {
        discard;
    }

    let flags = sprites[input.sprite_id - 1].flags();
    if ((flags & SPRITE_AREA_EDGE_MASK) != 0) {
        discard;
    }

    if ((flags & (SPRITE_FLAG_OVERLAY_LIGHT | SPRITE_FLAG_OVERLAY_LIGHT_SUBTRACT)) != 0) {
        discard;
    }

    SceneOutput output;
    let color = sample_sprite_I_FUCKING_HATE_BYOND(input, true);
    let mask = (flags & SPRITE_FLAG_EMISSIVE_MASK) != 0;
    let blocker = (flags & SPRITE_FLAG_EMISSIVE_BLOCKER) != 0;
    output.color = mask || blocker ? f32x4(0.0) : color;
    output.emissive = (flags & (SPRITE_FLAG_EMISSIVE_MASK | SPRITE_FLAG_FULLBRIGHT)) != 0
        ? f32x4(color.a)
        : f32x4(0.0, 0.0, 0.0, color.a);

    return output;
}

[shader("fragment")]
func fs_scene(VSOutput input) -> SceneOutput {
    return scene(input);
}

struct VisibilityOutput {
    f32x4 color : SV_Target0;
    f32x4 emissive : SV_Target1;
    f32x4 visibility : SV_Target2;
};

[shader("fragment")]
func fs_visibility(VSOutput input) -> VisibilityOutput {
    let drawn = scene(input);
    let sprite = sprites[input.sprite_id - 1];
    let is_pickable =
        (sprite.flags() & (SPRITE_FLAG_EMISSIVE_MASK | SPRITE_FLAG_EMISSIVE_BLOCKER | SPRITE_FLAG_CLICK_THROUGH)) == 0 &&
        (!NODE_MODE || sprite.node_pickable != 0);

    VisibilityOutput output;
    output.color = drawn.color;
    output.emissive = drawn.emissive;
    output.visibility = is_pickable ? pack_visibility(input.sprite_id) : f32x4(0.0);

    return output;
}

[shader("fragment")]
func fs_overlay_light(VSOutput input) -> f32x4 {
    if (input.sprite_id == 0) {
        discard;
    }

    let flags = sprites[input.sprite_id - 1].flags();
    let add = (flags & SPRITE_FLAG_OVERLAY_LIGHT) != 0;
    let subtract = (flags & SPRITE_FLAG_OVERLAY_LIGHT_SUBTRACT) != 0;
    if (!add && !subtract) {
        discard;
    }

    let color = sample_sprite_I_FUCKING_HATE_BYOND(input, true);

    return f32x4(color.rgb * (subtract ? -1.0 : 1.0), color.a);
}
