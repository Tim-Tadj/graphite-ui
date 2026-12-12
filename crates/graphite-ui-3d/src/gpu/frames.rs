use super::*;
use crate::camera::Projector;
use crate::plan::DrawList;
use crate::render::{
    Cancel, Frame, FrameStats, FrameView, Pending, RenderRequest, elapsed_ms, item_cuts,
    march_share,
};
use crate::section::LocalCuts;
use crate::source::Geometry;
use graphite_ui_view::{CpuReason, GpuContext, GpuFault};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// A frame's targets: all but `out` hold its samples, `fine` a side.
pub(super) struct Targets {
    pub(super) sizes: [(u32, u32); 2],
    pub(super) color: wgpu::TextureView,
    pub(super) picks: wgpu::TextureView,
    pub(super) accum: wgpu::TextureView,
    pub(super) reveal: wgpu::TextureView,
    pub(super) depth: wgpu::TextureView,
    pub(super) shaded: wgpu::TextureView,
    pub(super) out: wgpu::Texture,
    pub(super) out_view: wgpu::TextureView,
}

pub(super) fn targets<'a>(
    device: &wgpu::Device,
    slot: &'a mut Option<Targets>,
    [size, fine]: [(u32, u32); 2],
) -> &'a Targets {
    if slot
        .as_ref()
        .is_none_or(|targets| targets.sizes != [size, fine])
    {
        let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let sampled = attach | wgpu::TextureUsages::TEXTURE_BINDING;
        let color = texture(device, "colour", fine, COLOR, sampled);
        let picks = texture(device, "pick samples", fine, PICK, sampled);
        let accum = texture(device, "see-through colour", fine, ACCUM, sampled);
        let reveal = texture(device, "see-through reveal", fine, REVEAL, sampled);
        let depth = texture(device, "depth", fine, DEPTH, attach);
        let shaded = texture(device, "shaded", fine, OUT, sampled);
        let out = texture(
            device,
            "frame",
            size,
            OUT,
            attach | wgpu::TextureUsages::COPY_SRC,
        );
        *slot = Some(Targets {
            sizes: [size, fine],
            color: view(&color),
            picks: view(&picks),
            accum: view(&accum),
            reveal: view(&reveal),
            depth: view(&depth),
            shaded: view(&shaded),
            out_view: view(&out),
            out,
        });
    }
    slot.as_ref().unwrap_or_else(|| unreachable!("made above"))
}

/// A buffer of at least `bytes`, kept between frames.
pub(super) fn reserve(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    bytes: usize,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let bytes = (bytes.max(16) as u64).next_power_of_two();
    if slot.as_ref().is_none_or(|buffer| buffer.size() < bytes) {
        *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame data"),
            size: bytes,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
    }
    slot.clone()
        .unwrap_or_else(|| unreachable!("reserved above"))
}

/// One renderer's frames on the shared device.
pub(super) struct Frames {
    pub(super) gpu: Arc<GpuContext>,
    pub(super) kit: Arc<Kit>,
    pub(super) view: wgpu::Buffer,
    pub(super) view_group: wgpu::BindGroup,
    pub(super) draws: Option<wgpu::Buffer>,
    pub(super) selected: Option<wgpu::Buffer>,
    pub(super) march: Option<wgpu::Buffer>,
    pub(super) targets: Option<Targets>,
    /// Draw bind groups by what they read, made with the `draws` buffer
    /// as it was, with the frame each was last used in.
    pub(super) groups: HashMap<Reads, (wgpu::BindGroup, u64)>,
    pub(super) frame: u64,
}

/// Points that land in the frame, counted as the CPU renderer counts them
/// as it splats them; on every core while the GPU draws.
pub(super) fn landed(list: &DrawList, view: &FrameView, size: (u32, u32)) -> usize {
    let jobs: Vec<_> = list
        .items
        .iter()
        .filter_map(|item| match &item.geometry {
            Geometry::Points(cloud) => Some((
                &cloud.chunks()[item.chunk].positions()[..item.count],
                view.placed(item),
                item_cuts(list, item),
            )),
            _ => None,
        })
        .collect();
    let (width, height) = (size.0 as f32, size.1 as f32);
    let count = |(positions, projector, cuts): &(&[glam::Vec3], Projector, LocalCuts)| {
        positions
            .iter()
            .filter(|at| cuts.keeps(**at))
            .filter_map(|at| projector.project(*at))
            .filter(|p| p.x >= 0. && p.x < width && p.y >= 0. && p.y < height)
            .count()
    };
    let next = AtomicUsize::new(0);
    let worker = || {
        let mut drawn = 0;
        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            drawn += count(job);
        }
        drawn
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    if jobs.len() < 2 || workers < 2 {
        return worker();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = (1..workers.min(jobs.len()))
            .map(|_| scope.spawn(worker))
            .collect();
        worker()
            + handles
                .into_iter()
                .map(|h| h.join().unwrap_or(0))
                .sum::<usize>()
    })
}

/// What a draw's bind group binds besides its words: its reads and ramp.
pub(super) type Reads = (
    [Option<wgpu::Buffer>; STORAGE as usize],
    Option<wgpu::Buffer>,
);

/// Frames a draw bind group outlives its last use; it keeps what it reads
/// alive, so not for long.
pub(super) const GROUP_FRAMES: u64 = 8;

impl Frames {
    pub(super) fn new(gpu: Arc<GpuContext>) -> Result<Self, CpuReason> {
        let kit = Kit::on(&gpu)?;
        let device = &gpu.device;
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view"),
            size: (VIEW_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &kit.pipelines.view_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view.as_entire_binding(),
            }],
        });
        Ok(Self {
            gpu,
            kit,
            view,
            view_group,
            draws: None,
            selected: None,
            march: None,
            targets: None,
            groups: HashMap::new(),
            frame: 0,
        })
    }

    pub(super) fn encode(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        let (gpu, kit) = (self.gpu.clone(), self.kit.clone());
        if gpu.failure().is_some() || cancel.is_cancelled() {
            return None;
        }
        let started = Instant::now();
        let size = (request.width, request.height);
        let fits = |factor: &u32| size.0.max(size.1) * factor <= kit.max_side;
        let samples = request.settings.antialias.samples.side();
        let factor = (1..=samples).rev().find(fits).unwrap_or(1);
        let fine_request = request.supersampled(factor);
        let fine = (fine_request.width, fine_request.height);
        let view = FrameView::new(&fine_request);
        let list = &*fine_request.list;
        let mut quality = list.quality.clone();
        let mut uploader = Uploader::new(&gpu, &kit, request.settings.upload_bytes);
        let drawing = draws(&mut uploader, &kit, list, &view, &mut quality);
        let (upload_ms, cache_bytes) = uploader.finish(request.settings.memory_bytes);
        let (draws, waiting) = drawing.ok()?;
        let words = view_words(&fine_request, &view, list.lit_below, factor);
        let (device, pipes) = (&gpu.device, &kit.pipelines);
        gpu.queue
            .write_buffer(&self.view, 0, bytemuck::cast_slice(&words));
        let stride_words = kit.draw_stride / 4;
        let mut uniforms = vec![0_u32; draws.len() * stride_words];
        for (draw, slot) in draws.iter().zip(uniforms.chunks_mut(stride_words)) {
            slot[..DRAW_WORDS].copy_from_slice(&draw.words);
        }
        let held = self.draws.clone();
        let uniform_buffer = reserve(
            device,
            &mut self.draws,
            uniforms.len() * 4,
            wgpu::BufferUsages::UNIFORM,
        );
        if held.as_ref() != Some(&uniform_buffer) {
            self.groups.clear();
        }
        self.frame += 1;
        let frame_number = self.frame;
        gpu.queue
            .write_buffer(&uniform_buffer, 0, bytemuck::cast_slice(&uniforms));
        let slot_groups: Vec<&wgpu::BindGroup> = draws
            .iter()
            .map(|draw| draw.textures.as_ref().unwrap_or(&kit.no_textures))
            .collect();
        let uniform = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &uniform_buffer,
            offset: 0,
            size: wgpu::BufferSize::new((DRAW_WORDS * 4) as u64),
        });
        let groups: Vec<(wgpu::BindGroup, u32, u32, Pass, u32)> = draws
            .iter()
            .enumerate()
            .map(|(index, draw)| {
                let reads = (draw.reads.clone(), draw.ramp.clone());
                let (group, used) = self.groups.entry(reads).or_insert_with(|| {
                    let read = |at: usize| {
                        draw.reads[at]
                            .as_ref()
                            .unwrap_or(&kit.empty)
                            .as_entire_binding()
                    };
                    let ramp = draw.ramp.as_ref().unwrap_or(&kit.empty);
                    let entries = std::iter::once(uniform.clone())
                        .chain((0..STORAGE as usize).map(read))
                        .zip(0..)
                        .chain([(ramp.as_entire_binding(), RAMP)])
                        .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
                        .collect::<Vec<_>>();
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("draw"),
                        layout: &pipes.draw_layout,
                        entries: &entries,
                    });
                    (group, 0)
                });
                *used = frame_number;
                let offset = (index * kit.draw_stride) as u32;
                (group.clone(), offset, draw.count, draw.pass, draw.corners)
            })
            .collect();
        (self.groups).retain(|_, (_, used)| *used + GROUP_FRAMES > frame_number);
        if cancel.is_cancelled() {
            return None;
        }

        let bucket = kit.bucket(size);
        let frame = [size.0 as i32, size.1 as i32];
        let pick_texture = kit.pick_texture(&gpu, bucket);
        let pick_view = pick_texture.create_view(&Default::default());
        let row = padded_row(bucket.0 * 4);
        let tile_side = ((TILE * request.list.view.scale).ceil() as i32).max(1);
        let tile_row = padded_row(tile_side as u32 * PICK_BYTES);
        let tile_at = u64::from(row) * u64::from(bucket.1);
        let staging = gpu.staging(tile_at + u64::from(tile_row) * tile_side as u64);
        let tile = request.pointer.map(|at| {
            let centre = [at.x.floor() as i32, at.y.floor() as i32];
            region(centre, tile_side, frame)
        });
        let selected = if list.selected.is_empty() {
            kit.empty.clone()
        } else {
            let bytes: &[u8] = bytemuck::cast_slice(&list.selected);
            let buffer = reserve(
                device,
                &mut self.selected,
                bytes.len(),
                wgpu::BufferUsages::STORAGE,
            );
            gpu.queue.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let marched: Vec<&Draw> = draws.iter().filter(|d| d.pass == Pass::March).collect();
        let mut march_words = vec![marched.len() as u32];
        march_words.resize(1 + MARCH_GRIDS.len(), 0);
        for (at, draw) in marched.iter().enumerate() {
            march_words[1 + at] = march_words.len() as u32;
            march_words.extend(&draw.march);
        }
        let march = reserve(
            device,
            &mut self.march,
            march_words.len() * 4,
            wgpu::BufferUsages::STORAGE,
        );
        gpu.queue
            .write_buffer(&march, 0, bytemuck::cast_slice(&march_words));
        let grids: Vec<wgpu::Buffer> = (0..MARCH_GRIDS.len())
            .map(|at| {
                let read = marched.get(at).and_then(|draw| draw.reads[2].clone());
                read.unwrap_or_else(|| kit.empty.clone())
            })
            .collect();
        let targets = targets(device, &mut self.targets, [bucket, kit.bucket(fine)]);
        let mut shade_entries: Vec<_> = (MARCH_GRIDS.iter().zip(&grids))
            .map(|(&binding, grid)| wgpu::BindGroupEntry {
                binding,
                resource: grid.as_entire_binding(),
            })
            .collect();
        shade_entries.extend([
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&targets.color),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&targets.picks),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: selected.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: march.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&targets.accum),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(&targets.reveal),
            },
        ]);
        let shade_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shade"),
            layout: &pipes.shade_layout,
            entries: &shade_entries,
        });
        let downsample_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("downsample"),
            layout: &pipes.downsample_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&targets.shaded),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&targets.picks),
                },
            ],
        });
        let attach = |view, clear| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })
        };
        let nothing = wgpu::Color {
            r: f64::from(EMPTY),
            ..wgpu::Color::TRANSPARENT
        };
        let (width, height) = (fine.0 as f32, fine.1 as f32);
        let mut encoder = device.create_command_encoder(&Default::default());
        let glassy = draws.iter().any(|draw| draw.glass);
        // Draws each kind of the opaque or see-through draws with its pipeline.
        let record =
            |pass: &mut wgpu::RenderPass, pipelines: [&wgpu::RenderPipeline; 5], glass: bool| {
                pass.set_viewport(0., 0., width, height, 0., 1.);
                pass.set_bind_group(0, &self.view_group, &[]);
                for (pipeline, kind, corners) in [
                    (pipelines[0], Pass::Points, 6),
                    (pipelines[2], Pass::Meshes, 3),
                    (pipelines[3], Pass::Glyphs, 0),
                    (pipelines[4], Pass::Slices, 1),
                    (pipelines[1], Pass::Lines, 6),
                ] {
                    let chosen = groups.iter().zip(&slot_groups).zip(&draws);
                    let mut chosen = chosen
                        .filter(|(((.., of, _), _), draw)| *of == kind && draw.glass == glass)
                        .peekable();
                    if chosen.peek().is_none() {
                        continue;
                    }
                    pass.set_pipeline(pipeline);
                    for (((group, offset, count, _, shape), slots), _) in chosen {
                        pass.set_bind_group(1, group, &[*offset]);
                        if kind == Pass::Meshes {
                            pass.set_bind_group(3, *slots, &[]);
                        }
                        match kind {
                            Pass::Meshes => pass.draw(0..count * corners, 0..1),
                            Pass::Glyphs => pass.draw(0..*shape, 0..*count),
                            Pass::Slices => pass.draw(0..*count, 0..1),
                            _ => pass.draw(0..corners, 0..*count),
                        }
                    }
                }
            };
        let keep = |view, load| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })
        };
        let depth_ops = |load| {
            Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            })
        };
        let opaque = [
            &pipes.points,
            &pipes.lines,
            &pipes.meshes,
            &pipes.glyphs,
            &pipes.slices,
        ];
        let glass = |mode: usize| pipes.glass.each_ref().map(|modes| &modes[mode]);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("geometry"),
                color_attachments: &[
                    attach(&targets.color, wgpu::Color::TRANSPARENT),
                    attach(&targets.picks, nothing),
                ],
                depth_stencil_attachment: depth_ops(wgpu::LoadOp::Clear(0.)),
                ..Default::default()
            });
            record(&mut pass, opaque, false);
        }
        // The weighted colours are always cleared, as the shading reads them.
        for (mode, target, clear) in [
            (0, &targets.accum, wgpu::Color::TRANSPARENT),
            (1, &targets.reveal, wgpu::Color::WHITE),
        ] {
            if mode > 0 && !glassy {
                break;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("see-through"),
                color_attachments: &[
                    keep(target, wgpu::LoadOp::Clear(clear)),
                    keep(&targets.picks, wgpu::LoadOp::Load),
                ],
                depth_stencil_attachment: depth_ops(wgpu::LoadOp::Load),
                ..Default::default()
            });
            if glassy {
                record(&mut pass, glass(mode), true);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shade"),
                color_attachments: &[attach(&targets.shaded, wgpu::Color::BLACK)],
                ..Default::default()
            });
            pass.set_viewport(0., 0., width, height, 0., 1.);
            pass.set_pipeline(&pipes.shade);
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(1, &shade_group, &[]);
            pass.draw(0..3, 0..1);
        }
        if glassy {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("see-through picks"),
                color_attachments: &[
                    keep(&targets.color, wgpu::LoadOp::Load),
                    keep(&targets.picks, wgpu::LoadOp::Load),
                ],
                depth_stencil_attachment: depth_ops(wgpu::LoadOp::Load),
                ..Default::default()
            });
            record(&mut pass, glass(2), true);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("downsample"),
                color_attachments: &[
                    attach(&targets.out_view, wgpu::Color::BLACK),
                    attach(&pick_view, nothing),
                ],
                ..Default::default()
            });
            pass.set_viewport(0., 0., size.0 as f32, size.1 as f32, 0., 1.);
            pass.set_pipeline(&pipes.downsample);
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(1, &downsample_group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            targets.out.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        if let Some(area) = tile {
            copy_ids(
                &mut encoder,
                &pick_texture,
                area,
                &staging,
                tile_at,
                tile_row,
            );
        }
        let submitted = Instant::now();
        let submission = gpu.queue.submit([encoder.finish()]);
        let mapped = gpu.request_map(&staging, Some(submitted));
        let drawn = landed(list, &view, fine);

        let encoded = submitted.duration_since(started);
        let (cancel, plan, spans) = (cancel.clone(), list.stats, list.spans.clone());
        let march_share = march_share(&request.list);
        Some(Pending::new(move || {
            let busy = match gpu.await_map(submission, &mapped, FRAME_WAIT) {
                Ok(busy) => busy,
                Err(fault) => {
                    gpu.fail(fault);
                    return None;
                }
            };
            let reading = Instant::now();
            let Ok(bytes) = staging.slice(..).get_mapped_range() else {
                gpu.fail(GpuFault::Unmapped);
                return None;
            };
            let width = size.0 as usize * 4;
            let mut bgra = Vec::with_capacity(width * size.1 as usize);
            for line in bytes.chunks(row as usize).take(size.1 as usize) {
                bgra.extend_from_slice(&line[..width]);
            }
            let tile = tile.map(|area| Tile::read(&bytes[tile_at as usize..], area, tile_row));
            drop(bytes);
            staging.unmap();
            gpu.recycle_staging(staging);
            let picks = GpuPicks {
                gpu,
                kit,
                texture: Some(pick_texture),
                size: frame,
                tile_side,
                spans,
                tile: Mutex::new(tile),
            };
            if cancel.is_cancelled() {
                return None;
            }
            let draw_ms = (encoded + busy).as_secs_f32() * 1e3;
            let readback_ms = elapsed_ms(reading);
            Some(Frame {
                width: size.0,
                height: size.1,
                bgra,
                picks: Box::new(picks),
                stats: FrameStats {
                    plan,
                    drawn,
                    draw_ms,
                    upload_ms,
                    readback_ms,
                    total_ms: draw_ms + readback_ms,
                    cache_bytes,
                    waiting,
                    march_share,
                    samples: factor,
                },
                quality,
            })
        }))
    }
}
