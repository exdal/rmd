use crate::{Camera, GuideLine, MapViewFrame, MapViewRect};

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GpuGuideLine {
    origin: [f32; 2],
    target: [f32; 2],
    solid: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct GuidePush {
    pub(super) viewport: [f32; 2],
    pub(super) picked_count: u32,
    pub(super) stripe_offset: f32,
}

pub(super) fn guide_lines(view: &MapViewFrame<'_>) -> Vec<GpuGuideLine> {
    view.guide_lines
        .iter()
        .copied()
        .filter(|guide| is_finite(guide.origin, guide.target))
        .map(|guide| {
            let (origin, target) = project(guide, view.camera, view.rect);

            GpuGuideLine {
                origin,
                target,
                solid: u32::from(guide.solid),
            }
        })
        .filter(|guide| is_finite(guide.origin, guide.target))
        .take(u32::MAX as usize)
        .collect()
}

fn is_finite(origin: [f32; 2], target: [f32; 2]) -> bool {
    origin.iter().chain(&target).all(|value| value.is_finite())
}

fn project(guide: GuideLine, camera: Camera, rect: MapViewRect) -> ([f32; 2], [f32; 2]) {
    let logical = [
        camera.viewport_width.max(1) as f32,
        camera.viewport_height.max(1) as f32,
    ];
    let scale = [rect.width as f32 / logical[0], rect.height as f32 / logical[1]];
    let project = |point: [f32; 2]| {
        [
            ((point[0] - camera.x) * camera.zoom + logical[0] * 0.5) * scale[0],
            ((camera.y - point[1]) * camera.zoom + logical[1] * 0.5) * scale[1],
        ]
    };

    (project(guide.origin), project(guide.target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shaders::{GUIDE_FRAG, GUIDE_VERT};

    #[test]
    fn guide_lines_project_into_map_view_coordinates() {
        let guide = GuideLine {
            solid: false,
            origin: [110.0, 40.0],
            target: [130.0, 60.0],
        };
        let camera = Camera {
            x: 100.0,
            y: 50.0,
            zoom: 2.0,
            viewport_width: 800,
            viewport_height: 600,
        };
        let full = MapViewRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };

        assert_eq!(project(guide, camera, full), ([420.0, 320.0], [460.0, 280.0]));

        let right = MapViewRect { x: 800, y: 100, ..full };

        assert_eq!(project(guide, camera, right), ([420.0, 320.0], [460.0, 280.0]));

        let scaled = MapViewRect {
            width: 1600,
            height: 1200,
            ..full
        };

        assert_eq!(project(guide, camera, scaled), ([840.0, 640.0], [920.0, 560.0]));

        let panned = Camera {
            x: 110.0,
            y: 60.0,
            ..camera
        };

        assert_eq!(project(guide, panned, scaled), ([800.0, 680.0], [880.0, 600.0]));
    }

    #[test]
    fn guide_shader_layout_matches_the_host() {
        let slots = |reflection: &gir::ShaderReflection<'_>| {
            let mut slots = reflection
                .bindings
                .iter()
                .map(|binding| (binding.set, binding.binding))
                .collect::<Vec<_>>();
            slots.sort_unstable();

            slots
        };

        assert_eq!(slots(&GUIDE_FRAG.reflection), [(0, 0), (0, 1), (0, 2), (0, 3)]);
        assert_eq!(slots(&GUIDE_VERT.reflection), [(0, 0)]);
        assert_eq!(GUIDE_FRAG.reflection.push_constant_offset, 0);
        assert_eq!(
            GUIDE_FRAG.reflection.push_constant_size as usize,
            size_of::<GuidePush>()
        );
        assert_eq!(size_of::<GpuGuideLine>(), 20);
    }
}
