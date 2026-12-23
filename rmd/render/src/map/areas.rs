use gir::Access;

use crate::UpdateRange;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct AreaColorPush {
    first_sprite: u32,
    sprite_count: u32,
    group_count: u32,
}

pub(super) fn record(
    module: &mut gir::Module<'_>, pipeline: gir::PipelineId, sprites: gir::ValueId, group_limit: u32,
    ranges: &[UpdateRange],
) -> gir::Result<()> {
    for range in ranges {
        let first_sprite = u32::try_from(range.start).map_err(|_| gir::Error::InvalidProgram)?;
        let sprite_count =
            u32::try_from(range.end.saturating_sub(range.start)).map_err(|_| gir::Error::InvalidProgram)?;
        if sprite_count == 0 {
            continue;
        }

        let group_count = group_count(sprite_count, group_limit);
        module
            .begin_compute(&[(sprites, Access::COMPUTE_RW)])
            .with_name("area colors")
            .bind_compute_pipeline(pipeline)
            .bind_buffer(0, 1, sprites)
            .push_constants(
                0,
                &AreaColorPush {
                    first_sprite,
                    sprite_count,
                    group_count,
                },
            )
            .dispatch(group_count, 1, 1)
            .end_compute();
    }

    Ok(())
}

fn group_count(sprite_count: u32, limit: u32) -> u32 {
    if sprite_count == 0 {
        0
    } else {
        sprite_count.min(limit.max(1))
    }
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use super::*;
    use crate::shaders::AREA_COLOR_COMP;

    #[test]
    fn area_color_dispatch_stays_within_the_device_limit() {
        assert_eq!(group_count(0, 64), 0);
        assert_eq!(group_count(32, 64), 32);
        assert_eq!(group_count(65, 64), 64);
        assert_eq!(group_count(1, 0), 1);
    }

    #[test]
    fn area_color_compute_layout_matches_the_host() {
        assert_eq!(AREA_COLOR_COMP.reflection.local_size, [64, 1, 1]);
        assert_eq!(AREA_COLOR_COMP.reflection.push_constant_offset, 0);
        assert_eq!(
            AREA_COLOR_COMP.reflection.push_constant_size as usize,
            size_of::<AreaColorPush>()
        );

        let mut usages = AREA_COLOR_COMP
            .reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding, binding.descriptor_type, binding.usage))
            .collect::<Vec<_>>();
        usages.sort_unstable_by_key(|usage| (usage.0, usage.1));

        assert_eq!(
            usages,
            [
                (0, 1, DescriptorType::STORAGE_BUFFER, DescriptorUsage::READ_WRITE),
                (1, 0, DescriptorType::COMBINED_IMAGE_SAMPLER, DescriptorUsage::SAMPLED),
            ]
        );
        assert!(
            AREA_COLOR_COMP
                .reflection
                .bindings
                .iter()
                .any(|binding| binding.set == 1 && binding.is_variable_count)
        );
    }
}
