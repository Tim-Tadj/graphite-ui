use super::*;
use crate::texture::MAX_SLOTS;
use graphite_ui_view::{CpuReason, GpuContext};
use std::sync::{Arc, Mutex};

/// Why an item is not drawn this frame.
pub(super) enum Skip {
    /// Its upload would overspend the frame's budget.
    Wait,
    /// It is larger than a binding.
    TooLarge,
    Fail(CpuReason),
}

impl From<CpuReason> for Skip {
    fn from(reason: CpuReason) -> Self {
        Self::Fail(reason)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pass {
    Points,
    Meshes,
    Glyphs,
    Slices,
    Lines,
    /// A ray-march, run by the shading pass.
    March,
}

/// One draw of part of a layer: its uniform words, the buffers it reads
/// and how many points, triangles or segments it has.
pub(super) struct Draw {
    pub(super) words: Vec<u32>,
    pub(super) reads: [Option<wgpu::Buffer>; STORAGE as usize],
    pub(super) count: u32,
    pub(super) pass: Pass,
    /// The corners of one glyph's mesh, for a glyph draw.
    pub(super) corners: u32,
    /// A march's words, for the shading pass.
    pub(super) march: Vec<u32>,
    /// The colours of its ramp, if it is painted through one.
    pub(super) ramp: Option<wgpu::Buffer>,
    /// A textured surface's slots.
    pub(super) textures: Option<wgpu::BindGroup>,
    /// Its layer is see-through.
    pub(super) glass: bool,
}

pub(super) struct Pipelines {
    pub(super) view_layout: wgpu::BindGroupLayout,
    pub(super) draw_layout: wgpu::BindGroupLayout,
    pub(super) shade_layout: wgpu::BindGroupLayout,
    pub(super) downsample_layout: wgpu::BindGroupLayout,
    pub(super) slots_layout: wgpu::BindGroupLayout,
    pub(super) points: wgpu::RenderPipeline,
    pub(super) lines: wgpu::RenderPipeline,
    pub(super) meshes: wgpu::RenderPipeline,
    pub(super) glyphs: wgpu::RenderPipeline,
    pub(super) slices: wgpu::RenderPipeline,
    /// Points, lines, meshes, glyphs and slices of see-through layers, in
    /// each of `GLASS_MODES`.
    pub(super) glass: [[wgpu::RenderPipeline; 3]; 5],
    pub(super) shade: wgpu::RenderPipeline,
    pub(super) downsample: wgpu::RenderPipeline,
}

impl Pipelines {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        use wgpu::ShaderStages as Stage;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../gpu.wgsl").into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let buffer = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let uniform = buffer(wgpu::BufferBindingType::Uniform);
        let storage = buffer(wgpu::BufferBindingType::Storage { read_only: true });
        let target = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let drawing = Stage::VERTEX_FRAGMENT | Stage::COMPUTE;
        let view_layout = layout(
            "view",
            &[entry(0, Stage::VERTEX_FRAGMENT | Stage::COMPUTE, uniform)],
        );
        // A draw's words sit at its own offset, so that its bind group
        // depends on its data alone and lasts from frame to frame.
        let words = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new((DRAW_WORDS * 4) as u64),
        };
        let mut draw_entries = vec![entry(0, drawing, words)];
        draw_entries.extend((1..=STORAGE).map(|binding| entry(binding, drawing, storage)));
        draw_entries.push(entry(RAMP, drawing, storage));
        let draw_layout = layout("draw", &draw_entries);
        let mut shade_entries: Vec<_> = MARCH_GRIDS
            .iter()
            .map(|&binding| entry(binding, Stage::FRAGMENT, storage))
            .collect();
        shade_entries.extend([
            entry(
                7,
                Stage::FRAGMENT,
                target(wgpu::TextureSampleType::Float { filterable: false }),
            ),
            entry(8, Stage::FRAGMENT, target(wgpu::TextureSampleType::Uint)),
            entry(9, Stage::FRAGMENT, storage),
            entry(10, Stage::FRAGMENT, storage),
            entry(
                11,
                Stage::FRAGMENT,
                target(wgpu::TextureSampleType::Float { filterable: false }),
            ),
            entry(
                12,
                Stage::FRAGMENT,
                target(wgpu::TextureSampleType::Float { filterable: false }),
            ),
        ]);
        let shade_layout = layout("shade", &shade_entries);
        let downsample_layout = layout("downsample", &shade_entries[MARCH_GRIDS.len()..][..2]);
        let mut slot_entries = vec![entry(0, Stage::VERTEX_FRAGMENT, uniform)];
        for (first, sample_type) in [
            (1, wgpu::TextureSampleType::Uint),
            (
                1 + MAX_SLOTS as u32,
                wgpu::TextureSampleType::Float { filterable: false },
            ),
        ] {
            let slots = first..first + MAX_SLOTS as u32;
            slot_entries.extend(slots.map(|at| entry(at, Stage::FRAGMENT, target(sample_type))));
        }
        let slots_layout = layout("texture slots", &slot_entries);
        let geometry = [Some(COLOR.into()), Some(PICK.into())];
        let depth = wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let pipeline_layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let pipeline = |label,
                        groups: &[Option<&wgpu::BindGroupLayout>],
                        targets: &[Option<wgpu::ColorTargetState>],
                        depth: Option<wgpu::DepthStencilState>,
                        mode: f64| {
            let groups = [&[Some(&view_layout)], groups].concat();
            let layout = pipeline_layout(label, &groups);
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(&format!("{label}_vertex")),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(&format!("{label}_fragment")),
                    targets,
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("MODE", mode)],
                        ..Default::default()
                    },
                }),
                primitive: Default::default(),
                depth_stencil: depth,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let draw = [Some(&draw_layout)];
        let textured = [Some(&draw_layout), None, Some(&slots_layout)];
        let kinds: [(&str, &[Option<&wgpu::BindGroupLayout>]); 5] = [
            ("point", &draw),
            ("line", &draw),
            ("mesh", &textured),
            ("glyph", &draw),
            ("slice", &draw),
        ];
        let [points, lines, meshes, glyphs, slices] = kinds
            .map(|(label, groups)| pipeline(label, groups, &geometry, Some(depth.clone()), 0.));
        // Weighted colours add up and what shows through multiplies, both
        // behind the opaque depth without writing it; picks then take the
        // nearest see-through fragment.
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let through = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::OneMinusSrc,
            operation: wgpu::BlendOperation::Add,
        };
        let blended = |format, part: wgpu::BlendComponent| wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState {
                color: part,
                alpha: part,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let masked = |format| wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::empty(),
        };
        let behind = wgpu::DepthStencilState {
            depth_write_enabled: Some(false),
            ..depth.clone()
        };
        let modes = [
            [Some(blended(ACCUM, add)), Some(masked(PICK))],
            [Some(blended(REVEAL, through)), Some(masked(PICK))],
            [Some(masked(COLOR)), Some(PICK.into())],
        ];
        let glass = kinds.map(|(label, groups)| {
            std::array::from_fn(|at| {
                let depth = if at < 2 {
                    behind.clone()
                } else {
                    depth.clone()
                };
                pipeline(label, groups, &modes[at], Some(depth), GLASS_MODES[at])
            })
        });
        let shade = pipeline(
            "shade",
            &[Some(&shade_layout)],
            &[Some(OUT.into())],
            None,
            0.,
        );
        let downsample = pipeline(
            "downsample",
            &[Some(&downsample_layout)],
            &[Some(OUT.into()), Some(PICK.into())],
            None,
            0.,
        );
        Self {
            view_layout,
            draw_layout,
            shade_layout,
            downsample_layout,
            slots_layout,
            points,
            lines,
            meshes,
            glyphs,
            slices,
            glass,
            shade,
            downsample,
        }
    }
}

/// What the viewport keeps on a shared device: pipelines, uploads and pools.
pub(super) struct Kit {
    pub(super) pipelines: Pipelines,
    pub(super) empty: wgpu::Buffer,
    /// Views bound to unused texture slots, of each kind.
    pub(super) blank: (wgpu::TextureView, wgpu::TextureView),
    /// The slots of a surface without textures.
    pub(super) no_textures: wgpu::BindGroup,
    pub(super) uploads: Mutex<Uploads>,
    pub(super) picks: Mutex<Vec<wgpu::Texture>>,
    /// The bytes a storage binding may span.
    pub(super) binding: usize,
    pub(super) draw_stride: usize,
    pub(super) max_side: u32,
}

impl Kit {
    /// The kit on `gpu`, or why the device cannot draw the viewport.
    pub(super) fn on(gpu: &GpuContext) -> Result<Arc<Self>, CpuReason> {
        let made = gpu.slot(|gpu| Self::new(gpu).map(Arc::new));
        made.as_ref().clone()
    }

    pub(super) fn new(gpu: &GpuContext) -> Result<Self, CpuReason> {
        let needed = wgpu::DownlevelFlags::VERTEX_STORAGE | wgpu::DownlevelFlags::COMPUTE_SHADERS;
        let limits = &gpu.limits;
        if !gpu.downlevel.contains(needed)
            || limits.max_storage_buffers_per_shader_stage < STORAGE + 1
        {
            log::warn!("the GPU cannot read enough storage buffers or run compute shaders");
            return Err(CpuReason::DeviceFailed);
        }
        let device = &gpu.device;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipelines = Pipelines::new(device);
        if let Some(error) = pollster::block_on(scope.pop()) {
            log::warn!("3D viewport GPU pipelines failed: {error}");
            return Err(CpuReason::DeviceFailed);
        }
        let empty = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("empty"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let align = limits.min_uniform_buffer_offset_alignment as usize;
        let blank = [TEXELS, VALUES].map(|format| {
            let usage = wgpu::TextureUsages::TEXTURE_BINDING;
            texture(device, "blank", (1, 1), format, usage).create_view(&Default::default())
        });
        let none = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("no texture slots"),
            size: (SLOTS_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: none.as_entire_binding(),
        }];
        entries.extend((0..2 * MAX_SLOTS).map(|at| wgpu::BindGroupEntry {
            binding: 1 + at as u32,
            resource: wgpu::BindingResource::TextureView(&blank[at / MAX_SLOTS]),
        }));
        let no_textures = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("no texture slots"),
            layout: &pipelines.slots_layout,
            entries: &entries,
        });
        let [texels, values] = blank;
        Ok(Self {
            pipelines,
            empty,
            blank: (texels, values),
            no_textures,
            uploads: Mutex::default(),
            picks: Mutex::default(),
            binding: limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size) as usize,
            draw_stride: (DRAW_WORDS * 4).next_multiple_of(align),
            max_side: limits.max_texture_dimension_2d,
        })
    }

    /// The target size for a frame: rounded up so that resizing by a few
    /// pixels keeps the textures it has.
    pub(super) fn bucket(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let grow = |side: u32| side.next_multiple_of(BUCKET).min(self.max_side).max(side);
        (grow(width), grow(height))
    }

    pub(super) fn pick_texture(&self, gpu: &GpuContext, size: (u32, u32)) -> wgpu::Texture {
        let mut pool = lock(&self.picks);
        while let Some(texture) = pool.pop() {
            if (texture.width(), texture.height()) == size {
                return texture;
            }
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        texture(&gpu.device, "picks", size, PICK, usage)
    }

    pub(super) fn keep_picks(&self, texture: wgpu::Texture) {
        let mut pool = lock(&self.picks);
        if pool.len() < POOL {
            pool.push(texture);
        }
    }
}
