use ash::vk;
use dear_imgui_rs::render::{DrawCmd, DrawData, DrawVert};
use gir::{Access, BlendPreset, BufferUsage, DynamicState, IndexType, Rect2DSpec};

use super::{ImGuiPass, map_view_texture_index, sprite_texture_index};
use crate::{error::GpuError, sheets::SheetCache};

pub(crate) struct DrawList {
    vertices: Vec<DrawVertex>,
    indices: Vec<u16>,
    draws: Vec<MeshDraw>,
    push: PushConstants,
}

#[derive(Clone, Copy)]
struct MeshDraw {
    clip: vk::Rect2D,
    source: Source,
    sampler: vk::Sampler,
    index_offset: u32,
    index_count: u32,
    vertex_offset: i32,
}

#[derive(Clone, Copy)]
enum Source {
    Owned(gir::Image, Access),
    MapView(usize),
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PushConstants {
    scale: [f32; 2],
    translate: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrawVertex {
    position: [f32; 2],
    uv: [f32; 2],
    color: u32,
}

impl ImGuiPass {
    pub(crate) fn prepare(
        &self, data: &DrawData, target: vk::Extent2D, sheets: &SheetCache,
    ) -> Result<DrawList, GpuError> {
        if data.requirements().requires_raw_callback_support() {
            return Err(GpuError::RawDrawCallback);
        }

        let display_pos = data.display_pos();
        let display_size = data.display_size();
        let scale = data.framebuffer_scale();

        let mut vertices = Vec::with_capacity(data.total_vtx_count());
        let mut indices = Vec::with_capacity(data.total_idx_count());
        let mut draws = Vec::new();
        let mut sampler = self.linear;

        for list in data.draw_lists() {
            let list_vertices = list.vtx_buffer();
            let list_indices = list.idx_buffer();
            let vertex_offset = vertices.len();

            let mut appended = false;

            for command in list.commands() {
                match command {
                    DrawCmd::SetSamplerLinear => sampler = self.linear,
                    DrawCmd::SetSamplerNearest => sampler = self.nearest,
                    DrawCmd::ResetRenderState => {},
                    DrawCmd::RawCallback(_) => return Err(GpuError::RawDrawCallback),
                    DrawCmd::Elements { count, cmd_params } => {
                        if count == 0 {
                            continue;
                        }

                        let clip = scissor(cmd_params.clip_rect, display_pos, scale, target);
                        if clip.extent.width == 0 || clip.extent.height == 0 {
                            continue;
                        }

                        let id = cmd_params.texture_id;
                        let (source, draw_sampler) = if let Some(index) = map_view_texture_index(id) {
                            (Source::MapView(index), sampler)
                        } else if let Some(index) = sprite_texture_index(id) {
                            let image = sheets.image(index).ok_or(GpuError::UnknownTexture(id.id()))?;

                            (
                                Source::Owned(image, Access::FRAGMENT_SAMPLED | Access::COMPUTE_SAMPLED),
                                self.nearest,
                            )
                        } else {
                            let image = self.textures.get(id).ok_or(GpuError::UnknownTexture(id.id()))?;

                            (Source::Owned(image, Access::FRAGMENT_SAMPLED), sampler)
                        };

                        if !appended {
                            vertices.extend_from_slice(cast_vertices(list_vertices));
                            appended = true;
                        }

                        let Some(range) = list_indices.get(cmd_params.idx_offset..) else {
                            continue;
                        };
                        let Some(range) = range.get(..count) else {
                            continue;
                        };

                        draws.push(MeshDraw {
                            clip,
                            source,
                            sampler: draw_sampler,
                            index_offset: indices.len() as u32,
                            index_count: count as u32,
                            vertex_offset: (vertex_offset + cmd_params.vtx_offset) as i32,
                        });
                        indices.extend_from_slice(range);
                    },
                }
            }
        }

        let push = PushConstants {
            scale: [
                2.0 / display_size[0].max(f32::EPSILON),
                2.0 / display_size[1].max(f32::EPSILON),
            ],
            translate: [
                -1.0 - display_pos[0] * (2.0 / display_size[0].max(f32::EPSILON)),
                -1.0 - display_pos[1] * (2.0 / display_size[1].max(f32::EPSILON)),
            ],
        };

        Ok(DrawList {
            vertices,
            indices,
            draws,
            push,
        })
    }

    pub(crate) fn record(
        &self, module: &mut gir::Module<'_>, target: gir::ValueId, list: &DrawList, map_views: &[gir::ValueId],
    ) -> gir::Result<()> {
        if list.draws.is_empty() {
            return Ok(());
        }

        let vertices = upload_frame(module, BufferUsage::VERTEX, &list.vertices)?;
        let indices = upload_frame(module, BufferUsage::INDEX, &list.indices)?;
        module.set_name(vertices, "imgui vertices");
        module.set_name(indices, "imgui indices");

        // every image a draw samples is listed, so the pass can resolve it
        let mut attachments = vec![(target, Access::COLOR_RW)];
        attachments.extend(map_views.iter().map(|&view| (view, Access::FRAGMENT_SAMPLED)));
        let mut imported: Vec<(gir::Image, gir::ValueId)> = Vec::new();
        let mut sources = Vec::with_capacity(list.draws.len());
        for draw in &list.draws {
            let value = match draw.source {
                Source::Owned(image, resting) => {
                    let value = match imported.iter().find(|(held, _)| *held == image) {
                        Some(&(_, value)) => value,
                        None => {
                            let value = module.import_image(&image, resting);
                            imported.push((image, value));
                            attachments.push((value, Access::FRAGMENT_SAMPLED));

                            value
                        },
                    };

                    Some(value)
                },
                Source::MapView(index) => map_views.get(index).copied(),
            };
            sources.push(value);
        }

        let draws = list.draws.clone();
        module
            .begin_rendering(&attachments)
            .with_name("imgui")
            .bind_graphics_pipeline(self.pipeline)
            .set_dynamic_state(DynamicState::VIEWPORT | DynamicState::SCISSOR)
            .broadcast_color_blend_preset(BlendPreset::ALPHA_BLEND)
            .push_constants(0, &list.push)
            .bind_vertex_buffer(0, vertices, 0)
            .bind_index_buffer(indices, IndexType::U16, 0)
            .record(move |recorder| {
                for (draw, source) in draws.iter().zip(&sources) {
                    let Some((view, _)) = source.and_then(|source| recorder.image(source)) else {
                        continue;
                    };

                    recorder
                        .set_scissor(
                            0,
                            &Rect2DSpec::absolute(
                                draw.clip.offset.x,
                                draw.clip.offset.y,
                                draw.clip.extent.width,
                                draw.clip.extent.height,
                            ),
                        )
                        .bind_texture(0, 0, &view, gir::Sampler::from(draw.sampler))
                        .draw_indexed(draw.index_count, 1, draw.index_offset, draw.vertex_offset, 0);
                }
            });

        Ok(())
    }
}

fn upload_frame<T: Copy>(module: &mut gir::Module<'_>, usage: BufferUsage, data: &[T]) -> gir::Result<gir::ValueId> {
    let buffer = module.frame_allocator().upload(usage, data)?;

    Ok(module.import_buffer(&buffer, Access::HOST_WRITE))
}

fn cast_vertices(vertices: &[DrawVert]) -> &[DrawVertex] {
    unsafe { std::slice::from_raw_parts(vertices.as_ptr().cast::<DrawVertex>(), vertices.len()) }
}

fn scissor(rect: [f32; 4], display_pos: [f32; 2], scale: [f32; 2], target: vk::Extent2D) -> vk::Rect2D {
    let width = target.width as f32;
    let height = target.height as f32;

    let min_x = ((rect[0] - display_pos[0]) * scale[0]).round().clamp(0.0, width) as u32;
    let min_y = ((rect[1] - display_pos[1]) * scale[1]).round().clamp(0.0, height) as u32;
    let max_x = ((rect[2] - display_pos[0]) * scale[0]).round().clamp(0.0, width) as u32;
    let max_y = ((rect[3] - display_pos[1]) * scale[1]).round().clamp(0.0, height) as u32;

    vk::Rect2D {
        offset: vk::Offset2D {
            x: min_x as i32,
            y: min_y as i32,
        },
        extent: vk::Extent2D {
            width: max_x.saturating_sub(min_x),
            height: max_y.saturating_sub(min_y),
        },
    }
}

#[cfg(test)]
mod tests {
    use gir::{DescriptorType, DescriptorUsage, ShaderStage, VertexInput};

    use super::*;
    use crate::shaders::{IMGUI_FRAG, IMGUI_VERT};

    // DrawVert is [f32; 2], [f32; 2], u32 and gir packs the reflected inputs in location order
    #[test]
    fn the_reflected_vertex_layout_matches_imgui() {
        let inputs = IMGUI_VERT.reflection.vertex_inputs;

        assert_eq!(
            inputs,
            [
                VertexInput {
                    location: 0,
                    format: gir::Format::RG32_FLOAT,
                },
                VertexInput {
                    location: 1,
                    format: gir::Format::RG32_FLOAT,
                },
                VertexInput {
                    location: 2,
                    format: gir::Format::R32_UINT,
                },
            ]
        );
        assert_eq!(size_of::<DrawVertex>(), size_of::<DrawVert>());
        assert_eq!(std::mem::offset_of!(DrawVertex, uv), 8);
        assert_eq!(std::mem::offset_of!(DrawVertex, color), 16);
        assert_eq!(size_of::<DrawVert>(), 20);
        assert!(IMGUI_FRAG.reflection.vertex_inputs.is_empty());
    }

    #[test]
    fn the_push_constant_range_covers_the_vertex_stage() {
        assert_eq!(IMGUI_VERT.reflection.push_constant_offset, 0);
        assert_eq!(
            IMGUI_VERT.reflection.push_constant_size as usize,
            size_of::<PushConstants>()
        );
        assert_eq!(IMGUI_FRAG.reflection.push_constant_size, 0);
    }

    #[test]
    fn the_fragment_shader_declares_one_texture() {
        let bindings = IMGUI_FRAG.reflection.bindings;

        assert_eq!(bindings.len(), 1);
        assert_eq!((bindings[0].set, bindings[0].binding), (0, 0));
        assert_eq!(bindings[0].descriptor_type, DescriptorType::COMBINED_IMAGE_SAMPLER);
        assert_eq!(bindings[0].count, 1);
        assert!(!bindings[0].is_variable_count);
        assert_eq!(bindings[0].stages, ShaderStage::FRAGMENT);
        assert_eq!(bindings[0].usage, DescriptorUsage::SAMPLED);
        assert!(IMGUI_VERT.reflection.bindings.is_empty());
    }

    #[test]
    fn a_clip_rect_is_taken_out_of_display_space_and_clamped() {
        let target = vk::Extent2D {
            width: 200,
            height: 100,
        };
        let clip = scissor([-20.0, 10.0, 60.0, 400.0], [10.0, 0.0], [2.0, 2.0], target);

        assert_eq!(clip.offset, vk::Offset2D { x: 0, y: 20 });
        assert_eq!(clip.extent, vk::Extent2D { width: 100, height: 80 });
    }

    #[test]
    fn a_clip_rect_outside_the_target_has_no_area() {
        let target = vk::Extent2D { width: 64, height: 64 };
        let clip = scissor([100.0, 100.0, 200.0, 200.0], [0.0, 0.0], [1.0, 1.0], target);

        assert_eq!(clip.extent.width, 0);
        assert_eq!(clip.extent.height, 0);
    }
}
