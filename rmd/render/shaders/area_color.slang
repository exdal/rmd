import common;

static const u32 WORKGROUP_SIZE = 64;

[[vk::binding(0, 0)]]
Sampler2D sheet;

[[vk::binding(1, 0)]]
RWStructuredBuffer<u32> area_colors;

groupshared f32x4 partial[WORKGROUP_SIZE];

[shader("compute")]
[numthreads(WORKGROUP_SIZE, 1, 1)]
func cs_main(
    u32x3 thread : SV_GroupThreadID,
    uniform u32x2 source_position,
    uniform u32x2 source_size,
    uniform u32 icon
) {
    let lane = thread.x;
    let texel_count = source_size.x * source_size.y;

    var sum = f32x4(0.0);
    for (u32 index = lane; index < texel_count; index += WORKGROUP_SIZE) {
        let coord = u32x2(index % source_size.x, index / source_size.x);
        let texel = sheet.Load(i32x3(i32x2(source_position + coord), 0));

        sum += f32x4(texel.rgb * texel.a, texel.a);
    }

    partial[lane] = sum;
    GroupMemoryBarrierWithGroupSync();

    for (u32 width = WORKGROUP_SIZE / 2; width > 0; width /= 2) {
        if (lane < width) {
            partial[lane] += partial[lane + width];
        }

        GroupMemoryBarrierWithGroupSync();
    }

    if (lane == 0) {
        let total = partial[0];
        let color = total.a > 0.0 ? f32x4(total.rgb / total.a, 1.0) : f32x4(1.0);

        area_colors[icon] = pack_unorm4x8(color);
    }
}
