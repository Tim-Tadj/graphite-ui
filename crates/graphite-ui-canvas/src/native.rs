//! Paints drawings, labels and outlines with GPUI's own primitives, in the
//! order they were recorded. Paths are tessellated here with 32-bit indices
//! and merged by colour and clip wherever nothing recorded since lies between.
use crate::bitmap::ImageSampling;
use crate::drawing::{Drawing, Op, Shape, is_level};
use crate::geom::{WorldRect, linear_scale};
use crate::layer::IdHasher;
use crate::paint::{Cap, Fill, HALO_MIN_PIXELS, Halo, Join, Paint, Stroke, TextStyle};
use crate::plan::{PlacedLabel, line_height, line_origin};
use crate::raster::text_origin;
use crate::render::{output_outline, stroke_width};
use crate::style::{Outline, Scale, stroke_parts};
use crate::text::{BOXES_EXTENT, GlyphRun, SystemText, TextEngine as _, boxes};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Corners, Font, Hsla, PaintQuad, Path, PathVertex,
    Pixels, Point, RenderImage, SharedString, TextAlign, TextRun, Window, point, px, quad, size,
};
use graphite_ui::theme::{self, Palette};
use lyon_tessellation::math::point as lpoint;
use lyon_tessellation::path::Path as LyonPath;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, LineCap, LineJoin,
    StrokeOptions, StrokeTessellator, StrokeVertex, VertexBuffers,
};
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

#[derive(Clone, Copy)]
pub(crate) struct Painting<'a> {
    pub to_screen: DAffine2,
    /// The view's rotation on screen.
    pub turn: f64,
    /// The canvas's top left in the window.
    pub origin: Point<Pixels>,
    pub palette: &'a Palette,
    pub opacity: f32,
    /// Dashes shorter than this many pixels draw solid.
    pub min_dash: f64,
    /// Replaces every paint, inside a symbol placed with one.
    pub recolor: Option<Paint>,
}

impl Painting<'_> {
    fn at(&self, screen: DVec2) -> Point<Pixels> {
        point(
            self.origin.x + px(screen.x as f32),
            self.origin.y + px(screen.y as f32),
        )
    }
    fn color(&self, paint: &Paint) -> Hsla {
        let paint = self.recolor.as_ref().unwrap_or(paint);
        paint.resolve(self.palette).opacity(self.opacity)
    }
    fn bounds(&self, rect: WorldRect) -> Bounds<Pixels> {
        let size_px = rect.size();
        Bounds::new(
            self.at(rect.min),
            size(px(size_px.x as f32), px(size_px.y as f32)),
        )
    }
    /// From canvas to window pixels.
    fn offset(&self) -> DVec2 {
        DVec2::new(
            f64::from(f32::from(self.origin.x)),
            f64::from(f32::from(self.origin.y)),
        )
    }
}

fn axis_aligned(t: &DAffine2) -> bool {
    t.matrix2.x_axis.y.abs() < 1e-9 && t.matrix2.y_axis.x.abs() < 1e-9
}

type MaskKey = Option<[u32; 4]>;

fn mask_key(mask: Option<Bounds<Pixels>>) -> MaskKey {
    mask.map(|b| {
        [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|v| f32::from(v).to_bits())
    })
}

fn rect_of(bounds: Bounds<Pixels>) -> WorldRect {
    let at = DVec2::new(
        f32::from(bounds.origin.x).into(),
        f32::from(bounds.origin.y).into(),
    );
    let extent = DVec2::new(
        f32::from(bounds.size.width).into(),
        f32::from(bounds.size.height).into(),
    );
    WorldRect::new(at, at + extent)
}

/// GPUI's fixed order of primitive kinds within one layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Quad,
    Path,
    Text,
    Image,
}

enum Prim {
    Quad(PaintQuad),
    /// Triangles of one colour; `more` bounds the shapes merged in after the first.
    Path {
        color: Hsla,
        path: Path<Pixels>,
        more: Vec<WorldRect>,
    },
    Text {
        label: PlacedLabel,
        color: Hsla,
        origin: Point<Pixels>,
    },
    Image(Bounds<Pixels>, Arc<RenderImage>),
}

impl Prim {
    fn kind(&self) -> Kind {
        match self {
            Self::Quad(_) => Kind::Quad,
            Self::Path { .. } => Kind::Path,
            Self::Text { .. } => Kind::Text,
            Self::Image(..) => Kind::Image,
        }
    }
}

pub(crate) struct Entry {
    prim: Prim,
    mask: Option<Bounds<Pixels>>,
    /// In window pixels, within the mask; an estimate for text.
    pub(crate) bounds: WorldRect,
}

impl Entry {
    fn pieces(&self) -> impl Iterator<Item = &WorldRect> {
        let more = match &self.prim {
            Prim::Path { more, .. } => more.as_slice(),
            _ => &[],
        };
        std::iter::once(&self.bounds).chain(more)
    }
}

/// Window pixels on a side of a cell of [`Cells`].
const CELL: f64 = 64.;
/// Cells past which a rectangle is kept once rather than in each cell.
const WIDE: i64 = 64;

fn overlap(a: &WorldRect, b: &WorldRect) -> bool {
    a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y
}

enum Span {
    Empty,
    Wide,
    Cells([i32; 4]),
}

fn span(r: &WorldRect) -> Span {
    if !(r.min.x < r.max.x && r.min.y < r.max.y) {
        return Span::Empty;
    }
    let [x0, y0] = (r.min / CELL).floor().to_array().map(|v| v as i32);
    let [x1, y1] = (r.max / CELL).floor().to_array().map(|v| v as i32);
    // Saturating: a far-off shape can span more cells than an i64 counts.
    let count =
        (i64::from(x1) - i64::from(x0) + 1).saturating_mul(i64::from(y1) - i64::from(y0) + 1);
    if count > WIDE {
        Span::Wide
    } else {
        Span::Cells([x0, y0, x1, y1])
    }
}

/// A cell of [`Cells`] as one number.
fn cell(x: i32, y: i32) -> u64 {
    (u64::from(x as u32) << 32) | u64::from(y as u32)
}

/// Rectangles, each with a value, found by the cells they cover.
#[derive(Default)]
struct Cells {
    /// Each cell's latest node and highest value.
    heads: HashMap<u64, (u32, u32), BuildHasherDefault<IdHasher>>,
    /// A rectangle, its value and the node before it in its cell.
    nodes: Vec<(WorldRect, u32, u32)>,
    wide: Vec<(WorldRect, u32)>,
}

impl Cells {
    fn mark(&mut self, r: &WorldRect, value: u32) {
        match span(r) {
            Span::Empty => {}
            Span::Wide => self.wide.push((*r, value)),
            Span::Cells([x0, y0, x1, y1]) => {
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let node = self.nodes.len() as u32;
                        let head = self.heads.entry(cell(x, y)).or_insert((u32::MAX, 0));
                        self.nodes.push((*r, value, head.0));
                        *head = (node, head.1.max(value));
                    }
                }
            }
        }
    }
    /// Whether a rectangle overlapping `r` has a value above `floor`,
    /// among those marked since there were `since` nodes.
    fn above(&self, r: &WorldRect, floor: u32, since: u32) -> bool {
        let hit = |o: &WorldRect, v: u32| v > floor && overlap(o, r);
        if self.wide.iter().any(|(o, v)| hit(o, *v)) {
            return true;
        }
        let in_cell = |&(mut node, most): &(u32, u32)| {
            if most <= floor {
                return false;
            }
            while node >= since
                && let Some((o, v, before)) = self.nodes.get(node as usize)
            {
                if hit(o, *v) {
                    return true;
                }
                node = *before;
            }
            false
        };
        match span(r) {
            Span::Empty => false,
            Span::Wide => self.nodes.iter().any(|(o, v, _)| hit(o, *v)),
            Span::Cells([x0, y0, x1, y1]) => (y0..=y1)
                .any(|y| (x0..=x1).any(|x| self.heads.get(&cell(x, y)).is_some_and(in_cell))),
        }
    }
    fn clear(&mut self) {
        self.heads.clear();
        self.nodes.clear();
        self.wide.clear();
    }
}

/// What a band paints, in order: quads, text and images as they come, and
/// paths merged per colour and clip into the latest path of theirs that no
/// primitive since overlaps, so op order holds where anything overlaps.
#[derive(Default)]
pub(crate) struct Batch {
    fill: FillTessellator,
    stroke: StrokeTessellator,
    buffers: VertexBuffers<DVec2, u32>,
    pub(crate) entries: Vec<Entry>,
    /// The latest path entry of each colour and clip, and how many nodes
    /// `cells` had when it came.
    slots: HashMap<([u32; 4], MaskKey), (usize, u32)>,
    /// What each entry covers, by its index; a merged shape by its path's.
    cells: Cells,
    /// Images painted, by id, so the view can drop them from GPUI's atlas
    /// once they are no longer shown.
    pub images: Vec<(u64, Arc<RenderImage>)>,
}

impl Batch {
    pub fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, prim: Prim, mask: Option<Bounds<Pixels>>, bounds: WorldRect) {
        let bounds = mask.map_or(bounds, |m| bounds.intersect(rect_of(m)));
        self.cells.mark(&bounds, self.entries.len() as u32);
        self.entries.push(Entry { prim, mask, bounds });
    }

    fn quad(&mut self, quad: PaintQuad, mask: Option<Bounds<Pixels>>) {
        let bounds = rect_of(quad.bounds);
        self.push(Prim::Quad(quad), mask, bounds);
    }

    pub fn image(
        &mut self,
        place: Bounds<Pixels>,
        image: Arc<RenderImage>,
        mask: Option<Bounds<Pixels>>,
    ) {
        self.push(Prim::Image(place, image), mask, rect_of(place));
    }

    /// A line of text, its box as [`level_label`] estimates it and padded
    /// for ink past the line box, such as accents and descenders.
    fn text(
        &mut self,
        label: PlacedLabel,
        color: Hsla,
        origin: Point<Pixels>,
        mask: Option<Bounds<Pixels>>,
    ) {
        let at = DVec2::new(f32::from(origin.x).into(), f32::from(origin.y).into());
        let width = label.size * label.text.chars().count() as f64;
        let top = at + label.origin;
        let pad = DVec2::splat(label.size * 0.25);
        let bounds = WorldRect::new(top - pad, top + DVec2::new(width, label.line_height) + pad);
        self.push(
            Prim::Text {
                label,
                color,
                origin,
            },
            mask,
            bounds,
        );
    }

    pub(crate) fn polyline(points: &[DVec2], closed: bool) -> LyonPath {
        let mut builder = LyonPath::builder();
        let mut points = points.iter().map(|p| lpoint(p.x as f32, p.y as f32));
        if let Some(first) = points.next() {
            builder.begin(first);
            for p in points {
                builder.line_to(p);
            }
            builder.end(closed);
        }
        builder.build()
    }

    fn fill(
        &mut self,
        outline: &[(Vec<DVec2>, bool)],
        even_odd: bool,
        color: Hsla,
        mask: Option<Bounds<Pixels>>,
    ) {
        if fill_triangles(&mut self.fill, outline, even_odd, &mut self.buffers) {
            self.flush_buffers(color, mask);
        }
    }

    /// A mesh's outlines stroked as a halo, placed by `place`.
    fn halo(
        &mut self,
        mesh: &Mesh,
        place: &DAffine2,
        (stroke, width, color): (Stroke, f64, Hsla),
        mask: Option<Bounds<Pixels>>,
    ) {
        // Under a similarity the stroke keeps its width all round, so it is
        // stroked once in the mesh's units and only placed after.
        let (x, y) = (place.matrix2.x_axis, place.matrix2.y_axis);
        let scale = x.length();
        let similar =
            (scale - y.length()).abs() <= 1e-9 * scale && x.dot(y).abs() <= 1e-9 * scale * scale;
        if similar && let Some(halo) = mesh.halo(&stroke, width / scale) {
            self.mesh(&halo, place, color, mask);
            return;
        }
        let outline: Outline = (mesh.outline.iter())
            .map(|(points, closed)| {
                (
                    points.iter().map(|p| place.transform_point2(*p)).collect(),
                    *closed,
                )
            })
            .collect();
        self.stroke(&outline, &stroke, width, color, mask);
    }

    /// Triangles kept in their own coordinates, placed by `place`.
    fn mesh(&mut self, mesh: &Mesh, place: &DAffine2, color: Hsla, mask: Option<Bounds<Pixels>>) {
        self.buffers.vertices.clear();
        self.buffers.indices.clear();
        let placed = mesh.vertices.iter().map(|v| place.transform_point2(*v));
        self.buffers.vertices.extend(placed);
        self.buffers.indices.extend_from_slice(&mesh.indices);
        self.flush_buffers(color, mask);
    }

    fn stroke(
        &mut self,
        outline: &[(Vec<DVec2>, bool)],
        stroke: &Stroke,
        width: f64,
        color: Hsla,
        mask: Option<Bounds<Pixels>>,
    ) {
        stroke_triangles(
            &mut self.stroke,
            outline,
            stroke,
            (width, 0.1),
            &mut self.buffers,
        );
        self.flush_buffers(color, mask);
    }

    /// A rectangle's border `width` thick inside its edge, as a quad draws
    /// it, merged into the path of its colour.
    fn frame(&mut self, rect: WorldRect, width: f64, color: Hsla, mask: Option<Bounds<Pixels>>) {
        self.buffers.vertices.clear();
        self.buffers.indices.clear();
        let w = width.min(rect.size().min_element() / 2.);
        let (a, b) = (rect.min, rect.max);
        let sides = [
            (a, DVec2::new(b.x, a.y + w)),
            (DVec2::new(a.x, b.y - w), b),
            (DVec2::new(a.x, a.y + w), DVec2::new(a.x + w, b.y - w)),
            (DVec2::new(b.x - w, a.y + w), DVec2::new(b.x, b.y - w)),
        ];
        for (lo, hi) in sides {
            let n = self.buffers.vertices.len() as u32;
            self.buffers
                .vertices
                .extend([lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)]);
            self.buffers
                .indices
                .extend([n, n + 1, n + 2, n, n + 2, n + 3]);
        }
        self.flush_buffers(color, mask);
    }

    fn flush_buffers(&mut self, color: Hsla, mask: Option<Bounds<Pixels>>) {
        let Some(first) = self.buffers.vertices.first() else {
            return;
        };
        let extent = WorldRect::from_points(self.buffers.vertices.iter().copied());
        let bounds = mask.map_or(extent, |m| extent.intersect(rect_of(m)));
        let key = (
            [color.h, color.s, color.l, color.a].map(f32::to_bits),
            mask_key(mask),
        );
        let joined = self.slots.get(&key).copied();
        let joined = joined.filter(|&(slot, since)| !self.cells.above(&bounds, slot as u32, since));
        let slot = match joined.map(|(slot, _)| slot) {
            Some(slot) => {
                self.cells.mark(&bounds, slot as u32);
                if let Prim::Path { more, .. } = &mut self.entries[slot].prim {
                    more.push(bounds);
                }
                slot
            }
            None => {
                let start = point(px(first.x as f32), px(first.y as f32));
                let path = Prim::Path {
                    color,
                    path: Path::new(start),
                    more: Vec::new(),
                };
                let since = self.cells.nodes.len() as u32;
                self.push(path, mask, bounds);
                self.slots.insert(key, (self.entries.len() - 1, since));
                self.entries.len() - 1
            }
        };
        let Prim::Path { path, .. } = &mut self.entries[slot].prim else {
            return;
        };
        // As `Path::push_triangle` adds them, with the bounds grown once, not
        // per vertex: that is most of the cost of a mesh of glyphs.
        let at = |v: DVec2| point(px(v.x as f32), px(v.y as f32));
        let vertices = &self.buffers.vertices;
        let made = self.buffers.indices.iter().map(|&i| PathVertex {
            xy_position: at(vertices[i as usize]),
            st_position: point(0., 1.),
            content_mask: ContentMask::default(),
        });
        path.vertices.extend(made);
        path.bounds = path
            .bounds
            .union(&Bounds::from_corners(at(extent.min), at(extent.max)));
    }

    /// Where each GPUI layer starts so that op order holds: GPUI draws a
    /// layer's quads, then its paths, text and images, so a primitive over
    /// one of a later kind already in the layer opens the next layer. It
    /// sorts text and images of one layer by atlas texture, so they also
    /// open one over their own kind.
    fn layer_starts(&self) -> Vec<usize> {
        let mut starts = vec![0];
        let mut cells = Cells::default();
        for (i, entry) in self.entries.iter().enumerate() {
            let kind = entry.prim.kind() as u32;
            let floor = kind - u32::from(kind >= Kind::Text as u32);
            if entry.pieces().any(|r| cells.above(r, floor, 0)) {
                starts.push(i);
                cells.clear();
            }
            for r in entry.pieces() {
                cells.mark(r, kind);
            }
        }
        starts
    }

    /// Paints everything in order; with `layer`, the canvas's bounds, in as
    /// few GPUI layers as keep that order.
    pub fn finish(mut self, layer: Option<Bounds<Pixels>>, window: &mut Window, cx: &mut App) {
        let total = self.entries.len();
        let mut ends = match layer {
            Some(_) => self.layer_starts(),
            None => Vec::new(),
        };
        ends.retain(|&start| start > 0);
        ends.push(total);
        let mut entries = std::mem::take(&mut self.entries).into_iter();
        let mut from = 0;
        for end in ends {
            let part = entries.by_ref().take(end - from);
            from = end;
            match layer {
                Some(bounds) => window.paint_layer(bounds, |window| {
                    part.for_each(|entry| paint_entry(entry, window, cx))
                }),
                None => part.for_each(|entry| paint_entry(entry, window, cx)),
            }
        }
    }
}

fn paint_entry(entry: Entry, window: &mut Window, cx: &mut App) {
    let mask = entry.mask.map(|bounds| ContentMask { bounds });
    window.with_content_mask(mask, |window| match entry.prim {
        Prim::Quad(quad) => window.paint_quad(quad),
        Prim::Path { color, path, .. } => window.paint_path(path, color),
        Prim::Text {
            label,
            color,
            origin,
        } => paint_text(&label, color, origin, window, cx),
        Prim::Image(place, image) => {
            let painted = window.paint_image(place, place, Corners::default(), image, 0, false);
            painted.ok();
        }
    });
}

/// Whether GPUI cannot draw a drawing as it is: text at an angle on
/// screen, a clip that is not an axis-aligned rectangle there, gradients,
/// hatches, shadows, groups, glyph runs, or a symbol with any of them or with text.
pub(crate) fn needs_sprite(drawing: &Drawing, painting: &Painting) -> bool {
    drawing.ops.iter().any(|op| match op {
        Op::Clip {
            shape: Shape::Rect { radius, .. },
            transform,
        } => *radius > 0. || !axis_aligned(&drawing.to_output(*transform, &painting.to_screen, 1.)),
        Op::Clip { .. } | Op::Group { .. } | Op::Glyphs { .. } => true,
        Op::Shape { style, .. } => {
            style.shadow.is_some() || style.fill.as_ref().is_some_and(|f| f.solid().is_none())
        }
        Op::Text {
            style, transform, ..
        } => {
            let full = drawing.to_output(*transform, &painting.to_screen, 1.);
            let (angle, size) = drawing.text_on_screen(style, *transform, &full, painting.turn, 1.);
            size >= 1. && !is_level(angle)
        }
        Op::Symbol {
            symbol, transform, ..
        } => {
            let placed = Painting {
                to_screen: drawing.to_output(*transform, &painting.to_screen, 1.),
                ..*painting
            };
            symbol.0.has_text() || needs_sprite(&symbol.0, &placed)
        }
        Op::Image {
            image,
            rect,
            opacity,
            sampling,
            transform,
        } => {
            let full = drawing.to_output(*transform, &painting.to_screen, 1.);
            let upright = full.matrix2.x_axis.x > 0. && full.matrix2.y_axis.y > 0.;
            let texel = rect.transform(&full).size().x / f64::from(image.width());
            let magnified = *sampling == ImageSampling::Nearest && texel > 1.01;
            !(axis_aligned(&full) && upright) || *opacity * painting.opacity < 1. || magnified
        }
        Op::PopClip | Op::PopGroup => false,
    })
}

/// Adds a drawing's operations to `batch` in their order. Level text is
/// GPUI's; text at an angle and glyph runs are their outlines filled.
pub(crate) fn paint_drawing(drawing: &Drawing, painting: &Painting, batch: &mut Batch) {
    let offset = painting.offset();
    let mut masks: Vec<Option<Bounds<Pixels>>> = Vec::new();
    for op in &drawing.ops {
        let mask = masks.last().copied().flatten();
        match op {
            Op::Shape {
                shape,
                style,
                transform,
            } => {
                let (fill, stroke) = (&style.fill, &style.stroke);
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let fill = fill.as_ref().and_then(Fill::solid);
                let width = stroke.as_ref().map(|s| stroke_width(s, &full, 1.));
                if axis_aligned(&full)
                    && !stroke.as_ref().is_some_and(Stroke::is_styled)
                    && let Some(rect) = quad_bounds(shape, &full)
                {
                    if fill.is_none()
                        && let (Some(stroke), Some(width), Shape::Rect { radius, .. }) =
                            (stroke, width, shape)
                        && *radius == 0.
                    {
                        // One merged path, not a quad each: GPUI's scene costs per primitive.
                        let rect = WorldRect::new(rect.min + offset, rect.max + offset);
                        batch.frame(rect, width, painting.color(&stroke.paint), mask);
                        continue;
                    }
                    let radius = match shape {
                        Shape::Rect { radius, .. } => *radius * linear_scale(&full),
                        Shape::Ellipse { .. } => rect.size().min_element() / 2.,
                        _ => 0.,
                    };
                    let background = fill.map_or(Hsla::transparent_black(), |f| painting.color(&f));
                    let border = stroke
                        .as_ref()
                        .map_or(Hsla::transparent_black(), |s| painting.color(&s.paint));
                    let quad = quad(
                        painting.bounds(rect),
                        Corners::all(px(radius as f32)),
                        background,
                        px(width.unwrap_or(0.) as f32),
                        border,
                        BorderStyle::Solid,
                    );
                    batch.quad(quad, mask);
                    continue;
                }
                let screen = DAffine2::from_translation(offset) * full;
                let outline = output_outline(shape, &screen);
                if let Some(fill) = fill {
                    batch.fill(&outline, shape.even_odd(), painting.color(&fill), mask);
                }
                if let (Some(stroke), Some(width)) = (stroke, width) {
                    let color = painting.color(&stroke.paint);
                    if !stroke.is_styled() {
                        batch.stroke(&outline, stroke, width, color, mask);
                        continue;
                    }
                    let scale = Scale {
                        pixel: 1.,
                        per_unit: linear_scale(&full),
                        min_dash: painting.min_dash,
                    };
                    let parts = stroke_parts(outline, stroke, width, scale);
                    let faded = color.opacity(parts.opacity);
                    batch.stroke(&parts.lines, stroke, width, faded, mask);
                    for marker in &parts.filled {
                        batch.fill(marker, false, color, mask);
                    }
                    for marker in &parts.stroked {
                        batch.stroke(marker, stroke, width, color, mask);
                    }
                }
            }
            Op::Text {
                text,
                at,
                style,
                transform,
            } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let (angle, size) =
                    drawing.text_on_screen(style, *transform, &full, painting.turn, 1.);
                if size < 1. {
                    continue;
                }
                let anchor = full.transform_point2(*at);
                let color = painting.color(&style.paint);
                let halo = style.halo.filter(|_| size >= HALO_MIN_PIXELS);
                if is_level(angle) && halo.is_none() {
                    let label = level_label(text, anchor, size, style);
                    batch.text(label, color, painting.origin, mask);
                    continue;
                }
                if let Some((shaped, local)) = text_mesh(text, size, style) {
                    let turned = DAffine2::from_translation(anchor + offset)
                        * DAffine2::from_angle(angle)
                        * local;
                    if let Some(halo) = halo {
                        batch.halo(&shaped.mesh, &turned, halo_of(&halo, &full, painting), mask);
                    }
                    batch.mesh(&shaped.mesh, &turned, color, mask);
                }
            }
            Op::Glyphs {
                run,
                at,
                transform,
                halo,
            } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let place =
                    DAffine2::from_translation(offset) * full * DAffine2::from_translation(*at);
                let em = run.size * linear_scale(&full);
                if let Some(made) = run_mesh(run, em) {
                    if let Some(halo) = halo.filter(|_| em >= HALO_MIN_PIXELS) {
                        batch.halo(&made.1, &place, halo_of(&halo, &full, painting), mask);
                    }
                    batch.mesh(&made.1, &place, painting.color(&run.paint), mask);
                }
            }
            Op::Group { .. } | Op::PopGroup => {}
            Op::Clip { shape, transform } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let clip = painting.bounds(shape.bounds().transform(&full));
                masks.push(Some(match mask {
                    Some(outer) => outer.intersect(&clip),
                    None => clip,
                }));
            }
            Op::PopClip => _ = masks.pop(),
            Op::Image {
                image,
                rect,
                transform,
                ..
            } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let place = painting.bounds(rect.transform(&full));
                let native = image.native();
                batch.image(place, native.clone(), mask);
                batch.images.push((image.id(), native));
            }
            Op::Symbol {
                symbol,
                transform,
                paint,
            } => {
                let placed = Painting {
                    to_screen: drawing.to_output(*transform, &painting.to_screen, 1.),
                    recolor: paint.or(painting.recolor),
                    ..*painting
                };
                paint_drawing(&symbol.0, &placed, batch);
            }
        }
    }
}

/// A halo's stroke, its width on screen through `full`, the text's
/// transform, and its colour.
fn halo_of(halo: &Halo, full: &DAffine2, painting: &Painting) -> (Stroke, f64, Hsla) {
    let stroke = halo.stroke();
    let width = stroke_width(&stroke, full, 1.);
    (stroke, width, painting.color(&halo.paint))
}

/// A level line of text at `anchor` on the canvas, `size` pixels high; its
/// box is estimated an em a character wide, as no shaping is at hand yet.
fn level_label(text: &SharedString, anchor: DVec2, size: f64, style: &TextStyle) -> PlacedLabel {
    let width = size * text.chars().count() as f64;
    PlacedLabel {
        text: text.clone(),
        origin: line_origin(anchor, style.align, style.baseline, size, width),
        anchor,
        align: style.align,
        size,
        line_height: line_height(size),
        paint: style.paint,
        family: style.family.clone(),
        band: 0,
    }
}

/// Tessellates closed outlines into `buffers`; `false` when it fails.
fn fill_triangles(
    tessellator: &mut FillTessellator,
    outline: &[(Vec<DVec2>, bool)],
    even_odd: bool,
    buffers: &mut VertexBuffers<DVec2, u32>,
) -> bool {
    let mut builder = LyonPath::builder();
    for (points, _) in outline {
        let mut points = points.iter().map(|p| lpoint(p.x as f32, p.y as f32));
        if let Some(first) = points.next() {
            builder.begin(first);
            for p in points {
                builder.line_to(p);
            }
            builder.end(true);
        }
    }
    let path = builder.build();
    buffers.vertices.clear();
    buffers.indices.clear();
    let rule = if even_odd {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    };
    let options = FillOptions::tolerance(0.1).with_fill_rule(rule);
    tessellator
        .tessellate_path(
            &path,
            &options,
            &mut BuffersBuilder::new(buffers, |v: FillVertex| {
                DVec2::new(f64::from(v.position().x), f64::from(v.position().y))
            }),
        )
        .is_ok()
}

/// Strokes outlines `width` wide, flattening joins and caps finer than
/// `tolerance`, into `buffers`.
fn stroke_triangles(
    tessellator: &mut StrokeTessellator,
    outline: &[(Vec<DVec2>, bool)],
    stroke: &Stroke,
    (width, tolerance): (f64, f64),
    buffers: &mut VertexBuffers<DVec2, u32>,
) {
    let join = match stroke.join {
        Join::Miter => LineJoin::Miter,
        Join::Round => LineJoin::Round,
        Join::Bevel => LineJoin::Bevel,
    };
    let cap = match stroke.cap {
        Cap::Butt => LineCap::Butt,
        Cap::Round => LineCap::Round,
        Cap::Square => LineCap::Square,
    };
    let options = StrokeOptions::tolerance(tolerance as f32)
        .with_line_width(width as f32)
        .with_line_join(join)
        .with_line_cap(cap);
    buffers.vertices.clear();
    buffers.indices.clear();
    for (points, closed) in outline {
        let path = Batch::polyline(points, *closed);
        let _ = tessellator.tessellate_path(
            &path,
            &options,
            &mut BuffersBuilder::new(buffers, |v: StrokeVertex| {
                DVec2::new(f64::from(v.position().x), f64::from(v.position().y))
            }),
        );
    }
}

/// Halo widths kept for each mesh.
const HALOS: usize = 2;

/// Glyph outlines as triangles, kept as they are placed by any transform.
#[derive(Default)]
struct Mesh {
    vertices: Vec<DVec2>,
    indices: Vec<u32>,
    /// The outlines flattened, for a halo.
    outline: Outline,
    /// How finely the outlines are flattened, in their own units.
    tolerance: f64,
    /// Halos stroked round the outlines, by width step, the latest last.
    halos: Mutex<Vec<(i32, Arc<Mesh>)>>,
}

impl Mesh {
    fn bytes(&self) -> usize {
        let outline = self
            .outline
            .iter()
            .map(|(points, _)| size_of_val(points.as_slice()));
        size_of_val(self.vertices.as_slice())
            + size_of_val(self.indices.as_slice())
            + outline.sum::<usize>()
    }
    /// A path filled by the non-zero rule, flattened finer than `tolerance`.
    fn of(path: &crate::paint::Path, tolerance: f64) -> Self {
        let (mut buffers, mut tessellator) = (VertexBuffers::new(), FillTessellator::new());
        if !fill_triangles(
            &mut tessellator,
            &path.flatten(tolerance),
            false,
            &mut buffers,
        ) {
            return Self::default();
        }
        // A halo's soft outer edge hides twice the error, and its triangles
        // are most of the cost of haloed text.
        let tolerance = tolerance * 2.;
        Self {
            vertices: buffers.vertices,
            indices: buffers.indices,
            outline: path.flatten(tolerance),
            tolerance,
            halos: Mutex::default(),
        }
    }
    /// The outlines stroked about `width` wide in their own units, kept by
    /// width in eighths of an octave: within 5 %, which no eye sees in a
    /// halo, so a zoom or a drag strokes them again only now and then.
    fn halo(&self, stroke: &Stroke, width: f64) -> Option<Arc<Mesh>> {
        if !(width.is_finite() && width > 0.) {
            return None;
        }
        let step = (width.log2() * 8.).round() as i32;
        let mut halos = self.halos.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, made)) = halos.iter().find(|(kept, _)| *kept == step) {
            return Some(made.clone());
        }
        let width = (f64::from(step) / 8.).exp2();
        let mut buffers = VertexBuffers::new();
        let mut tessellator = StrokeTessellator::new();
        let fine = (width, self.tolerance);
        stroke_triangles(&mut tessellator, &self.outline, stroke, fine, &mut buffers);
        let made = Arc::new(Mesh {
            vertices: buffers.vertices,
            indices: buffers.indices,
            ..Mesh::default()
        });
        if halos.len() >= HALOS {
            halos.remove(0);
        }
        halos.push((step, made.clone()));
        Some(made)
    }
}

/// The em size text outlines are kept at; they scale to any other.
const EM: f64 = 64.;
/// Meshes, and their bytes, kept of each kind before all are let go.
const MOST_MESHES: (usize, usize) = (1024, 32 << 20);
/// The finest octave text is flattened for: a quarter pixel up to an em of
/// 4,096 pixels, coarser past it, so one mesh stays small.
const FINEST: i32 = 12;

/// A line of text shaped at [`EM`]: its glyphs from the start of its
/// baseline, and its extent.
struct TextMesh {
    mesh: Mesh,
    width: f64,
    ascent: f64,
    descent: f64,
}

/// What is kept by key, `None` where it could not be made, and its bytes.
type Store<K, V> = OnceLock<Mutex<(HashMap<K, Option<Arc<V>>>, usize)>>;

/// Gets what is kept under `key`, made by `make` the first time; `bytes`
/// weighs it against [`MOST_MESHES`].
fn kept<K: std::hash::Hash + Eq, V>(
    store: &'static Store<K, V>,
    key: K,
    make: impl FnOnce(&K) -> Option<V>,
    bytes: impl Fn(&V) -> usize,
) -> Option<Arc<V>> {
    let store = store.get_or_init(Mutex::default);
    let (store, weight) = &mut *store.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(made) = store.get(&key) {
        return made.clone();
    }
    if store.len() >= MOST_MESHES.0 || *weight >= MOST_MESHES.1 {
        store.clear();
        *weight = 0;
    }
    let made = make(&key).map(Arc::new);
    *weight += made.as_deref().map_or(0, &bytes);
    store.insert(key, made.clone());
    made
}

/// The octave of an em `size` pixels high on screen, and how finely an em
/// is flattened there: a quarter pixel, as shapes are.
fn octave(size: f64) -> (i32, f64) {
    let octave = (size.max(1.).log2().ceil() as i32).min(FINEST);
    (octave, 0.25 / 2f64.powi(octave))
}

/// Text shaped as the rasterisers shape it, as glyph triangles and where
/// they go from the anchor, `size` pixels high.
/// Kept by family, text and octave: shaping and tessellating cost more than placing.
fn text_mesh(text: &str, size: f64, style: &TextStyle) -> Option<(Arc<TextMesh>, DAffine2)> {
    static KEPT: Store<(SharedString, String, i32), TextMesh> = OnceLock::new();
    let family = style.family.clone().unwrap_or_else(theme::ui_family);
    let (level, fine) = octave(size);
    let shaped = kept(
        &KEPT,
        (family, text.to_owned(), level),
        |(family, text, _)| {
            let Some(shaped) = SystemText::shared().shape(text, Some(family), EM) else {
                let (path, width) = boxes(text, EM);
                return Some(TextMesh {
                    mesh: Mesh::of(&path, fine * EM),
                    width,
                    ascent: BOXES_EXTENT.0 * EM,
                    descent: BOXES_EXTENT.1 * EM,
                });
            };
            let path = GlyphRun::from_shaped(&shaped, style.paint).outlines()?;
            let mesh = Mesh::of(&path, fine * EM);
            Some(TextMesh {
                mesh,
                width: shaped.width,
                ascent: shaped.ascent,
                descent: shaped.descent,
            })
        },
        |made| made.mesh.bytes(),
    )?;
    let (width, ascent, descent) = (shaped.width, shaped.ascent, shaped.descent);
    let origin = text_origin(style.align, style.baseline, width, ascent, descent);
    let place = DAffine2::from_scale(DVec2::splat(size / EM)) * DAffine2::from_translation(origin);
    Some((shaped, place))
}

/// A glyph run's triangles in its own coordinates, its em `size` pixels
/// high on screen. Kept by its glyphs, font, size and octave: a drawing
/// painted again each frame from the same run finds them, and the run kept
/// with them holds those addresses for no other.
fn run_mesh(run: &GlyphRun, size: f64) -> Option<Arc<(GlyphRun, Mesh)>> {
    type Key = (usize, usize, u32, u64, i32);
    static KEPT: Store<Key, (GlyphRun, Mesh)> = OnceLock::new();
    let (level, fine) = octave(size);
    let key = (
        Arc::as_ptr(&run.glyphs).cast::<()>() as usize,
        Arc::as_ptr(&run.font.data) as usize,
        run.font.index,
        run.size.to_bits(),
        level,
    );
    let make = |_: &Key| Some((run.clone(), Mesh::of(&run.outlines()?, fine * run.size)));
    kept(&KEPT, key, make, |made| made.1.bytes())
}

/// The screen rectangle of a shape that a quad draws exactly.
fn quad_bounds(shape: &Shape, full: &DAffine2) -> Option<WorldRect> {
    match shape {
        Shape::Rect { rect, .. } => Some(rect.transform(full)),
        Shape::Ellipse { radii, .. }
            if (radii.x - radii.y).abs() < 1e-12 * radii.x.abs().max(1.) =>
        {
            Some(shape.bounds().transform(full))
        }
        _ => None,
    }
}

pub(crate) fn font(family: Option<&SharedString>, window: &Window) -> Font {
    let mut font = window.text_style().font();
    match family {
        Some(family) => font.family = family.clone(),
        None => {
            let ui = theme::ui_family();
            if !ui.is_empty() {
                font.family = ui;
            }
        }
    }
    font
}

/// Paints a placed label with GPUI's text, aligned from its anchor by its
/// shaped width.
pub(crate) fn paint_label(
    label: &PlacedLabel,
    painting: &Painting,
    window: &mut Window,
    cx: &mut App,
) {
    paint_text(
        label,
        painting.color(&label.paint),
        painting.origin,
        window,
        cx,
    );
}

/// Paints a label in `color` on a canvas whose top left is `origin`.
fn paint_text(
    label: &PlacedLabel,
    color: Hsla,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: label.text.len(),
        font: font(label.family.as_ref(), window),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(label.text.clone(), px(label.size as f32), &[run], None);
    let start = label.start(f64::from(f32::from(line.width)));
    let at = point(origin.x + px(start.x as f32), origin.y + px(start.y as f32));
    line.paint(
        at,
        px(label.line_height as f32),
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::CanvasImage;
    use crate::drawing::{Painter, Symbol};
    use crate::paint::{Blend, Dash, Length, Path, Shadow, ShapeStyle, Token};
    use crate::raster::{RasterJob, RasterLayer};
    use crate::render::{Brush, Color, Fonts, Target, Translate};
    use crate::text::TextEngine;
    use graphite_ui::gpui_kit::{Rgba, hsla};
    use vello_cpu::kurbo::{Affine, BezPath, Rect, Stroke as Line};
    use vello_cpu::peniko::{BlendMode, FontData};

    fn painting(palette: &Palette) -> Painting<'_> {
        Painting {
            to_screen: DAffine2::IDENTITY,
            turn: 0.,
            origin: point(px(0.), px(0.)),
            palette,
            opacity: 1.,
            min_dash: 1.,
            recolor: None,
        }
    }

    fn drawn(draw: impl FnOnce(&mut Painter)) -> Drawing {
        let mut painter = Painter::new();
        draw(&mut painter);
        painter.finish()
    }

    fn batch_of(drawings: &[Drawing]) -> Batch {
        let palette = graphite_ui::theme::palette();
        let mut batch = Batch::new();
        for drawing in drawings {
            paint_drawing(drawing, &painting(&palette), &mut batch);
        }
        batch
    }

    fn kinds(batch: &Batch) -> Vec<Kind> {
        batch.entries.iter().map(|e| e.prim.kind()).collect()
    }

    #[test]
    fn what_gpui_cannot_draw_goes_to_a_sprite() {
        let unit = WorldRect::new(DVec2::ZERO, DVec2::splat(10.));
        let solid = ShapeStyle::filled(Token::Accent);
        let triangle = Path::new()
            .move_to(DVec2::ZERO)
            .line_to(DVec2::X)
            .line_to(DVec2::Y)
            .close();
        let gradient = Fill::linear(
            DVec2::ZERO,
            DVec2::X,
            [(0., Token::Text), (1., Token::Accent)],
        );
        let rasterised = Symbol::record(|p| p.rect(unit, &ShapeStyle::filled(gradient.clone())));
        let plain = Symbol::record(|p| p.rect(unit, &solid));
        let dashed = Stroke::new(Token::Text, Length::Pixels(1.)).dash(Dash::pixels(&[4., 2.]));
        let shadow = Shadow::new(Token::Text, DVec2::ONE, 2.);
        let ring = br#"<svg viewBox="0 0 4 4" xmlns="http://www.w3.org/2000/svg">
            <path fill-rule="evenodd" d="M0 0h4v4h-4zM1 1h2v2h-2z"/></svg>"#;
        let icon = crate::CanvasSvg::parse(ring).expect("parses");
        let cases = [
            ("solid", drawn(|p| p.rect(unit, &solid)), false),
            (
                "svg",
                drawn(|p| p.svg(unit, &icon, Token::Accent, 1.)),
                false,
            ),
            (
                "dashed",
                drawn(|p| p.line(DVec2::ZERO, DVec2::X, &dashed)),
                false,
            ),
            (
                "gradient",
                drawn(|p| p.rect(unit, &ShapeStyle::filled(gradient.clone()))),
                true,
            ),
            (
                "shadow",
                drawn(|p| p.rect(unit, &solid.clone().shadow(shadow))),
                true,
            ),
            ("clip path", drawn(|p| p.push_clip_path(&triangle)), true),
            ("group", drawn(|p| p.push_group(0.5, Blend::Normal)), true),
            (
                "plain symbol",
                drawn(|p| p.symbol(&plain, DAffine2::IDENTITY, None)),
                false,
            ),
            (
                "gradient symbol",
                drawn(|p| p.symbol(&rasterised, DAffine2::IDENTITY, None)),
                true,
            ),
        ];
        let palette = graphite_ui::theme::palette();
        for (name, drawing, sprite) in cases {
            assert_eq!(
                needs_sprite(&drawing, &painting(&palette)),
                sprite,
                "{name}"
            );
        }
    }

    fn run(text: &str, paint: Token) -> GlyphRun {
        let shaped = SystemText::shared()
            .shape(text, None, 16.)
            .expect("a system font");
        GlyphRun::from_shaped(&shaped, paint)
    }

    /// Ops of one item and of items after one another keep their order
    /// where they overlap; shapes of a colour merge where nothing lies between.
    #[test]
    fn native_batches_keep_op_order() {
        use Kind::{Image, Path as P, Quad, Text};
        let line = |p: &mut Painter, a: (f64, f64), b: (f64, f64), paint: Token| {
            let stroke = Stroke::new(paint, Length::Pixels(2.));
            p.line(DVec2::new(a.0, a.1), DVec2::new(b.0, b.1), &stroke);
        };
        let square = |p: &mut Painter, at: f64| {
            let rect = WorldRect::new(DVec2::splat(at), DVec2::splat(at + 20.));
            p.rect(rect, &ShapeStyle::filled(Token::Surface));
        };
        let text = |p: &mut Painter, at: (f64, f64), style: &TextStyle| {
            p.text("Label", DVec2::new(at.0, at.1), style);
        };
        let level = TextStyle::default().size(Length::Pixels(12.));
        let angled = level.clone().angle(0.6);
        let halo = Halo::new(Token::Background, Length::Pixels(3.));
        let haloed = level.clone().halo(halo);
        let tiny = haloed.clone().size(Length::Pixels(HALO_MIN_PIXELS - 1.));
        let pixel = CanvasImage::from_rgba(1, 1, vec![255u8; 4]).expect("an image");
        // (name, drawings, kinds in order)
        let cases: Vec<(&str, Vec<Drawing>, Vec<Kind>)> = vec![
            (
                "one item: fill, line, text, a line over the text",
                vec![drawn(|p| {
                    square(p, 0.);
                    line(p, (0., 5.), (20., 5.), Token::Accent);
                    text(p, (0., 10.), &level);
                    line(p, (0., 10.), (20., 10.), Token::Accent);
                })],
                vec![Quad, P, Text, P],
            ),
            (
                "lines of a colour apart merge past text",
                vec![drawn(|p| {
                    line(p, (0., 5.), (20., 5.), Token::Accent);
                    text(p, (0., 10.), &level);
                    line(p, (300., 5.), (320., 5.), Token::Accent);
                })],
                vec![P, Text],
            ),
            (
                "items in turn: a square over a line, a line over the square",
                vec![
                    drawn(|p| line(p, (0., 10.), (40., 10.), Token::Accent)),
                    drawn(|p| square(p, 0.)),
                    drawn(|p| line(p, (0., 15.), (40., 15.), Token::Accent)),
                ],
                vec![P, Quad, P],
            ),
            (
                "an image between lines",
                vec![drawn(|p| {
                    line(p, (0., 0.), (20., 20.), Token::Accent);
                    let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(20.));
                    p.image(rect, &pixel, 1., ImageSampling::Nearest);
                    line(p, (0., 20.), (20., 0.), Token::Accent);
                })],
                vec![P, Image, P],
            ),
            (
                "glyph runs are drawn",
                vec![drawn(|p| {
                    p.glyphs(&run("Ag", Token::Text), DVec2::new(10., 20.))
                })],
                vec![P],
            ),
            (
                "angled text is drawn",
                vec![drawn(|p| text(p, (10., 20.), &angled))],
                vec![P],
            ),
            (
                "a halo is a path under its letters",
                vec![drawn(|p| text(p, (10., 20.), &haloed))],
                vec![P, P],
            ),
            (
                "a glyph run's halo too",
                vec![drawn(|p| {
                    p.glyphs_with_halo(&run("Ag", Token::Text), DVec2::new(10., 20.), halo)
                })],
                vec![P, P],
            ),
            (
                "text under the cutoff drops its halo",
                vec![drawn(|p| text(p, (10., 20.), &tiny))],
                vec![Text],
            ),
            (
                "every line of text 1.2 em apart is kept",
                vec![drawn(|p| {
                    for i in 0..5 {
                        text(p, (0., f64::from(i) * 14.4), &level);
                    }
                })],
                vec![Text; 5],
            ),
            (
                "a line spanning more cells than an i64 counts, then a square and a line over it",
                vec![drawn(|p| {
                    line(p, (-1e15, -1e15), (1e15, 1e15), Token::Accent);
                    square(p, 0.);
                    line(p, (0., 5.), (20., 5.), Token::Accent);
                })],
                vec![P, Quad, P],
            ),
        ];
        for (name, drawings, expected) in cases {
            assert_eq!(kinds(&batch_of(&drawings)), expected, "{name}");
        }
    }

    /// A drawing painted again each frame from the same run is not tessellated again.
    #[test]
    fn a_run_painted_again_keeps_its_mesh() {
        let glyphs = run("Ag", Token::Text);
        let [a, b] = [(); 2].map(|_| run_mesh(&Arc::new(glyphs.clone()), 16.).expect("a mesh"));
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn layers_open_where_gpui_would_reorder() {
        let square = |at: f64| {
            drawn(|p| {
                let rect = WorldRect::new(DVec2::splat(at), DVec2::splat(at + 20.));
                p.rect(rect, &ShapeStyle::filled(Token::Surface));
            })
        };
        let label = |at: f64| {
            drawn(|p| {
                let style = TextStyle::default().size(Length::Pixels(12.));
                p.text("Label", DVec2::splat(at), &style);
            })
        };
        // (name, drawings, where layers start)
        let cases = [
            (
                "kinds in GPUI's order",
                vec![square(0.), label(5.)],
                vec![0],
            ),
            (
                "a square apart from text",
                vec![label(0.), square(200.)],
                vec![0],
            ),
            (
                "a square over text",
                vec![label(0.), square(0.)],
                vec![0, 1],
            ),
            (
                "text, a square over it, text over that",
                vec![label(0.), square(0.), label(5.), square(300.)],
                vec![0, 1],
            ),
            (
                "text over text, which GPUI sorts by atlas texture",
                vec![label(0.), label(5.)],
                vec![0, 1],
            ),
        ];
        for (name, drawings, starts) in cases {
            assert_eq!(batch_of(&drawings).layer_starts(), starts, "{name}");
        }
    }

    /// A drag or zoom does not stroke a halo again for every small change of width.
    #[test]
    fn a_halo_is_stroked_once_for_nearby_widths() {
        let mesh = run_mesh(&run("Ag", Token::Text), 16.).expect("a mesh");
        let stroke = Halo::new(Token::Background, Length::Pixels(3.)).stroke();
        let [a, b, c] = [1., 1.02, 2.].map(|w| mesh.1.halo(&stroke, w).expect("a halo"));
        assert!(Arc::ptr_eq(&a, &b) && !Arc::ptr_eq(&a, &c));
    }

    /// What a tile draws, as the colours it draws in turn.
    #[derive(Default)]
    struct Colours(Vec<[u8; 4]>);

    fn bytes(c: Color) -> [u8; 4] {
        c.components.map(|v| (v * 255.).round() as u8)
    }

    impl Target for Colours {
        fn fill(&mut self, _: &BezPath, brush: &Brush, _: bool) {
            if let Brush::Solid(c) = brush {
                self.0.push(bytes(*c));
            }
        }
        fn stroke(&mut self, _: &BezPath, _: &Line, color: Color) {
            self.0.push(bytes(color));
        }
        fn shadow(&mut self, _: Affine, _: Rect, _: f64, _: f64, _: Color) {}
        fn push(&mut self, _: Option<&BezPath>, _: BlendMode, _: f32) {}
        fn pop(&mut self) {}
        fn image(&mut self, _: &CanvasImage, _: Affine, _: f32, _: bool) {}
        fn glyphs(&mut self, _: &FontData, _: f32, _: Affine, c: Color, _: &[(u32, f32, f32)]) {
            self.0.push(bytes(c));
        }
    }

    fn hsla_bytes(c: Hsla) -> [u8; 4] {
        let c = Rgba::from(c);
        [c.r, c.g, c.b, c.a].map(|v| (v * 255.).round() as u8)
    }

    /// Native painting draws what a tile draws in the same order.
    #[test]
    fn native_order_matches_the_tiles() {
        let [red, yellow, green, blue] = [0., 0.16, 0.33, 0.66].map(|h| hsla(h, 0.8, 0.5, 1.));
        let drawing = drawn(|p| {
            let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(30.));
            p.rect(rect, &ShapeStyle::filled(red));
            p.line(
                DVec2::ZERO,
                DVec2::splat(30.),
                &Stroke::new(blue, Length::Pixels(2.)),
            );
            let style = TextStyle::default().size(Length::Pixels(12.)).paint(green);
            p.text("Label", DVec2::new(2., 15.), &style);
            p.text("Turned", DVec2::new(2., 25.), &style.clone().angle(0.5));
            p.glyphs(&run("Ag", Token::Text), DVec2::new(2., 28.));
            p.line(
                DVec2::new(30., 0.),
                DVec2::new(0., 30.),
                &Stroke::new(red, Length::Pixels(2.)),
            );
            let halo = Halo::new(yellow, Length::Pixels(3.));
            p.text("Halo", DVec2::new(2., 5.), &style.clone().halo(halo));
            // Over the text, so that its halo cannot merge into the text's.
            p.glyphs_with_halo(&run("Ag", Token::Accent), DVec2::new(4., 12.), halo);
        });
        let palette = graphite_ui::theme::palette();
        let job = RasterJob {
            width: 64,
            height: 64,
            to_pixels: DAffine2::IDENTITY,
            pixel: 1.,
            turn: 0.,
            layers: vec![RasterLayer {
                opacity: 1.,
                drawings: vec![Arc::new(drawing.clone())],
            }],
            palette,
            family: theme::ui_family(),
            native_text: false,
            legibility: 4.,
            min_dash: 1.,
        };
        let text: Arc<dyn TextEngine> = SystemText::shared();
        let fonts = Fonts::default();
        let translate = Translate {
            job: &job,
            text: &*text,
            fonts: &fonts,
        };
        let mut tile = Colours::default();
        assert!(translate.layers(&mut tile, || false));
        let native: Vec<[u8; 4]> = batch_of(&[drawing])
            .entries
            .iter()
            .map(|entry| match &entry.prim {
                Prim::Quad(quad) => hsla_bytes(quad.background.as_solid().unwrap_or_default()),
                Prim::Path { color, .. } | Prim::Text { color, .. } => hsla_bytes(*color),
                Prim::Image(..) => [0; 4],
            })
            .collect();
        assert_eq!(native, tile.0);
    }
}
