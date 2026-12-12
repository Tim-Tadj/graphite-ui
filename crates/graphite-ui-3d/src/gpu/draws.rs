use super::*;
use crate::camera::Projector;
use crate::glyph::{GlyphDraw, GlyphShape, local_eye, template_floats};
use crate::lines::CHUNK_SEGMENTS;
use crate::plan::{Coloring, DrawItem, DrawList, LineDraw};
use crate::render::{FrameView, RenderRequest, item_cuts};
use crate::scene::{CHUNK_TRIANGLES, Shading};
use crate::section::LocalCuts;
use crate::software::{Dome, Paint, Splat, Values, normal_axes};
use crate::source::Geometry;
use crate::texture::{Levels, MAX_SLOTS, TextureDraw};
use crate::volume::{
    LevelView, March, Volume, VolumeData, VolumeDraw, VolumeMode, occupied, offsets_of,
};
use graphite_ui_view::{Cause, CpuReason, Degraded, GpuContext, Quality};
use std::borrow::Cow;

pub(super) fn floats<T: bytemuck::Pod>(data: &[T]) -> Cow<'_, [u8]> {
    Cow::Borrowed(bytemuck::cast_slice(data))
}

/// Words of one texture slot: its UV rows, then flags, size and opacity,
/// then the ramp's low end and scale, then its table.
pub(super) const SLOT_WORDS: usize = 12 + 4 + 4 + 256;
pub(super) const SLOTS_WORDS: usize = 4 + SLOT_WORDS * MAX_SLOTS;

/// The bind group of a surface's textures, or none when it has none.
pub(super) fn slot_group(
    up: &mut Uploader,
    kit: &Kit,
    slots: &[TextureDraw],
) -> Result<Option<wgpu::BindGroup>, Skip> {
    if slots.is_empty() {
        return Ok(None);
    }
    let mut words = vec![0_u32; SLOTS_WORDS];
    words[0] = slots.len() as u32;
    let mut views = Vec::new();
    for (slot, at) in slots.iter().zip((4..).step_by(SLOT_WORDS)) {
        let made = up.texture(kit, &slot.texture)?;
        let pyramid = slot.texture.pyramid();
        let float = matches!(pyramid.levels, Levels::Float(_));
        let rows = slot.u.iter().chain(&slot.v).map(|c| c.to_bits());
        words.splice(at..at + 12, rows);
        let [width, height] = pyramid.sizes[0];
        words[at + 12..at + 16].copy_from_slice(&[
            u32::from(slot.wrap) | u32::from(float) << 1 | (pyramid.sizes.len() as u32) << 2,
            width,
            height,
            slot.opacity.to_bits(),
        ]);
        words[at + 16] = slot.low.to_bits();
        words[at + 17] = slot.scale.to_bits();
        let ramp = slot.table.iter().map(|&rgb| pack(rgb));
        let table = &mut words[at + 20..at + SLOT_WORDS];
        table
            .iter_mut()
            .zip(ramp)
            .for_each(|(word, color)| *word = color);
        views.push((made.create_view(&Default::default()), float));
    }
    let device = &up.gpu.device;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("texture slots"),
        size: (SLOTS_WORDS * 4) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    up.gpu
        .queue
        .write_buffer(&buffer, 0, bytemuck::cast_slice(&words));
    let kit_views = &kit.blank;
    let view = |at: usize, float: bool| match views.get(at) {
        Some((view, is_float)) if *is_float == float => view,
        _ if float => &kit_views.1,
        _ => &kit_views.0,
    };
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: buffer.as_entire_binding(),
    }];
    for at in 0..MAX_SLOTS {
        for float in [false, true] {
            entries.push(wgpu::BindGroupEntry {
                binding: 1 + at as u32 + if float { MAX_SLOTS as u32 } else { 0 },
                resource: wgpu::BindingResource::TextureView(view(at, float)),
            });
        }
    }
    Ok(Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("texture slots"),
        layout: &kit.pipelines.slots_layout,
        entries: &entries,
    })))
}

/// What a draw is cut and styled with, beyond its paint.
pub(super) struct Extras<'a> {
    pub(super) cuts: &'a LocalCuts,
    pub(super) line: &'a LineDraw,
    pub(super) eye: glam::Vec4,
    pub(super) glyph: &'a GlyphDraw,
    /// The grid's points a side and spacing, and how its values are
    /// stored, as `grid_point` unpacks them.
    pub(super) grid: ([usize; 3], glam::Vec3, Stored),
}

/// The uniform words of one draw: ids, paint, placement, lighting, cuts and
/// line style.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_words(
    [id_base, first, stride]: [u32; 3],
    size: f32,
    paint: &Paint,
    projector: &Projector,
    axes: [glam::Vec3; 3],
    shading: u32,
    opacity: f32,
    extras: &Extras,
) -> Vec<u32> {
    let (kind, flat, low, scale, row, shift) = match paint {
        Paint::Flat(color) => (PAINT_FLAT, pack_bgr(*color), 0., 0., glam::Vec3::ZERO, 0.),
        Paint::Each(_) => (PAINT_EACH, 0, 0., 0., glam::Vec3::ZERO, 0.),
        Paint::Ramp {
            values, low, scale, ..
        } => match values {
            Values::Height { row, shift, .. } => (PAINT_HEIGHT, 0, *low, *scale, *row, *shift),
            Values::Field(_) | Values::Magnitude(_) => {
                (paint_kind(paint), 0, *low, *scale, glam::Vec3::ZERO, 0.)
            }
        },
    };
    let vector = |v: glam::Vec3, last: u32| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits(), last];
    let mut words = vec![
        id_base,
        first,
        stride,
        kind,
        size.to_bits(),
        flat,
        f32::to_bits(low),
        f32::to_bits(scale),
    ];
    let p = projector;
    words.extend(vector(p.right, p.shift.x.to_bits()));
    words.extend(vector(p.up, p.shift.y.to_bits()));
    words.extend(vector(p.forward, p.shift.z.to_bits()));
    words.extend(vector(axes[0], shading));
    words.extend(vector(axes[1], f32::to_bits(shift)));
    words.extend(vector(axes[2], opacity.to_bits()));
    words.extend(vector(row, 0));
    let (cuts, line) = (extras.cuts, extras.line);
    words.extend(
        cuts.planes
            .iter()
            .flat_map(|plane| plane.to_array().map(f32::to_bits)),
    );
    let flags = u32::from(line.world_width)
        | u32::from(line.world_dashes) << 1
        | u32::from(line.arrows[0]) << 2
        | u32::from(line.arrows[1]) << 3
        | u32::from(line.dashes.iter().any(|length| *length > 0.)) << 4;
    words.extend([
        cuts.count as u32,
        cuts.outside,
        flags,
        line.arrow_length.to_bits(),
    ]);
    words.extend(line.dashes.map(f32::to_bits));
    words.extend(extras.eye.to_array().map(f32::to_bits));
    let glyph = extras.glyph;
    let shape = match glyph.shape {
        GlyphShape::Arrow => 0,
        GlyphShape::Cone => 1,
        GlyphShape::LineArrow => 2,
        GlyphShape::Sphere => 3,
    };
    let flags = u32::from(glyph.world) | shape << 1;
    words.extend([glyph.scale, glyph.min, glyph.max].map(f32::to_bits));
    words.push(flags);
    let (dims, spacing, stored) = extras.grid;
    words.extend(dims.map(|n| n as u32));
    words.push(stored.format);
    words.extend(vector(spacing, stored.no_data.to_bits()));
    debug_assert_eq!(words.len(), DRAW_WORDS);
    words
}

pub(super) fn paint_kind(paint: &Paint) -> u32 {
    match paint {
        Paint::Each(_) => PAINT_EACH,
        Paint::Ramp {
            values: Values::Field(_),
            ..
        } => PAINT_FIELD,
        Paint::Ramp {
            values: Values::Magnitude(_),
            ..
        } => PAINT_MAGNITUDE,
        _ => PAINT_FLAT,
    }
}

/// The draws of a frame, and how many items wait for their upload.
pub(super) fn draws(
    uploader: &mut Uploader,
    kit: &Kit,
    list: &DrawList,
    view: &FrameView,
    quality: &mut Quality,
) -> Result<(Vec<Draw>, usize), CpuReason> {
    let (mut draws, mut waiting, mut marches) = (Vec::new(), 0, 0);
    for (item, span) in list.items.iter().zip(&list.spans) {
        if let Geometry::Volume(volume) = &item.geometry
            && gpu_level(volume, &item.style.volume, kit) != item.style.volume.level
        {
            quality.push(item.name.to_string(), Degraded::Reduced, Cause::GpuLimit);
        }
        uploader.begin(item);
        let drawn = item_draws(uploader, kit, list, item, span.base, view);
        let ramp = drawn.and_then(|more| Ok((more, ramp_of(uploader, item)?)));
        match ramp {
            Ok((more, ramp)) => {
                for draw in more {
                    if draw.pass == Pass::March && marches == MARCH_GRIDS.len() {
                        quality.push(item.name.to_string(), Degraded::Reduced, Cause::GpuLimit);
                        continue;
                    }
                    marches += usize::from(draw.pass == Pass::March);
                    draws.push(Draw {
                        glass: item.pass == crate::plan::Pass::Transparent,
                        ramp: ramp.clone(),
                        ..draw
                    });
                }
            }
            Err(Skip::Wait) => waiting += 1,
            Err(Skip::TooLarge) => {
                quality.push(
                    item.name.to_string(),
                    Degraded::Unsupported,
                    Cause::GpuLimit,
                );
            }
            Err(Skip::Fail(reason)) => return Err(reason),
        }
    }
    Ok((draws, waiting))
}

/// How a volume level's values sit in their buffer: the `format` word
/// `grid_point` unpacks them by, and the no-data value it flags.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Stored {
    pub(super) format: u32,
    pub(super) no_data: f32,
}

impl Stored {
    pub(super) fn of(volume: &Volume, at: usize) -> Self {
        let first = volume.levels()[at].values.is_none();
        let format = match volume.data() {
            VolumeData::U8(_) if first => 1,
            VolumeData::U16(_) if first => 2,
            _ => 0,
        };
        match volume.no_data().filter(|_| first) {
            Some(no_data) => Self {
                format: format | 4,
                no_data,
            },
            None => Self {
                format,
                no_data: 0.,
            },
        }
    }
}

/// Level `at` of a volume on the GPU: the first in its own type, four `u8`
/// or two `u16` to a word, coarser ones as `f32`.
pub(super) fn grid_values(
    up: &mut Uploader,
    volume: &Volume,
    at: usize,
) -> Result<Option<wgpu::Buffer>, Skip> {
    fn words(bytes: &[u8]) -> Cow<'_, [u8]> {
        if bytes.len().is_multiple_of(4) {
            return Cow::Borrowed(bytes);
        }
        let mut padded = bytes.to_vec();
        padded.resize(bytes.len().next_multiple_of(4), 0);
        Cow::Owned(padded)
    }
    let buffers = match (&volume.levels()[at].values, volume.data()) {
        (Some(values), _) => up.get(values, 4, values.len(), || floats(values))?,
        (None, VolumeData::F32(values)) => up.get(values, 4, values.len(), || floats(values))?,
        (None, VolumeData::U16(values)) => {
            let whole = values.len().next_multiple_of(2);
            up.get(values, 2, whole, || words(bytemuck::cast_slice(values)))?
        }
        (None, VolumeData::U8(values)) => {
            let whole = values.len().next_multiple_of(4);
            up.get(values, 1, whole, || words(values))?
        }
    };
    Ok(buffers.into_iter().next())
}

/// The buffer of an item's ramp, packed as `channels` reads it: one for
/// all items sharing a table, as the planner shares them.
pub(super) fn ramp_of(up: &mut Uploader, item: &DrawItem) -> Result<Option<wgpu::Buffer>, Skip> {
    let table = match &item.style.color {
        Coloring::Height { table, .. }
        | Coloring::Attribute { table, .. }
        | Coloring::Magnitude { table, .. } => table,
        _ => return Ok(None),
    };
    let buffers = up.get(table, 4, table.len(), || packed(table))?;
    Ok(buffers.into_iter().next())
}

/// The level of a volume a draw reads: the one planned, or the finest
/// coarser one that fits a binding.
pub(super) fn gpu_level(volume: &Volume, draw: &VolumeDraw, kit: &Kit) -> usize {
    let fits = volume.level_within(kit.binding);
    draw.level.max(fits)
}

/// The words the shading pass marches a volume with: counts, the grid and
/// its bricks, the step, the camera-to-offsets transform, the cuts, then
/// the colour and opacity of each ramp step and the bricks to visit.
pub(super) fn march_words(
    march: &March,
    item: &DrawItem,
    projector: &Projector,
    cuts: &LocalCuts,
    stored: Stored,
) -> Vec<u32> {
    let (inverse, shift) = offsets_of(projector);
    let level = &march.level;
    let extent = level.spacing * glam::Vec3::from(level.dims.map(|n| (n - 1) as f32));
    let bits = |v: glam::Vec3, last: u32| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits(), last];
    let mut words = vec![
        1,
        item.style.volume.factor.max(1),
        march.table.len() as u32,
        cuts.count as u32,
    ];
    words.extend(level.dims.map(|n| n as u32));
    words.push(stored.format);
    words.extend(march.bricks.map(|n| n as u32));
    words.push(cuts.outside);
    words.extend(bits(level.spacing, march.step.to_bits()));
    words.extend(bits(extent, march.unit.to_bits()));
    words.extend(bits(inverse.x_axis, march.low.to_bits()));
    words.extend(bits(inverse.y_axis, march.scale.to_bits()));
    words.extend(bits(inverse.z_axis, stored.no_data.to_bits()));
    words.extend(bits(shift, 0));
    words.extend(
        cuts.planes
            .iter()
            .flat_map(|plane| plane.to_array().map(f32::to_bits)),
    );
    debug_assert_eq!(words.len(), MARCH_HEAD);
    words.extend(march.table.iter().flatten().map(|v| v.to_bits()));
    words.extend(march.occupied);
    words
}

/// The draws of one item, in parts that fit a binding.
pub(super) fn item_draws(
    up: &mut Uploader,
    kit: &Kit,
    list: &DrawList,
    item: &DrawItem,
    base: u32,
    view: &FrameView,
) -> Result<Vec<Draw>, Skip> {
    let basis = list.view.camera.basis();
    let projector = view.placed(item);
    let paint = Paint::of(item, view.eye_z);
    let kind = paint_kind(&paint);
    let cuts = item_cuts(list, item);
    let extras = Extras {
        cuts: &cuts,
        line: &item.style.line,
        eye: local_eye(item.eye_relative, basis[2], projector.perspective),
        glyph: &item.style.glyph,
        grid: match &item.geometry {
            Geometry::Volume(volume) => {
                let at = gpu_level(volume, &item.style.volume, kit);
                let (level, _) = LevelView::at(volume, at);
                (level.dims, level.spacing, Stored::of(volume, at))
            }
            _ => ([0; 3], glam::Vec3::ZERO, Stored::default()),
        },
    };
    let placed = |ids: [u32; 3], size: f32, axes: [glam::Vec3; 3], shading: u32| {
        let opacity = item.style.opacity;
        draw_words(
            ids, size, &paint, &projector, axes, shading, opacity, &extras,
        )
    };
    let words = |start: usize, size: f32, axes: [glam::Vec3; 3], shading: u32| {
        placed([base + start as u32, 0, 1], size, axes, shading)
    };
    let flat = [glam::Vec3::ZERO; 3];
    let first = |buffers: &Option<Vec<wgpu::Buffer>>, part: usize| {
        buffers.as_ref().and_then(|b| b.get(part).cloned())
    };
    let field_index = match &item.style.color {
        Coloring::Attribute { index, .. } if kind == PAINT_FIELD => Some(*index),
        _ => None,
    };
    Ok(match &item.geometry {
        Geometry::Points(cloud) => {
            let chunk = &cloud.chunks()[item.chunk];
            let whole = chunk.len().max(1);
            let positions = chunk.shared_positions();
            let places = up.get(positions, 12, whole, || floats(positions))?;
            let colors = chunk.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, whole, || packed(c)))
                .transpose()?;
            let field = field_index.and_then(|index| chunk.shared_values(index));
            let field = field
                .map(|v| up.get(v, 4, whole, || floats(v)))
                .transpose()?;
            vec![Draw {
                words: words(0, Splat::new(item.style.size).reach, flat, 0),
                reads: [
                    places.first().cloned(),
                    first(&colors, 0),
                    first(&field, 0),
                    None,
                    None,
                    None,
                ],
                count: item.count as u32,
                pass: Pass::Points,
                textures: None,
                glass: false,
                corners: 0,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Lines(lines) => {
            // Parts hold whole chunks, so a chunk is one draw.
            let segments = lines.shared_segments();
            let items = (kit.binding / 24 / CHUNK_SEGMENTS).max(1) * CHUNK_SEGMENTS;
            let places = up.get(segments, 24, items, || floats(segments))?;
            let marks = lines.shared_marks();
            let marks = up.get(marks, 8, items, || floats(marks))?;
            let colors = lines.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, items, || packed(c)))
                .transpose()?;
            let start = item.chunk * CHUNK_SEGMENTS;
            let (part, first_index) = (start / items, (start % items) as u32);
            let size = if item.style.line.world_width {
                item.style.size
            } else {
                Splat::new(item.style.size).reach
            };
            vec![Draw {
                words: placed([base, first_index, 1], size, flat, 0),
                reads: [
                    places.get(part).cloned(),
                    first(&colors, part),
                    None,
                    marks.get(part).cloned(),
                    None,
                    None,
                ],
                count: item.count as u32,
                pass: Pass::Lines,
                textures: None,
                glass: false,
                corners: 0,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Mesh(_) | Geometry::Solid(_) => {
            let mesh = item.geometry.surface().expect("a surface");
            let vertices = mesh.shared_positions();
            if vertices.len() * 12 > kit.binding {
                return Err(Skip::TooLarge);
            }
            let whole = vertices.len().max(1);
            let places = up.get(vertices, 12, whole, || floats(vertices))?;
            let normals = mesh.shared_normals();
            let normals = up.get(normals, 12, whole, || floats(normals))?;
            let colors = mesh.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, whole, || packed(c)))
                .transpose()?;
            let field = field_index.and_then(|index| mesh.attributes().get(index));
            let field = field
                .map(|a| up.get(&a.values, 4, whole, || floats(&a.values)))
                .transpose()?;
            let textures = slot_group(up, kit, &item.style.textures)?;
            let uvs = mesh.shared_uvs().filter(|_| textures.is_some());
            let uvs = uvs
                .map(|uv| up.get(uv, 8, whole, || floats(uv)))
                .transpose()?;
            let triangles = mesh.shared_triangles();
            // Parts hold whole chunks, so a chunk is one draw.
            let per_part = (kit.binding / 12 / CHUNK_TRIANGLES).max(1) * CHUNK_TRIANGLES;
            let indices = up.get(triangles, 12, per_part, || floats(triangles))?;
            let shading = match item.style.shading {
                Shading::Flat => 0,
                Shading::Smooth => 1,
                Shading::Unlit => 2,
            };
            let axes = normal_axes(item.eye_relative, basis);
            let start = item.chunk * CHUNK_TRIANGLES;
            let (part, first_index) = (start / per_part, (start % per_part) as u32);
            vec![Draw {
                words: placed([base, first_index, 1], 0., axes, shading),
                reads: [
                    places.first().cloned(),
                    first(&colors, 0),
                    first(&field, 0),
                    indices.get(part).cloned(),
                    normals.first().cloned(),
                    uvs.and_then(|uvs| uvs.first().cloned()),
                ],
                count: item.count as u32,
                pass: Pass::Meshes,
                textures,
                glass: false,
                corners: 0,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Glyphs(set) => {
            let chunk = &set.points().chunks()[item.chunk];
            let whole = chunk.len().max(1);
            let positions = chunk.shared_positions();
            let places = up.get(positions, 12, whole, || floats(positions))?;
            let Some(vectors) = chunk.shared_vectors() else {
                return Ok(Vec::new());
            };
            let vectors = up.get(vectors, 12, whole, || floats(vectors))?;
            let colors = chunk.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, whole, || packed(c)))
                .transpose()?;
            let field = field_index.and_then(|index| chunk.shared_values(index));
            let field = field
                .map(|v| up.get(v, 4, whole, || floats(v)))
                .transpose()?;
            let shape = template_floats(item.style.glyph.shape);
            let corners = up.get(shape, 32, shape.len(), || floats(shape))?;
            let shading = match item.style.shading {
                Shading::Flat => 0,
                Shading::Smooth => 1,
                Shading::Unlit => 2,
            };
            let axes = normal_axes(item.eye_relative, basis);
            vec![Draw {
                words: words(0, item.style.glyph.size, axes, shading),
                reads: [
                    places.first().cloned(),
                    first(&colors, 0),
                    first(&field, 0),
                    vectors.first().cloned(),
                    corners.first().cloned(),
                    None,
                ],
                count: item.count as u32,
                pass: Pass::Glyphs,
                textures: None,
                glass: false,
                corners: shape.len() as u32,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Volume(volume) => {
            let draw = &item.style.volume;
            let at = gpu_level(volume, draw, kit);
            let values = grid_values(up, volume, at)?;
            match draw.mode {
                VolumeMode::Slice => {
                    let polygon = &draw.polygon;
                    let places = up.get(polygon, 12, polygon.len().max(1), || floats(polygon))?;
                    vec![Draw {
                        words: words(0, 0., flat, 2),
                        reads: [places.first().cloned(), None, values, None, None, None],
                        count: polygon.len() as u32,
                        pass: Pass::Slices,
                        textures: None,
                        glass: false,
                        corners: 0,
                        march: Vec::new(),
                        ramp: None,
                    }]
                }
                VolumeMode::March => {
                    let Coloring::Attribute { table, range, .. } = &item.style.color else {
                        return Ok(Vec::new());
                    };
                    let mut draw = draw.clone();
                    if at != draw.level {
                        let (_, level) = LevelView::at(volume, at);
                        let scale =
                            (table.len() - 1) as f64 / (range[1] - range[0]).max(f64::MIN_POSITIVE);
                        draw.occupied = occupied(level, &draw.alpha, range[0], scale);
                        draw.level = at;
                    }
                    let march = March::new(volume, &draw, table, *range);
                    vec![Draw {
                        words: words(0, 0., flat, 2),
                        reads: [None, None, values, None, None, None],
                        count: 0,
                        pass: Pass::March,
                        textures: None,
                        glass: false,
                        corners: 0,
                        march: march_words(&march, item, &projector, &cuts, extras.grid.2),
                        ramp: None,
                    }]
                }
            }
        }
    })
}

/// Drops uploads whose data the application has let go. It skips a busy
/// cache, as each frame evicts before it uploads.
pub(crate) fn evict() {
    let Some(kit) = GpuContext::current().and_then(|gpu| Kit::on(&gpu).ok()) else {
        return;
    };
    if let Ok(mut uploads) = kit.uploads.try_lock() {
        uploads.trim(usize::MAX);
    }
}
/// The view uniform: the projection, the depth range, eye-dome settings
/// and the background.
pub(super) fn view_words(
    request: &RenderRequest,
    view: &FrameView,
    lit_below: u32,
    factor: u32,
) -> Vec<u32> {
    let projector = &view.projector;
    let highlight = request.settings.highlight;
    let dome = request
        .settings
        .eye_dome
        .map(|settings| Dome::new(settings, request.list.view.scale, view, lit_below));
    let [red, green, blue] = request
        .settings
        .background
        .map(|channel| f32::from(channel) / 255.);
    let alpha = if request.settings.transparent { 0. } else { 1. };
    let mut words = vec![
        projector.center.x.to_bits(),
        projector.center.y.to_bits(),
        projector.size.x.to_bits(),
        projector.size.y.to_bits(),
        projector.scale.to_bits(),
        projector.near.max(f32::MIN).to_bits(),
        view.depth_low.to_bits(),
        view.depth_span.to_bits(),
        u32::from(projector.is_perspective()),
        lit_below,
        u32::from(dome.is_some()),
        dome.as_ref().map_or(0., |dome| dome.gain).to_bits(),
        dome.as_ref()
            .and_then(|dome| dome.linear)
            .unwrap_or(0.)
            .to_bits(),
        u32::from(dome.as_ref().is_some_and(|dome| dome.linear.is_some())),
        highlight.reach(request.list.view.scale) as u32,
        request.list.selected.len() as u32,
        red.to_bits(),
        green.to_bits(),
        blue.to_bits(),
        f32::to_bits(alpha),
    ];
    let offsets = dome.as_ref().map_or([(0, 0); 8], |dome| dome.offsets);
    words.extend(offsets.iter().flat_map(|&(x, y)| [x as u32, y as u32]));
    for color in [highlight.tint, highlight.outline] {
        words.extend(color.map(|channel| (f32::from(channel) / 255.).to_bits()));
        words.push(1_f32.to_bits());
    }
    let lighting = request.settings.lighting;
    words.extend([
        factor,
        lighting.ambient.to_bits(),
        lighting.headlight.to_bits(),
    ]);
    words.resize(VIEW_WORDS, 0);
    words
}
