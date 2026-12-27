use gir::{Access, BufferUsage, Domain};

use super::{
    MapPass,
    cull::{CullView, CulledSprites},
    lights::{LightingPush, lit},
    scene::{self, CameraPush, Lights, Scene},
    sprites::VisibleRange,
};
use crate::{
    CapturedImage, Frame, GpuError, LightingFrame,
    device::{Device, check_record_errors, upload_frame},
    sheets::SheetCache,
};

const CAPTURE_CHUNK_SIZE: u32 = 1024;
const CAPTURE_WORKGROUP_SIZE: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
struct CaptureChunk {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    center: [f32; 2],
}

struct Capture<'a> {
    frame: &'a Frame<'a>,
    sheets: &'a SheetCache,
    view: usize,
    after: &'a [gir::SyncPoint],
    sprite_base: u32,
    visible: VisibleRange,
    lighting: Option<(LightingFrame<'a>, u32)>,
    size: [u32; 2],
    chunk: u32,
    chunks: Vec<CaptureChunk>,
}

impl MapPass {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn capture(
        &self, device: &Device, sheets: &SheetCache, after: &[gir::SyncPoint], frame: &Frame<'_>, view: usize,
        origin: [u32; 2], size: [u32; 2],
    ) -> Result<CapturedImage, GpuError> {
        let [width, height] = size;
        let rgba_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|len| *len > 0)
            .ok_or(GpuError::CaptureTooLarge)?;
        let map_view = frame
            .map_views
            .get(view)
            .filter(|map_view| !map_view.rect.is_empty() && self.sprites.is_uploaded(view, map_view.revision))
            .ok_or(GpuError::CaptureUnavailable)?;
        let (sprite_base, visible) = self
            .sprites
            .visible(view, map_view.active_z, frame.underlay_depth)
            .ok_or(GpuError::CaptureUnavailable)?;
        let lighting = match lit(map_view) {
            Some(lighting) => {
                let base = self
                    .lights
                    .base(view)
                    .filter(|_| self.lights.is_uploaded(view, &lighting))
                    .ok_or(GpuError::CaptureUnavailable)?;

                Some((lighting, base))
            },
            None => None,
        };

        let chunk = CAPTURE_CHUNK_SIZE
            .min(device.limits.max_image_dimension_2d)
            .min(width.max(height));
        let capture = Capture {
            frame,
            sheets,
            view,
            after,
            sprite_base,
            visible,
            lighting,
            size,
            chunk,
            chunks: capture_chunks(origin, size, chunk),
        };

        let mut context = device.create_context()?;
        let readback = device.create_buffer(
            u64::from(chunk) * u64::from(chunk) * 4,
            BufferUsage::STORAGE,
            gir::MemoryLocation::GPU_TO_CPU,
            "capture readback",
        )?;
        let rgba = self.capture_chunks(device, &mut context, readback, &capture, rgba_len);

        if rgba.is_err() {
            let _ = device.wait_idle();
        }

        device.destroy_buffer(readback);

        Ok(CapturedImage {
            width,
            height,
            rgba: rgba?,
        })
    }

    fn capture_chunks(
        &self, device: &Device, context: &mut gir::Context, readback: gir::Buffer, capture: &Capture<'_>,
        rgba_len: usize,
    ) -> Result<Vec<u8>, GpuError> {
        let frame = capture.frame;
        let map_view = &frame.map_views[capture.view];
        let chunk = capture.chunk;
        let groups = chunk.div_ceil(CAPTURE_WORKGROUP_SIZE);
        let mut rgba = vec![0; rgba_len];
        let mut culled = CulledSprites::default();

        for (index, region) in capture.chunks.iter().enumerate() {
            let name = format!("capture chunk {index}");
            let camera = CameraPush {
                center: region.center,
                viewport: [chunk as f32; 2],
                zoom: 1.0,
                base: 0,
                focused_area_owner: [0; 2],
                placement_flash_owner: [0; 2],
                placement_flash_strength: 0.0,
            };
            culled.cull(
                map_view.sprite_instances,
                capture.sprite_base,
                capture.visible,
                &CullView::from_camera(&camera, frame),
            );

            let errors = context.stats().record_errors;
            let mut module = context.begin()?;
            for &point in capture.after {
                module.after(point);
            }

            let recorded = (|| -> gir::Result<()> {
                let sprites = module.import_buffer(
                    &self.sprites.buffer(),
                    Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
                );
                module.set_name(sprites, "capture sprites");
                let area_colors = self.area_colors.import(&mut module);
                let lights = capture.lighting.as_ref().map(|(lighting, base)| {
                    let tiles = module.import_buffer(
                        &self.lights.buffer(),
                        Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
                    );
                    module.set_name(tiles, "capture light tiles");

                    Lights {
                        tiles,
                        push: LightingPush::new(&camera, lighting, *base),
                    }
                });
                let visible = upload_frame(&mut module, BufferUsage::STORAGE, &culled.visible)?;
                module.set_name(visible, &format!("{name} visible sprite indices"));

                let scene = scene::record(
                    &mut module,
                    &self.pipelines,
                    &Scene {
                        name: &name,
                        extent: gir::Extent3D::new(chunk, chunk, 1),
                        camera,
                        sprites,
                        visible,
                        culled: &culled,
                        sheets: capture.sheets,
                        area_colors,
                        show_areas: frame.show_areas,
                        show_area_outlines: frame.show_area_outlines,
                        draws_area_outlines: frame.show_area_outlines,
                        blur_sampler: self.blur_sampler,
                        lights,
                        visibility: None,
                        node_mode: false,
                    },
                );

                let pixels = module.import_buffer(&readback, Access::HOST_READ);
                module.set_name(pixels, &format!("{name} pixels"));
                module
                    .begin_compute(&[(scene, Access::COMPUTE_SAMPLED), (pixels, Access::COMPUTE_WRITE)])
                    .with_name(&format!("{name} readback"))
                    .bind_compute_pipeline(self.pipelines.capture)
                    .bind_image(0, 0, scene)
                    .bind_buffer(0, 1, pixels)
                    .push_constants(0, &[chunk, chunk])
                    .dispatch(groups, groups, 1)
                    .end_compute();
                module.export(pixels, Access::HOST_READ, Domain::HOST);

                Ok(())
            })();
            let submitted = recorded.and_then(|()| module.submit());
            check_record_errors(context, errors, "capture");

            device.wait(submitted?.sync_point)?;

            let [width, _] = capture.size;
            let row_len = region.width as usize * 4;
            for row in 0..region.height as usize {
                let source = (row * chunk as usize * 4) as u64;
                let target = ((region.y as usize + row) * width as usize + region.x as usize) * 4;
                unsafe { readback.read(source, &mut rgba[target..target + row_len]) }?;
            }
        }

        Ok(rgba)
    }
}

fn capture_chunks(origin: [u32; 2], size: [u32; 2], chunk: u32) -> Vec<CaptureChunk> {
    let [width, height] = size;
    let [left, bottom] = origin.map(|value| value as f32);
    let half = chunk as f32 / 2.0;
    let mut chunks = Vec::new();

    for y in (0..height).step_by(chunk.max(1) as usize) {
        for x in (0..width).step_by(chunk.max(1) as usize) {
            chunks.push(CaptureChunk {
                x,
                y,
                width: chunk.min(width - x),
                height: chunk.min(height - y),
                // we go up
                center: [left + x as f32 + half, bottom + (height - y) as f32 - half],
            });
        }
    }

    chunks
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage};

    use super::*;
    use crate::shaders::CAPTURE_COMP;

    #[test]
    fn capture_compute_layout_matches_the_host() {
        let reflection = &CAPTURE_COMP.reflection;
        let mut usages = reflection
            .bindings
            .iter()
            .map(|binding| (binding.set, binding.binding, binding.descriptor_type, binding.usage))
            .collect::<Vec<_>>();
        usages.sort_unstable_by_key(|usage| (usage.0, usage.1));

        assert_eq!(
            reflection.local_size,
            [CAPTURE_WORKGROUP_SIZE, CAPTURE_WORKGROUP_SIZE, 1]
        );
        assert_eq!(reflection.push_constant_offset, 0);
        assert_eq!(reflection.push_constant_size as usize, size_of::<[u32; 2]>());
        assert_eq!(
            usages,
            [
                (0, 0, DescriptorType::SAMPLED_IMAGE, DescriptorUsage::SAMPLED),
                (0, 1, DescriptorType::STORAGE_BUFFER, DescriptorUsage::READ_WRITE),
            ]
        );
    }

    #[test]
    fn capture_chunks_cover_the_map_from_the_top_row_down() {
        let chunks = capture_chunks([0, 0], [8160, 8160], 2048);

        assert_eq!(chunks.len(), 16);
        assert_eq!(
            chunks[0],
            CaptureChunk {
                x: 0,
                y: 0,
                width: 2048,
                height: 2048,
                center: [1024.0, 7136.0],
            }
        );
        assert_eq!(
            chunks[15],
            CaptureChunk {
                x: 6144,
                y: 6144,
                width: 2016,
                height: 2016,
                center: [7168.0, 992.0],
            }
        );
    }

    #[test]
    fn capture_chunks_offset_their_centers_by_the_region_origin() {
        assert_eq!(
            capture_chunks([64, 32], [96, 64], 64),
            [
                CaptureChunk {
                    x: 0,
                    y: 0,
                    width: 64,
                    height: 64,
                    center: [96.0, 64.0],
                },
                CaptureChunk {
                    x: 64,
                    y: 0,
                    width: 32,
                    height: 64,
                    center: [160.0, 64.0],
                },
            ]
        );
    }

    #[test]
    fn capture_chunks_crop_a_map_smaller_than_one_chunk() {
        assert_eq!(
            capture_chunks([0, 0], [100, 70], 100),
            [CaptureChunk {
                x: 0,
                y: 0,
                width: 100,
                height: 70,
                center: [50.0, 20.0],
            }]
        );
    }
}
