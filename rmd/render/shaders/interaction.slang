import common;
import spec;
import sprite_shared;

[[vk::binding(1, 0)]]
Texture2D<u32> visibility;

[[vk::binding(2, 0)]]
StructuredBuffer<Sprite> sprites;

[[vk::binding(3, 0)]]
RWStructuredBuffer<u32> pick_result;

[[vk::binding(4, 0)]]
StructuredBuffer<u32x2> connected_owners;

[[vk::binding(5, 0)]]
StructuredBuffer<u32x2> picked_owners;

struct VSOutput {
    f32x4 position : SV_Position;
    f32x2 uv;
};

[shader("vertex")]
func vs_main(u32 vertex_id : SV_VulkanVertexID) -> VSOutput {
    let uv = f32x2((vertex_id << 1) & 2, vertex_id & 2);

    VSOutput output;
    output.position = f32x4(uv * 2.0 - 1.0, 0.0, 1.0);
    output.uv = uv;
    return output;
}

func same_owner(u32x2 left, u32x2 right) -> bool {
    return all(left == right);
}

func owner_for(u32 visibility_id) -> u32x2 {
    return visibility_id == 0 ? u32x2(0) : sprites[visibility_id - 1].owner;
}

func owner_at(i32x2 pixel, u32 width, u32 height) -> u32x2 {
    if (pixel.x < 0 || pixel.y < 0 || pixel.x >= i32(width) || pixel.y >= i32(height)) {
        return u32x2(0);
    }

    return owner_for(visibility.Load(i32x3(pixel, 0)));
}

func is_highlighted_owner(u32x2 owner, u32 picked_count, u32x2 hovered_owner) -> bool {
    if (!any(owner != u32x2(0))) {
        return false;
    }

    return contains_owner(picked_owners, picked_count, owner) ||
        (any(hovered_owner != u32x2(0)) && same_owner(owner, hovered_owner));
}

static const f32 SELECTED_TINT_STRENGTH = 0.45;
static const f32 HOVERED_TINT_STRENGTH = 0.22;
static const f32 CONNECTED_TINT_STRENGTH = 0.45;

static const f32x4 GUIDE_ACCENT = f32x4(1.0, 0.5, 0.0, 1.0);

func is_connected_owner(u32x2 owner, u32 connected_count) -> bool {
    if (!any(owner != u32x2(0))) {
        return false;
    }

    for (u32 index = 0; index < connected_count; index++) {
        if (all(connected_owners[index] == owner)) {
            return true;
        }
    }

    return false;
}

func accent_color() -> f32x4 {
    return DELETE_MODE ? f32x4(1.0, 0.0, 0.0, 1.0) : f32x4(0.0, 1.0, 0.0, 1.0);
}

func marching_color(f32 path_position, f32 stripe_offset) -> f32x4 {
    let stripe_position = path_position - stripe_offset;
    let wrapped = stripe_position - floor(stripe_position / 12.0) * 12.0;

    return wrapped < 6.0 ? f32x4(1.0) : accent_color();
}

func tint_with(f32x4 accent, f32 strength) -> f32x4 {
    return f32x4(accent.rgb * strength, strength);
}

[shader("fragment")]
func fs_main(
    VSOutput input,
    uniform u32x2 cursor,
    uniform u32 cursor_valid,
    uniform u32 picked_count,
    uniform f32 stripe_offset,
    uniform u32x2 focused_area_owner,
    uniform u32 connected_count
) -> f32x4 {
    let pixel = i32x2(input.position.xy);
    u32 width;
    u32 height;
    visibility.GetDimensions(width, height);

    var hovered_owner = u32x2(0);
    if (cursor_valid != 0) {
        let hovered = visibility.Load(i32x3(i32x2(cursor), 0));
        // a focused area makes every tool inert outside it, so nothing out there highlights
        let reachable = !any(focused_area_owner != u32x2(0)) ||
            (hovered != 0 && all(sprites[hovered - 1].area_owner == focused_area_owner));
        if (reachable) {
            hovered_owner = owner_for(hovered);
        }
    }

    if (picked_count == 0 && !any(hovered_owner != u32x2(0)) && connected_count == 0) {
        discard;
    }

    let owner = owner_at(pixel, width, height);
    let on_picked = contains_owner(picked_owners, picked_count, owner);
    if (on_picked) {
        if (!HIGHLIGHT_TINT) {
            discard;
        }

        return tint_with(accent_color(), SELECTED_TINT_STRENGTH);
    }

    // the selection's links read as orange in either highlight style, matching their guide lines
    if (is_connected_owner(owner, connected_count)) {
        return tint_with(GUIDE_ACCENT, CONNECTED_TINT_STRENGTH);
    }

    let on_hovered = any(hovered_owner != u32x2(0)) && same_owner(owner, hovered_owner);
    if (on_hovered) {
        if (!HIGHLIGHT_TINT) {
            discard;
        }

        return tint_with(accent_color(), HOVERED_TINT_STRENGTH);
    }

    // tinting fills the sprite itself, so nothing is traced around it
    if (!HIGHLIGHT_TINT) {
        var nearest = i32x2(0);
        var nearest_distance = 5;
        for (i32 y = -2; y <= 2; y++) {
            for (i32 x = -2; x <= 2; x++) {
                let distance = x * x + y * y;
                if (distance == 0 || distance > 4 || distance >= nearest_distance) {
                    continue;
                }

                let neighbor = owner_at(pixel + i32x2(x, y), width, height);
                if (is_highlighted_owner(neighbor, picked_count, hovered_owner)) {
                    nearest = i32x2(x, y);
                    nearest_distance = distance;
                }
            }
        }

        if (nearest_distance != 5) {
            var path_position = 0.0;
            if (abs(nearest.y) >= abs(nearest.x)) {
                path_position = nearest.y > 0 ? f32(pixel.x) : -f32(pixel.x);
            }
            else {
                path_position = nearest.x < 0 ? f32(pixel.y) : -f32(pixel.y);
            }

            return marching_color(path_position, stripe_offset);
        }
    }

    discard;
    return f32x4(0.0);  // fuck off slang
}

[shader("compute")]
[numthreads(1, 1, 1)]
func cs_pick(
    uniform u32x2 cursor,
    uniform u32 cursor_valid
) {
    pick_result[0] = cursor_valid == 0 ? 0 : visibility.Load(i32x3(i32x2(cursor), 0));
}
