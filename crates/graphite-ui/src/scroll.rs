//! Scrollbars: an app-wide style in `theme::components().scrollbar`, a
//! per-component override through [`ScrollbarExt`], and the one frame every
//! scrolling component draws its bars through. The bar itself is the Kit's.
use crate::EmbeddedAsset;
use crate::theme::{self, Tone, palette};
use gpui_kit::base::{
    InteractiveElementExt, ScrollBounce, Scrollbar, ScrollbarHandle, ScrollbarMode,
    ScrollbarThumbStyle, StyledExt,
};
use gpui_kit::{
    Along, AnyElement, App, Axis, Bounds, Div, ElementId, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, RenderOnce, ScrollEvent, ScrollHandle, Size,
    StatefulInteractiveElement, StyleRefinement, Styled, Task, TransformationMatrix, Window,
    canvas, div, point, prelude::FluentBuilder, px,
};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// Where a scrollbar sits relative to the content it scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollbarPlacement {
    /// Over the content's edge.
    #[default]
    Overlay,
    /// In a gutter beside or below the content, which never lies under it.
    Reserved,
    /// No bar; the content still scrolls.
    Hidden,
}

/// When a reserved gutter takes its room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollbarGutter {
    /// Only while the content overflows.
    #[default]
    Auto,
    /// Always, so the content does not shift when it starts to overflow.
    Stable,
}

/// When a bar is drawn over its track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollbarVisibility {
    WhileScrolling,
    OnHover,
    Always,
}

impl From<ScrollbarVisibility> for ScrollbarMode {
    fn from(visibility: ScrollbarVisibility) -> Self {
        match visibility {
            ScrollbarVisibility::WhileScrolling => Self::Scrolling,
            ScrollbarVisibility::OnHover => Self::Hover,
            ScrollbarVisibility::Always => Self::Always,
        }
    }
}

/// What a custom bar is drawn from.
#[derive(Clone)]
pub struct ScrollbarParts {
    pub axis: Axis,
    pub handle: Rc<dyn ScrollbarHandle>,
    pub viewport: Size<Pixels>,
    pub content: Size<Pixels>,
    /// The width of the gutter or overlay strip the bar is drawn in.
    pub thickness: Pixels,
}

/// Draws a bar in place of the Kit's, filling the gutter or the overlaid edge
/// strip it is given. It is not called while the content fits.
pub type RenderScrollbar = fn(ScrollbarParts, &mut Window, &mut App) -> AnyElement;

/// A [`RenderScrollbar`] in a style, equal to another when it is the same function.
#[derive(Clone, Copy, Debug)]
pub struct ScrollbarHook(pub RenderScrollbar);

impl PartialEq for ScrollbarHook {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::fn_addr_eq(self.0, other.0)
    }
}

/// How scrollbars look and sit, in pixels at a `ui_scale` of 1. `None`
/// inherits: a component's style from the theme's, the theme's from the
/// defaults named on each field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScrollbarStyle {
    /// `Overlay`.
    pub placement: Option<ScrollbarPlacement>,
    /// `Auto`.
    pub gutter: Option<ScrollbarGutter>,
    /// `Always` when reserved, else the Kit's, which follows the system.
    pub visibility: Option<ScrollbarVisibility>,
    /// The track: 12 reserved, else the Kit's 16.
    pub thickness: Option<f32>,
    /// Half the track when reserved, else the Kit's; two wider on hover.
    pub thumb_thickness: Option<f32>,
    /// Centres the thumb whenever its thickness is known, else the Kit's.
    pub thumb_inset: Option<f32>,
    /// 0 is square; `None` follows the theme radius.
    pub thumb_radius: Option<f32>,
    /// 24 reserved, else the Kit's 48.
    pub min_thumb: Option<f32>,
    /// Step buttons at both ends of a reserved bar; off.
    pub arrows: Option<bool>,
    /// Draws the bar instead of the Kit; set in code, never read from a theme file.
    #[serde(skip)]
    pub render: Option<ScrollbarHook>,
}

impl ScrollbarStyle {
    /// A permanent bar in a gutter of its own, drawn like the overlaid one.
    pub fn classic() -> Self {
        Self {
            placement: Some(ScrollbarPlacement::Reserved),
            visibility: Some(ScrollbarVisibility::Always),
            ..Self::default()
        }
    }

    /// No bar at all; the content still scrolls with the wheel and keys.
    pub fn hidden() -> Self {
        Self {
            placement: Some(ScrollbarPlacement::Hidden),
            ..Self::default()
        }
    }

    /// `render` draws the bar in the place this style gives it.
    pub fn custom(render: RenderScrollbar) -> Self {
        Self {
            render: Some(ScrollbarHook(render)),
            ..Self::default()
        }
    }

    /// Each field of `self`, or of `base` where `self` has none.
    fn over(self, base: Self) -> Self {
        Self {
            placement: self.placement.or(base.placement),
            gutter: self.gutter.or(base.gutter),
            visibility: self.visibility.or(base.visibility),
            thickness: self.thickness.or(base.thickness),
            thumb_thickness: self.thumb_thickness.or(base.thumb_thickness),
            thumb_inset: self.thumb_inset.or(base.thumb_inset),
            thumb_radius: self.thumb_radius.or(base.thumb_radius),
            min_thumb: self.min_thumb.or(base.min_thumb),
            arrows: self.arrows.or(base.arrows),
            render: self.render.or(base.render),
        }
    }
}

const OVERLAY_THICKNESS: f32 = 16.;
const RESERVED_THICKNESS: f32 = 12.;
const RESERVED_MIN_THUMB: f32 = 24.;

/// A style with the inherited fields filled in and scaled; `None` geometry
/// leaves the Kit's own.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Resolved {
    placement: ScrollbarPlacement,
    gutter: ScrollbarGutter,
    visibility: Option<ScrollbarVisibility>,
    thickness: Option<f32>,
    thumb: Option<f32>,
    inset: Option<f32>,
    /// The thumb's width and inset under the pointer or while dragged.
    hover: Option<(f32, f32)>,
    radius: Option<f32>,
    min_thumb: Option<f32>,
    arrows: bool,
}

fn resolve(own: ScrollbarStyle, theme: ScrollbarStyle, scale: f32) -> Resolved {
    let s = own.over(theme);
    let placement = s.placement.unwrap_or_default();
    let reserved = placement == ScrollbarPlacement::Reserved;
    let or_reserved = |v: Option<f32>, default: f32| v.or(reserved.then_some(default));
    let thickness = or_reserved(s.thickness, RESERVED_THICKNESS);
    let track = thickness.unwrap_or(OVERLAY_THICKNESS);
    let thumb = or_reserved(s.thumb_thickness, (track / 2.).round());
    let inset = s.thumb_inset.or(thumb.map(|thumb| (track - thumb) / 2.));
    let hover = thumb
        .zip(inset)
        .map(|(thumb, inset)| ((thumb + 2.).min(track), (inset - 1.).max(0.)));
    let scaled = |v: Option<f32>| v.map(|v| v * scale);
    Resolved {
        placement,
        gutter: s.gutter.unwrap_or_default(),
        visibility: s
            .visibility
            .or(reserved.then_some(ScrollbarVisibility::Always)),
        thickness: scaled(thickness),
        thumb: scaled(thumb),
        inset: scaled(inset),
        hover: hover.map(|(width, inset)| (width * scale, inset * scale)),
        radius: scaled(s.thumb_radius),
        min_thumb: scaled(or_reserved(s.min_thumb, RESERVED_MIN_THUMB)),
        arrows: reserved && s.arrows.unwrap_or(false),
    }
}

/// Sets how a component's scrollbars look; unset fields follow the theme.
pub trait ScrollbarExt: Sized {
    #[doc(hidden)]
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle;

    fn scrollbar(mut self, style: ScrollbarStyle) -> Self {
        *self.scrollbar_style() = style;
        self
    }

    /// [`ScrollbarStyle::classic`], in place of any style set before.
    fn classic_scrollbar(self) -> Self {
        self.scrollbar(ScrollbarStyle::classic())
    }
}

/// Ticks along the vertical track, such as search hits: where each lies as a
/// fraction of the scrollable length, 0 at the top and 1 at the end.
#[derive(Clone)]
pub struct Markers {
    buckets: Vec<usize>,
    tone: Tone,
}

impl Markers {
    /// The ticks as distinct buckets of the track, so thousands of hits
    /// draw as many marks as the track has room for.
    pub fn new(at: impl IntoIterator<Item = f32>, tone: Tone) -> Self {
        let mut buckets: Vec<usize> = at
            .into_iter()
            .filter(|at| at.is_finite())
            .map(|at| (at.clamp(0., 1.) * (MARKER_BUCKETS - 1) as f32).round() as usize)
            .collect();
        buckets.sort_unstable();
        buckets.dedup();
        Self { buckets, tone }
    }

    /// A strip of its own beside the content and its bar, so no tick sits
    /// over text; the ticks span the track, which starts `top` down.
    fn strip(&self, top: Pixels) -> Div {
        let color = palette().tone(self.tone).solid;
        let ticks = div()
            .absolute()
            .top(top)
            .bottom_0()
            .left_0()
            .right_0()
            .children(self.buckets.iter().map(|bucket| {
                div()
                    .absolute()
                    .left(px(1.))
                    .right(px(1.))
                    .top(gpui_kit::relative(*bucket as f32 / MARKER_BUCKETS as f32))
                    .h(px(MARKER_HEIGHT))
                    .rounded(px(1.))
                    .bg(color)
            }));
        let strip = div()
            .relative()
            .flex_none()
            .w(px(MARKER_STRIP))
            .h_full()
            .child(ticks);
        #[cfg(test)]
        let strip = strip.debug_selector(|| "scroll-markers".into());
        strip
    }
}

/// What a component reads its ticks from on each render, and their tone.
pub(crate) type MarkerSource = (Rc<dyn Fn(&App) -> Vec<f32>>, Tone);

/// How finely a track is divided for ticks, and a tick's height.
const MARKER_BUCKETS: usize = 200;
const MARKER_HEIGHT: f32 = 2.;
/// The width reserved beside a bar for its ticks.
const MARKER_STRIP: f32 = 6.;

/// A Kit scroll handle behind one shared type, so a frame can hold either axis.
#[derive(Clone)]
pub(crate) struct Handle {
    inner: Rc<dyn ScrollbarHandle>,
    top: Pixels,
    width: Option<Pixels>,
    step: Option<Pixels>,
    markers: Option<Markers>,
    extent_bar: bool,
}

impl Handle {
    pub fn new(handle: &(impl ScrollbarHandle + Clone)) -> Self {
        Self {
            inner: Rc::new(handle.clone()),
            top: px(0.),
            width: None,
            step: None,
            markers: None,
            extent_bar: false,
        }
    }

    /// Its thumb keeps the 24 px floor, as a long extent needs.
    pub fn extent_bar(self) -> Self {
        Self {
            extent_bar: true,
            ..self
        }
    }

    /// Ticks drawn along a vertical bar.
    pub fn markers(self, markers: Option<Markers>) -> Self {
        Self { markers, ..self }
    }

    /// The viewport starts `top` below the frame, under a fixed header, so
    /// the bar starts there too and its travel matches the scroll range.
    pub fn below(self, top: Pixels) -> Self {
        Self { top, ..self }
    }

    /// The content's own width, for content stretched to fill its viewport,
    /// whose measured width says nothing of whether it overflows.
    pub fn content_width(self, width: Pixels) -> Self {
        Self {
            width: Some(width),
            ..self
        }
    }

    /// How far an arrow click scrolls: the surface's row, the theme's by default.
    pub fn step(self, step: Pixels) -> Self {
        Self {
            step: Some(step),
            ..self
        }
    }

    /// The content's length along `axis`.
    fn extent(&self, axis: Axis) -> Pixels {
        match (axis, self.width) {
            (Axis::Horizontal, Some(width)) => width,
            _ => self.content_size().along(axis),
        }
    }

    /// How far the content reaches past the viewport along `axis`.
    fn overflow(&self, axis: Axis) -> Pixels {
        let (content, viewport) = (self.content_size(), self.viewport_bounds().size);
        (content.along(axis) - viewport.along(axis)).max(px(0.))
    }
}

impl ScrollbarHandle for Handle {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.inner.viewport_bounds()
    }
    fn offset(&self) -> Point<Pixels> {
        self.inner.offset()
    }
    fn set_offset(&self, offset: Point<Pixels>) {
        self.inner.set_offset(offset)
    }
    fn content_size(&self) -> Size<Pixels> {
        self.inner.content_size()
    }
    fn start_drag(&self) {
        self.inner.start_drag()
    }
    fn end_drag(&self) {
        self.inner.end_drag()
    }
}

/// The style `handle`'s bar draws with: an extent bar keeps the 24 px thumb
/// floor where no style sets one, as the Kit's overlay default is taller.
fn bar_style(style: Resolved, handle: &Handle, scale: f32) -> Resolved {
    match (handle.extent_bar, style.min_thumb) {
        (true, None) => Resolved {
            min_thumb: Some(RESERVED_MIN_THUMB * scale),
            ..style
        },
        _ => style,
    }
}

/// A [`ScrollbarHandle`] for a pan and zoom view, which has no GPUI scroll
/// offset: the caller gives the content extent and the viewport, both in
/// view pixels, and sets its origin from the callback whenever a bar moves
/// it. The origin is the content point at the viewport's top left, clamped
/// so the viewport stays inside the extent.
#[derive(Clone)]
pub struct ExtentHandle {
    extent: Size<Pixels>,
    viewport: Size<Pixels>,
    origin: Rc<Cell<Point<Pixels>>>,
    on_origin: Rc<dyn Fn(Point<Pixels>)>,
}

impl ExtentHandle {
    pub fn new(
        extent: Size<Pixels>,
        viewport: Size<Pixels>,
        origin: Point<Pixels>,
        on_origin: impl Fn(Point<Pixels>) + 'static,
    ) -> Self {
        Self {
            extent,
            viewport,
            origin: Rc::new(Cell::new(clamped_origin(origin, extent, viewport))),
            on_origin: Rc::new(on_origin),
        }
    }

    /// The origin given to [`new`](Self::new), or last set by a bar.
    pub fn origin(&self) -> Point<Pixels> {
        self.origin.get()
    }
}

impl ScrollbarHandle for ExtentHandle {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        Bounds::new(Point::default(), self.viewport)
    }
    fn offset(&self) -> Point<Pixels> {
        let origin = self.origin.get();
        point(px(-f32::from(origin.x)), px(-f32::from(origin.y)))
    }
    fn set_offset(&self, offset: Point<Pixels>) {
        let origin = clamped_origin(
            point(px(-f32::from(offset.x)), px(-f32::from(offset.y))),
            self.extent,
            self.viewport,
        );
        if origin != self.origin.get() {
            self.origin.set(origin);
            (self.on_origin)(origin);
        }
    }
    fn content_size(&self) -> Size<Pixels> {
        self.extent
    }
}

/// `origin` kept inside `extent`, per axis, so its viewport never leaves it.
fn clamped_origin(
    origin: Point<Pixels>,
    extent: Size<Pixels>,
    viewport: Size<Pixels>,
) -> Point<Pixels> {
    let axis = |at: Pixels, extent: Pixels, viewport: Pixels| {
        let room = (f32::from(extent) - f32::from(viewport)).max(0.);
        let at = f32::from(at);
        px(if at.is_finite() {
            at.clamp(0., room)
        } else {
            0.
        })
    };
    point(
        axis(origin.x, extent.width, viewport.width),
        axis(origin.y, extent.height, viewport.height),
    )
}

/// Content that scrolls through `vertical`, `horizontal` or both, with the
/// bars `style` and the theme ask for. Fills its parent.
pub(crate) fn frame(
    id: impl Into<ElementId>,
    style: ScrollbarStyle,
    content: impl IntoElement,
    vertical: Option<Handle>,
    horizontal: Option<Handle>,
) -> Div {
    let themed = theme::components().scrollbar;
    let r = resolve(style, themed, theme::spec().ui_scale);
    let render = style.render.or(themed.render);
    let id = id.into();
    let root = div().relative().size_full();
    let ticks = vertical
        .as_ref()
        .and_then(|h| Some(h.markers.as_ref()?.strip(h.top)));
    let framed = match r.placement {
        ScrollbarPlacement::Hidden => root.child(content),
        ScrollbarPlacement::Overlay => {
            let t = px(r.thickness.unwrap_or(OVERLAY_THICKNESS));
            let custom = render.is_some();
            let place = |axis, h: Handle| {
                let top = h.top;
                let style = bar_style(r, &h, theme::spec().ui_scale);
                let bar = Bar::new(&id, axis, h, style, render);
                match axis {
                    _ if !custom => layer().top(top).child(bar),
                    Axis::Vertical => div()
                        .absolute()
                        .top(top)
                        .bottom_0()
                        .right_0()
                        .w(t)
                        .child(bar),
                    Axis::Horizontal => div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(t)
                        .child(bar),
                }
            };
            root.child(content)
                .children(vertical.map(|h| place(Axis::Vertical, h)))
                .children(horizontal.map(|h| place(Axis::Horizontal, h)))
        }
        ScrollbarPlacement::Reserved => root.child(Gutters {
            id,
            style: r,
            render,
            content: content.into_any_element(),
            vertical,
            horizontal,
        }),
    };
    let Some(strip) = ticks else {
        return framed;
    };
    #[cfg(test)]
    let framed = framed.debug_selector(|| "scroll-content".into());
    div()
        .flex()
        .size_full()
        .child(framed.flex_1().min_w_0())
        .child(strip)
}

/// The ids of an axis' gutter and bar.
fn axis_name(axis: Axis) -> (&'static str, &'static str) {
    match axis {
        Axis::Vertical => ("vertical-gutter", "vertical-bar"),
        Axis::Horizontal => ("horizontal-gutter", "horizontal-bar"),
    }
}

fn layer() -> Div {
    div().absolute().inset_0()
}

/// Moves `handle` by `delta` along `axis`, within its range; whether it moved.
fn step(handle: &Handle, axis: Axis, delta: Pixels, window: &mut Window) -> bool {
    let offset = handle.offset();
    let was = offset.along(axis);
    let moved = (was + delta).clamp(-handle.overflow(axis), px(0.));
    if moved != was {
        handle.set_offset(offset.apply_along(axis, |_| moved));
        window.refresh();
    }
    moved != was
}

/// Which `Auto` gutters a frame of `size` needs. Like CSS `overflow: auto`,
/// the vertical is decided first, and again if the horizontal takes room.
fn needed(
    size: Size<Pixels>,
    vertical: Option<&Handle>,
    horizontal: Option<&Handle>,
    t: Pixels,
) -> (bool, bool) {
    let over =
        |h: Option<&Handle>, axis, room: Pixels| h.is_some_and(|h| h.extent(axis) > room + px(0.5));
    let top = vertical.map_or(px(0.), |h| h.top);
    let rows = |less| over(vertical, Axis::Vertical, size.height - top - less);
    let v = rows(px(0.));
    let h = over(
        horizontal,
        Axis::Horizontal,
        size.width - if v { t } else { px(0.) },
    );
    (v || (h && rows(t)), h)
}

/// Content with a gutter beside and below it for each axis that needs one.
#[derive(IntoElement)]
struct Gutters {
    id: ElementId,
    style: Resolved,
    render: Option<ScrollbarHook>,
    content: AnyElement,
    vertical: Option<Handle>,
    horizontal: Option<Handle>,
}

impl RenderOnce for Gutters {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (id, r) = (self.id, self.style);
        let t = px(r.thickness.unwrap_or(RESERVED_THICKNESS));
        let (vertical, horizontal) = (self.vertical, self.horizontal);
        let stable = r.gutter == ScrollbarGutter::Stable;
        let measured = window
            .use_keyed_state((id.clone(), "size"), cx, |_, _| Rc::new(Cell::new(None)))
            .read(cx)
            .clone();
        let need = {
            let (vertical, horizontal) = (vertical.clone(), horizontal.clone());
            move |size| needed(size, vertical.as_ref(), horizontal.as_ref(), t)
        };
        let (v, h) = match (stable, measured.get()) {
            (true, _) => (vertical.is_some(), horizontal.is_some()),
            (false, size) => size.map_or((false, false), &need),
        };
        let gutter = |axis, h: Handle| {
            let arrow = |forward| r.arrows.then(|| Arrow::new(&id, axis, forward, &h, r));
            gutter(&id, axis, &h)
                .when(axis == Axis::Vertical, |g| {
                    g.flex_col().child(div().flex_none().h(h.top))
                })
                .children(arrow(false))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(layer().child(Bar::new(
                            &id,
                            axis,
                            h.clone(),
                            bar_style(r, &h, theme::spec().ui_scale),
                            self.render,
                        ))),
                )
                .children(arrow(true))
        };
        let vertical_gutter = v.then(|| vertical.clone()).flatten();
        let horizontal_gutter = h.then(|| horizontal.clone()).flatten();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                // Hazard: a zero flex basis collapses where height is measured from content (a popover).
                div()
                    .flex()
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    .min_h_0()
                    .child(
                        div()
                            .relative()
                            .flex_grow(1.)
                            .flex_shrink(1.)
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .child(self.content),
                    )
                    .children(vertical_gutter.map(|h| gutter(Axis::Vertical, h).w(t).h_full())),
            )
            .children(horizontal_gutter.map(|h| {
                div()
                    .flex()
                    .flex_none()
                    .h(t)
                    .child(gutter(Axis::Horizontal, h).flex_1().min_w_0().h_full())
                    .when(v, |row| row.child(div().flex_none().w(t)))
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        measured.set(Some(bounds.size));
                        if !stable && need(bounds.size) != (v, h) {
                            window.request_animation_frame();
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

/// A gutter that scrolls `handle` with the wheel over it.
fn gutter(id: &ElementId, axis: Axis, handle: &Handle) -> gpui_kit::Stateful<Div> {
    let handle = handle.clone();
    div()
        .id((id.clone(), axis_name(axis).0))
        .relative()
        .flex()
        .flex_none()
        .on_scroll(move |event: &ScrollEvent, window, cx| {
            let delta = event.delta.pixel_delta(window.line_height());
            let along = match axis {
                Axis::Vertical => delta.y,
                Axis::Horizontal if delta.x != px(0.) => delta.x,
                Axis::Horizontal => delta.y,
            };
            if step(&handle, axis, along, window) {
                cx.stop_propagation();
            }
        })
}

const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(50);
/// A caret's visual centre from its tip side, as a share of its icon box.
const CARET_CENTRE: f32 = 120. / 256.;

macro_rules! caret {
    ($file:literal) => {
        (
            concat!("phosphor-fill/", $file, ".svg"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/phosphor-fill/",
                $file,
                ".svg"
            )),
        )
    };
}

/// Phosphor's filled carets for the step arrows: up, down, left, right.
const CARETS: &[EmbeddedAsset] = &[
    caret!("caret-up-fill"),
    caret!("caret-down-fill"),
    caret!("caret-left-fill"),
    caret!("caret-right-fill"),
];

/// A step button, a square of the gutter's thickness at one end of a reserved
/// bar: a click scrolls one row, holding it repeats.
#[derive(IntoElement)]
struct Arrow {
    id: ElementId,
    axis: Axis,
    forward: bool,
    handle: Handle,
    style: Resolved,
}

impl Arrow {
    fn new(id: &ElementId, axis: Axis, forward: bool, handle: &Handle, style: Resolved) -> Self {
        let end = if forward { "forward" } else { "back" };
        Self {
            id: (ElementId::from((id.clone(), axis_name(axis).0)), end).into(),
            axis,
            forward,
            handle: handle.clone(),
            style,
        }
    }
}

impl RenderOnce for Arrow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let repeat = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<Task<()>>);
        let (axis, forward, handle) = (self.axis, self.forward, self.handle);
        let t = px(self.style.thickness.unwrap_or(RESERVED_THICKNESS));
        let inset = px(self.style.inset.unwrap_or(0.));
        let (path, bytes) = CARETS[match (axis, forward) {
            (Axis::Vertical, false) => 0,
            (Axis::Vertical, true) => 1,
            (Axis::Horizontal, false) => 2,
            (Axis::Horizontal, true) => 3,
        }];
        let caret = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let box_ = caret_bounds(bounds, axis, forward, t, inset, window.scale_factor());
                let color = window.text_style().color;
                let unit = TransformationMatrix::unit();
                window
                    .paint_svg(box_, path.into(), Some(bytes), unit, color, cx)
                    .ok();
            },
        )
        .absolute()
        .inset_0();
        let offset = -handle.offset().along(axis);
        let live = if forward {
            offset < handle.overflow(axis) - px(0.5)
        } else {
            offset > px(0.5)
        };
        let row = handle.step.unwrap_or(px(theme::metrics().row));
        let delta = if forward { -row } else { row };
        let p = palette();
        let stop = repeat.clone();
        div()
            .id(self.id)
            .relative()
            .flex_none()
            .size(t)
            .text_color(if live { p.border_strong } else { p.border })
            .child(caret)
            .when(live, |arrow| {
                arrow
                    .hover(|s| s.text_color(p.faint))
                    .active(|s| s.text_color(p.muted))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        step(&handle, axis, delta, window);
                        let handle = handle.clone();
                        let task = window.spawn(cx, async move |cx| {
                            let mut wait = REPEAT_DELAY;
                            loop {
                                cx.background_executor().timer(wait).await;
                                wait = REPEAT_EVERY;
                                let stepped = cx
                                    .update(|window, _| step(&handle, axis, delta, window))
                                    .unwrap_or(false);
                                if !stepped {
                                    break;
                                }
                            }
                        });
                        repeat.update(cx, |held, _| *held = Some(task));
                    })
                    .on_mouse_up(MouseButton::Left, {
                        let stop = stop.clone();
                        move |_, _, cx| stop.update(cx, |held, _| *held = None)
                    })
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        stop.update(cx, |held, _| *held = None)
                    })
            })
    }
}

/// Where a caret is drawn in an arrow's square `bounds`. Across the gutter it
/// shares the centre the Kit's thumb snaps to on the device's pixels; along
/// it, it sits midway between the gutter's end and the thumb at rest.
fn caret_bounds(
    bounds: Bounds<Pixels>,
    axis: Axis,
    forward: bool,
    t: Pixels,
    inset: Pixels,
    scale: f32,
) -> Bounds<Pixels> {
    let device = |v: Pixels| f32::from(v) * scale;
    let snap = |v: f32| (v.abs() - 0.5).ceil().copysign(v);
    let (across, along) = match axis {
        Axis::Vertical => (bounds.origin.x, bounds.origin.y),
        Axis::Horizontal => (bounds.origin.y, bounds.origin.x),
    };
    let (near, far) = (
        snap(device(across + inset)),
        snap(device(across + t - inset)),
    );
    let overhang = snap(device(inset));
    let size = far - near + overhang * 2.;
    let centre = if forward {
        device(along + t) - device(t + inset) / 2.
    } else {
        device(along) + device(t + inset) / 2.
    };
    let tip = if forward {
        1. - CARET_CENTRE
    } else {
        CARET_CENTRE
    };
    let start = (centre - size * tip).round();
    let (x, y) = match axis {
        Axis::Vertical => (near - overhang, start),
        Axis::Horizontal => (start, near - overhang),
    };
    Bounds::new(point(px(x), px(y)), Size::new(px(size), px(size))).map(|v| v / scale)
}

/// One bar: the Kit's, styled, or the style's own drawing.
#[derive(IntoElement)]
struct Bar {
    id: ElementId,
    axis: Axis,
    handle: Handle,
    style: Resolved,
    render: Option<ScrollbarHook>,
}

impl Bar {
    fn new(
        id: &ElementId,
        axis: Axis,
        handle: Handle,
        style: Resolved,
        render: Option<ScrollbarHook>,
    ) -> Self {
        Self {
            id: (id.clone(), axis_name(axis).1).into(),
            axis,
            handle,
            style,
            render,
        }
    }
}

impl RenderOnce for Bar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let r = self.style;
        let thickness = px(r.thickness.unwrap_or(OVERLAY_THICKNESS));
        if let Some(ScrollbarHook(render)) = self.render {
            if self.handle.overflow(self.axis) <= px(0.5) {
                return div().into_any_element();
            }
            let parts = ScrollbarParts {
                axis: self.axis,
                viewport: self.handle.viewport_bounds().size,
                content: self.handle.content_size(),
                handle: self.handle.inner,
                thickness,
            };
            return render(parts, window, cx);
        }
        // The arrows shorten the track by their two squares; a content
        // shorter by as much keeps the thumb's travel matched to the range.
        let content = self.handle.content_size();
        let arrows = r.arrows.then(|| {
            let along = content.along(self.axis) - thickness * 2.;
            content.apply_along(self.axis, |_| along)
        });
        let set = |v: Option<f32>| v.map(px);
        let hover = |t: ScrollbarThumbStyle| match r.hover {
            Some((width, inset)) => t.width(px(width)).inset(px(inset)),
            None => t,
        };
        Scrollbar::new(&self.handle)
            .id(self.id)
            .axis(self.axis)
            .viewport_from_layout()
            .when_some(r.visibility, |bar, v| bar.mode(v.into()))
            .when_some(arrows, Scrollbar::scroll_size)
            .styles(|s| {
                s.track(|t| t.when_some(set(r.thickness), |t, w| t.width(w)))
                    .thumb(|t| {
                        t.when_some(set(r.thumb), |t, w| t.width(w))
                            .when_some(set(r.inset), |t, v| t.inset(v))
                            .when_some(set(r.radius), |t, v| t.radius(v))
                            .when_some(set(r.min_thumb), |t, v| t.min_length(v))
                    })
                    .thumb_hover(hover)
                    .thumb_active(hover)
            })
            .into_any_element()
    }
}

/// An application's own scrolling content, in the frame graphite's
/// components draw their bars through. It fills its parent; the content does
/// the scrolling, tracked by the handles given here.
#[derive(IntoElement)]
pub struct ScrollFrame {
    id: ElementId,
    content: AnyElement,
    vertical: Option<Handle>,
    horizontal: Option<Handle>,
    step: Option<Pixels>,
    markers: Option<MarkerSource>,
    scrollbar: ScrollbarStyle,
}

impl ScrollFrame {
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
            vertical: None,
            horizontal: None,
            step: None,
            markers: None,
            scrollbar: ScrollbarStyle::default(),
        }
    }

    /// A bar for `handle`, which scrolls the content up and down.
    pub fn vertical(mut self, handle: &(impl ScrollbarHandle + Clone + 'static)) -> Self {
        self.vertical = Some(Handle::new(handle));
        self
    }

    /// A bar for an extent handle, which moves a pan and zoom view up and down.
    pub fn vertical_extent(mut self, handle: &ExtentHandle) -> Self {
        self.vertical = Some(Handle::new(handle).extent_bar());
        self
    }

    /// Ticks along the vertical bar, such as search hits, from `at` on each
    /// render.
    pub fn markers(mut self, at: impl Fn(&App) -> Vec<f32> + 'static, tone: Tone) -> Self {
        self.markers = Some((Rc::new(at), tone));
        self
    }

    /// A bar for `handle`, which scrolls the content sideways.
    pub fn horizontal(mut self, handle: &(impl ScrollbarHandle + Clone + 'static)) -> Self {
        self.horizontal = Some(Handle::new(handle));
        self
    }

    /// A bar for an extent handle, which moves a pan and zoom view sideways.
    pub fn horizontal_extent(mut self, handle: &ExtentHandle) -> Self {
        self.horizontal = Some(Handle::new(handle).extent_bar());
        self
    }

    /// How far an arrow click scrolls; the theme's row by default.
    pub fn step(mut self, step: Pixels) -> Self {
        self.step = Some(step);
        self
    }
}

impl ScrollbarExt for ScrollFrame {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl RenderOnce for ScrollFrame {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let step = self.step;
        let markers = self.markers.map(|(at, tone)| Markers::new(at(cx), tone));
        let with_step = |h: Handle| match step {
            Some(step) => h.step(step),
            None => h,
        };
        let vertical = self.vertical.map(|h| h.markers(markers));
        frame(
            self.id,
            self.scrollbar,
            self.content,
            vertical.map(with_step),
            self.horizontal.map(with_step),
        )
    }
}

/// A column of `content` that fills the remaining height and scrolls.
/// The content's size, limits and flex sizing apply to the area.
#[derive(IntoElement)]
pub struct ScrollArea {
    id: ElementId,
    content: Div,
    scrollbar: ScrollbarStyle,
}

/// Fill the remaining height with a scrolling column of `content`.
pub fn scroll_area(id: impl Into<ElementId>, content: Div) -> ScrollArea {
    ScrollArea {
        id: id.into(),
        content,
        scrollbar: ScrollbarStyle::default(),
    }
}

impl ScrollbarExt for ScrollArea {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl RenderOnce for ScrollArea {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let handle = window
            .use_keyed_state(id.clone(), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let style = self.content.style();
        let outer = StyleRefinement {
            size: style.size.clone(),
            min_size: style.min_size.clone(),
            max_size: style.max_size.clone(),
            flex_grow: style.flex_grow,
            flex_shrink: style.flex_shrink,
            flex_basis: style.flex_basis,
            align_self: style.align_self,
            ..Default::default()
        };
        style.max_size.height = None;
        let area = div()
            .id((id.clone(), "area"))
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&handle)
            .lock_scroll_axis()
            .child(
                self.content
                    .id((id.clone(), "content"))
                    .flex_none()
                    .h_auto()
                    .min_h_full(),
            );
        div()
            .id(id.clone())
            .size_full()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .refine_style(&outer)
            .flex()
            .flex_col()
            .child(
                frame(
                    id.clone(),
                    self.scrollbar,
                    ScrollBounce::new((id, "bounce"), &handle, area),
                    Some(Handle::new(&handle)),
                    None,
                )
                .flex_1()
                .min_h_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Column, List, Table, TableRow, TableState, VirtualListState, VirtualRow};
    use ScrollbarPlacement::{Overlay, Reserved};
    use ScrollbarVisibility::{Always, OnHover};
    use gpui_kit::base::ElementExt;
    use gpui_kit::{
        AppContext, Context, Entity, Modifiers, MouseButton, Render, ScrollDelta, TestAppContext,
        UniformListScrollHandle, VisualTestContext, point,
    };

    const W: f32 = 400.;
    const H: f32 = 300.;
    const ROW: f32 = 20.;

    #[test]
    fn markers_clamp_to_the_track_and_share_a_bucket_when_close() {
        let buckets = |at: Vec<f32>| Markers::new(at, Tone::Warning).buckets;
        let last = MARKER_BUCKETS - 1;
        for (at, expected) in [
            (vec![], vec![]),
            (vec![0., 0.0001, 0.0002], vec![0]),
            (vec![1., -3., 7., f32::NAN], vec![0, last]),
            (vec![0.5, 0.25, 0.5], vec![50, 100]),
        ] {
            assert_eq!(buckets(at.clone()), expected, "{at:?}");
        }
    }

    #[test]
    fn an_extent_origin_stays_inside_and_maps_back_through_offset() {
        use std::cell::RefCell;
        let extent = Size::new(px(1000.), px(600.));
        let viewport = Size::new(px(400.), px(300.));
        for (given, expected) in [
            (point(px(0.), px(0.)), point(px(0.), px(0.))),
            (point(px(100.), px(50.)), point(px(100.), px(50.))),
            (point(px(600.), px(300.)), point(px(600.), px(300.))),
            (point(px(900.), px(900.)), point(px(600.), px(300.))),
            (point(px(-5.), px(-5.)), point(px(0.), px(0.))),
            (
                point(px(f32::INFINITY), px(f32::NAN)),
                point(px(0.), px(0.)),
            ),
        ] {
            assert_eq!(
                clamped_origin(given, extent, viewport),
                expected,
                "origin {given:?} in {extent:?} by {viewport:?}"
            );
        }
        let fitted = ExtentHandle::new(viewport, extent, point(px(9.), px(9.)), |_| {});
        assert_eq!(
            fitted.origin(),
            Point::default(),
            "a viewport covering the extent pins the origin"
        );
        assert_eq!(fitted.offset(), Point::default());

        let seen = Rc::new(RefCell::new(Vec::new()));
        let reported = seen.clone();
        let handle = ExtentHandle::new(extent, viewport, point(px(100.), px(50.)), move |origin| {
            reported.borrow_mut().push(origin)
        });
        assert_eq!(handle.content_size(), extent);
        assert_eq!(handle.viewport_bounds().size, viewport);
        // The offset delta and the origin delta are exact inverses, per axis.
        handle.set_offset(point(px(-160.), px(-80.)));
        assert_eq!(handle.origin(), point(px(160.), px(80.)));
        assert_eq!(handle.offset(), point(px(-160.), px(-80.)));
        handle.set_offset(point(px(-160.), px(-80.)));
        handle.set_offset(point(px(10.), px(-9999.)));
        assert_eq!(handle.origin(), point(px(0.), px(300.)));
        assert_eq!(
            *seen.borrow(),
            [point(px(160.), px(80.)), point(px(0.), px(300.))],
            "only changes reach the callback"
        );
    }

    #[test]
    fn an_extent_bar_keeps_the_thumb_floor_where_no_style_sets_one() {
        let handle = ExtentHandle::new(
            Size::new(px(1000.), px(1000.)),
            Size::new(px(100.), px(100.)),
            Point::default(),
            |_| {},
        );
        let kit = resolve(ScrollbarStyle::default(), ScrollbarStyle::default(), 1.);
        assert_eq!(kit.min_thumb, None);
        let extent = Handle::new(&handle).extent_bar();
        assert_eq!(
            bar_style(kit, &extent, 1.).min_thumb,
            Some(RESERVED_MIN_THUMB)
        );
        assert_eq!(
            bar_style(kit, &extent, 2.).min_thumb,
            Some(RESERVED_MIN_THUMB * 2.)
        );
        let plain = Handle::new(&handle);
        assert_eq!(
            bar_style(kit, &plain, 1.).min_thumb,
            None,
            "existing bars keep the Kit floor"
        );
        let own = Resolved {
            min_thumb: Some(40.),
            ..kit
        };
        assert_eq!(
            bar_style(own, &extent, 1.).min_thumb,
            Some(40.),
            "an explicit floor wins"
        );
    }

    #[test]
    fn styles_resolve_over_the_theme() {
        let none = ScrollbarStyle::default();
        let reserved = ScrollbarStyle {
            placement: Some(Reserved),
            ..none
        };
        let kit = Resolved {
            placement: Overlay,
            gutter: ScrollbarGutter::Auto,
            visibility: None,
            thickness: None,
            thumb: None,
            inset: None,
            hover: None,
            radius: None,
            min_thumb: None,
            arrows: false,
        };
        let gutter = Resolved {
            placement: Reserved,
            visibility: Some(Always),
            thickness: Some(12.),
            thumb: Some(6.),
            inset: Some(3.),
            hover: Some((8., 2.)),
            min_thumb: Some(24.),
            ..kit
        };
        let arrows = ScrollbarStyle {
            arrows: Some(true),
            ..none
        };
        for (name, own, themed, scale, expected) in [
            ("defaults are the Kit's", none, none, 1., kit),
            ("arrows need a gutter", arrows, none, 1., kit),
            ("reserved shows always", reserved, none, 1., gutter),
            (
                "an explicit visibility wins",
                ScrollbarStyle {
                    visibility: Some(OnHover),
                    ..reserved
                },
                none,
                1.,
                Resolved {
                    visibility: Some(OnHover),
                    ..gutter
                },
            ),
            (
                "the theme's style is inherited",
                none,
                ScrollbarStyle::classic(),
                1.,
                gutter,
            ),
            (
                "arrows from the theme",
                reserved,
                arrows,
                1.,
                Resolved {
                    arrows: true,
                    ..gutter
                },
            ),
            (
                "a component overrides the theme",
                ScrollbarStyle {
                    placement: Some(Overlay),
                    ..none
                },
                ScrollbarStyle::classic(),
                1.,
                Resolved {
                    visibility: Some(Always),
                    ..kit
                },
            ),
            (
                "a thicker track keeps the thumb centred",
                ScrollbarStyle {
                    thickness: Some(16.),
                    ..reserved
                },
                none,
                1.,
                Resolved {
                    thickness: Some(16.),
                    thumb: Some(8.),
                    inset: Some(4.),
                    hover: Some((10., 3.)),
                    ..gutter
                },
            ),
            (
                "sizes follow ui_scale",
                reserved,
                none,
                2.,
                Resolved {
                    thickness: Some(24.),
                    thumb: Some(12.),
                    inset: Some(6.),
                    hover: Some((16., 4.)),
                    min_thumb: Some(48.),
                    ..gutter
                },
            ),
        ] {
            assert_eq!(resolve(own, themed, scale), expected, "{name}");
        }
    }

    #[test]
    fn a_caret_shares_the_snapped_thumb_centre() {
        // The thumb's edges as the renderer snaps them, rounding half to zero.
        for (x, t, inset, thumb_centre) in [
            (100., 12., 3., 106.),
            (861., 18., 4.5, 869.5),
            (861.3, 18., 4.5, 870.5),
        ] {
            let bounds = Bounds::new(point(px(x), px(0.)), Size::new(px(t), px(t)));
            let caret = caret_bounds(bounds, Axis::Vertical, false, px(t), px(inset), 1.);
            assert_eq!(caret.center().x, px(thumb_centre), "at {x} in a {t} gutter");
        }
    }

    #[derive(Clone)]
    struct Content(f32, f32);

    impl ScrollbarHandle for Content {
        fn viewport_bounds(&self) -> Bounds<Pixels> {
            Bounds::default()
        }
        fn offset(&self) -> Point<Pixels> {
            Point::default()
        }
        fn set_offset(&self, _: Point<Pixels>) {}
        fn content_size(&self) -> Size<Pixels> {
            Size::new(px(self.0), px(self.1))
        }
    }

    #[test]
    fn auto_gutters_decide_the_vertical_first() {
        let size = Size::new(px(100.), px(100.));
        for (width, height, own, expected) in [
            (50., 50., None, (false, false)),
            (50., 150., None, (true, false)),
            (95., 95., None, (false, false)),
            (95., 150., None, (true, true)),
            (150., 95., None, (true, true)),
            (150., 50., None, (false, true)),
            (100., 150., Some(80.), (true, false)),
        ] {
            let handle = Handle::new(&Content(width, height));
            let sideways = own.map_or(handle.clone(), |own| handle.clone().content_width(px(own)));
            let got = needed(size, Some(&handle), Some(&sideways), px(10.));
            assert_eq!(
                got, expected,
                "content {width} by {height}, its own width {own:?}"
            );
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Surface {
        List,
        Frame,
        Virtual,
        Table,
    }

    struct Probe {
        surface: Surface,
        style: ScrollbarStyle,
        rows: usize,
        list: UniformListScrollHandle,
        virtual_list: Entity<VirtualListState>,
        table: Entity<TableState<usize>>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (style, rows) = (self.style, self.rows);
            let body = match self.surface {
                Surface::List => List::uniform("list", rows, &self.list, |range, _, _| {
                    range.map(|_| div().h(px(ROW)).into_any_element()).collect()
                })
                .scrollbar(style)
                .into_any_element(),
                Surface::Frame => ScrollFrame::new(
                    "frame",
                    gpui_kit::uniform_list("rows", rows, |range, _, _| {
                        range.map(|_| div().h(px(ROW))).collect()
                    })
                    .track_scroll(&self.list)
                    .size_full(),
                )
                .vertical(&self.list)
                .scrollbar(style)
                .into_any_element(),
                Surface::Virtual => self.virtual_list.clone().into_any_element(),
                Surface::Table => Table::new("table", &self.table)
                    .columns((0..3).map(|at| Column::new(format!("c{at}"), "Column").width(300.)))
                    .rows((0..rows).collect::<Vec<_>>(), |range, _, _| {
                        range
                            .map(|_| TableRow::new().cell("a").cell("b").cell("c"))
                            .collect()
                    })
                    .scrollbar(style)
                    .into_any_element(),
            };
            div().w(px(W)).h(px(H)).flex().flex_col().child(body)
        }
    }

    fn probe(
        surface: Surface,
        style: ScrollbarStyle,
        rows: usize,
        cx: &mut TestAppContext,
    ) -> (Entity<Probe>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let virtual_list = cx.new(|cx| {
                let mut list = VirtualListState::new("virtual").scrollbar(style);
                list.set_rows(
                    (0..rows)
                        .map(|_| VirtualRow::new(ROW, |_, _| div()))
                        .collect(),
                    cx,
                );
                list
            });
            Probe {
                surface,
                style,
                rows,
                list: UniformListScrollHandle::new(),
                virtual_list,
                table: cx.new(|cx| TableState::new(window, cx)),
            }
        });
        // An `Auto` gutter follows the frame before; a change asks for another.
        cx.update(|window, cx| window.draw(cx).clear(cx));
        while cx.update(|window, cx| window.simulate_next_frame(cx)) > 0 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        (view, cx)
    }

    #[gpui_kit::test]
    fn a_gutter_that_goes_stale_asks_for_a_frame(cx: &mut TestAppContext) {
        let (view, cx) = probe(Surface::List, ScrollbarStyle::classic(), 3, cx);
        view.update(cx, |probe, cx| {
            probe.rows = 100;
            cx.notify()
        });
        let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(asked > 0, "the frame that overflowed asks for another");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(viewport(&view, cx).width, px(W - RESERVED_THICKNESS));
    }

    /// The viewport the content is laid out in: a list's, or a table's columns.
    fn viewport(view: &Entity<Probe>, cx: &mut VisualTestContext) -> Size<Pixels> {
        view.update(cx, |probe, cx| match probe.surface {
            Surface::List | Surface::Frame => probe.list.viewport_bounds().size,
            Surface::Virtual => probe.virtual_list.read(cx).scroll.viewport_bounds().size,
            Surface::Table => probe.table.read(cx).h_scroll.viewport_bounds().size,
        })
    }

    #[gpui_kit::test]
    fn gutters_take_room_from_the_viewport_only_when_reserved(cx: &mut TestAppContext) {
        let stable = ScrollbarStyle {
            gutter: Some(ScrollbarGutter::Stable),
            ..ScrollbarStyle::classic()
        };
        let classic = ScrollbarStyle::classic();
        let (full, less) = (W, W - RESERVED_THICKNESS);
        for (surface, style, rows, expected) in [
            (Surface::List, ScrollbarStyle::default(), 100, (full, H)),
            (Surface::List, ScrollbarStyle::hidden(), 100, (full, H)),
            (Surface::List, classic, 100, (less, H)),
            (Surface::List, classic, 3, (full, H)),
            (Surface::List, stable, 3, (less, H)),
            (Surface::Frame, classic, 100, (less, H)),
            (Surface::Frame, classic, 3, (full, H)),
            (Surface::Virtual, classic, 100, (less, H)),
            (Surface::Virtual, classic, 3, (full, H)),
            (Surface::Table, ScrollbarStyle::default(), 100, (full, H)),
            (Surface::Table, classic, 100, (less, H - RESERVED_THICKNESS)),
        ] {
            let (view, cx) = probe(surface, style, rows, cx);
            let got = viewport(&view, cx);
            assert_eq!(
                (f32::from(got.width), f32::from(got.height)),
                expected,
                "{surface:?} {style:?} with {rows} rows"
            );
        }
    }

    fn handle(view: &Entity<Probe>, axis: Axis, cx: &mut VisualTestContext) -> Handle {
        view.update(cx, |probe, cx| match (probe.surface, axis) {
            (Surface::Table, Axis::Vertical) => Handle::new(&probe.table.read(cx).scroll),
            (Surface::Table, Axis::Horizontal) => Handle::new(&probe.table.read(cx).h_scroll),
            _ => Handle::new(&probe.list),
        })
    }

    /// The offset along `axis` and how far it can go.
    fn scrolled(view: &Entity<Probe>, axis: Axis, cx: &mut VisualTestContext) -> (f32, f32) {
        let h = handle(view, axis, cx);
        (
            f32::from(h.offset().along(axis)),
            f32::from(h.overflow(axis)),
        )
    }

    #[gpui_kit::test]
    fn a_reserved_bar_drags_and_its_gutter_takes_the_wheel(cx: &mut TestAppContext) {
        let header = theme::components().table.row;
        let classic = ScrollbarStyle::classic();
        let arrows = ScrollbarStyle {
            arrows: Some(true),
            ..classic
        };
        let t = RESERVED_THICKNESS;
        for (surface, style, top, arrow) in [
            (Surface::List, classic, 0., 0.),
            (Surface::Table, classic, header, 0.),
            (Surface::List, arrows, 0., t),
        ] {
            let (view, cx) = probe(surface, style, 200, cx);
            let h = handle(&view, Axis::Vertical, cx);
            // The Kit's geometry: half the thumb's travel is half the range.
            let track = f32::from(h.viewport_bounds().size.height) - 2. * arrow;
            let content = f32::from(h.content_size().height) - 2. * arrow;
            let travel = track - (track * track / content).max(RESERVED_MIN_THUMB);
            let (x, y) = (W - t / 2., top + arrow + 10.);
            let (thumb, half) = (point(px(x), px(y)), point(px(x), px(y + travel / 2.)));
            let end = point(px(x), px(H));
            cx.simulate_mouse_move(thumb, None, Modifiers::default());
            cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(half, MouseButton::Left, Modifiers::default());
            let (offset, range) = scrolled(&view, Axis::Vertical, cx);
            assert!(
                (offset + range / 2.).abs() < 0.01,
                "{surface:?}: halfway, {offset}"
            );
            cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            let offset = scrolled(&view, Axis::Vertical, cx).0;
            assert_eq!(offset, -range, "{surface:?}: dragged to the end");

            cx.simulate_event(ScrollEvent {
                position: point(px(x), px(H / 2.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(100.))),
                ..Default::default()
            });
            let back = scrolled(&view, Axis::Vertical, cx).0;
            assert_eq!(back, 100. - range, "{surface:?}: the wheel over the gutter");
        }
    }

    #[gpui_kit::test]
    fn an_arrow_steps_one_row(cx: &mut TestAppContext) {
        let style = ScrollbarStyle {
            arrows: Some(true),
            ..ScrollbarStyle::classic()
        };
        let table_row = theme::components().table.row;
        let (t, mid) = (RESERVED_THICKNESS, RESERVED_THICKNESS / 2.);
        for (surface, axis, row, back, forward) in [
            (
                Surface::List,
                Axis::Vertical,
                ROW,
                (W - mid, mid),
                (W - mid, H - mid),
            ),
            (
                Surface::Table,
                Axis::Horizontal,
                table_row,
                (mid, H - mid),
                (W - t - mid, H - mid),
            ),
        ] {
            let (view, cx) = probe(surface, style, 200, cx);
            for ((x, y), expected) in [
                (back, 0.),
                (forward, -row),
                (forward, -2. * row),
                (back, -row),
            ] {
                let at = point(px(x), px(y));
                cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
                cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
                let offset = scrolled(&view, axis, cx).0;
                assert_eq!(offset, expected, "{surface:?}: a click at {x}, {y}");
            }
        }
    }

    struct ExtentProbe {
        origin: Rc<Cell<Point<Pixels>>>,
    }

    impl Render for ExtentProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let origin = self.origin.clone();
            let reported = origin.clone();
            let handle = ExtentHandle::new(
                Size::new(px(EXTENT_W), px(EXTENT_H)),
                Size::new(px(W), px(H)),
                origin.get(),
                move |origin| reported.set(origin),
            );
            div()
                .w(px(W))
                .h(px(H))
                .flex()
                .flex_col()
                .child(
                    div().flex_1().min_h_0().child(
                        ScrollFrame::new("extent", div().size_full())
                            .vertical_extent(&handle)
                            .horizontal_extent(&handle)
                            .scrollbar(ScrollbarStyle {
                                visibility: Some(Always),
                                ..ScrollbarStyle::default()
                            }),
                    ),
                )
                .into_any_element()
        }
    }

    const EXTENT_W: f32 = 1200.;
    const EXTENT_H: f32 = 30000.;

    #[gpui_kit::test]
    fn an_extent_bar_drag_maps_pointer_travel_back_to_the_origin(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let origin = Rc::new(Cell::new(Point::default()));
        let held = origin.clone();
        let (_, cx) = cx.add_window_view(move |_, _| ExtentProbe { origin: held });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // The fraction thumb is 3 px here, so the 24 px floor gives the
        // travel; halfway down the travel halves the scrollable range.
        let travel = H - RESERVED_MIN_THUMB;
        let grab = point(px(W - OVERLAY_THICKNESS / 2.), px(10.));
        let halfway = point(px(W - OVERLAY_THICKNESS / 2.), px(10. + travel / 2.));
        let range = EXTENT_H - H;
        cx.simulate_mouse_move(grab, None, Modifiers::default());
        cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(halfway, MouseButton::Left, Modifiers::default());
        assert!(
            (f32::from(origin.get().y) - range / 2.).abs() < 0.01,
            "halfway down the travel, origin {}",
            f32::from(origin.get().y)
        );
        let end = point(px(W - OVERLAY_THICKNESS / 2.), px(H));
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        assert_eq!(
            f32::from(origin.get().y),
            range,
            "dragged to the end of the extent"
        );
    }

    #[gpui_kit::test]
    fn a_scroll_area_takes_its_content_s_limits(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let height = Rc::new(Cell::new(px(0.)));
        let measured = height.clone();
        let (_, cx) = cx.add_window_view(move |_, _| {
            let measured = measured.clone();
            Fit(Box::new(move || {
                let measured = measured.clone();
                div().w(px(W)).flex().flex_col().child(
                    div()
                        .child(scroll_area(
                            "area",
                            div()
                                .max_h(px(100.))
                                .children((0..20).map(|_| div().h(px(ROW)))),
                        ))
                        .on_prepaint(move |bounds, _, _| measured.set(bounds.size.height)),
                )
            }))
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(height.get(), px(100.));
    }

    struct Fit(Box<dyn Fn() -> Div>);

    impl Render for Fit {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            (self.0)()
        }
    }

    #[gpui_kit::test]
    fn a_theme_visibility_reaches_kit_scrollbars(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::update(cx, |spec| {
                spec.components.scrollbar.visibility = Some(Always)
            });
            let mode = |cx: &App| gpui_kit::base::Theme::global(cx).scrollbar.mode();
            assert_eq!(mode(cx), ScrollbarMode::Always);
            theme::update(cx, |spec| spec.components.scrollbar.visibility = None);
            let system = if cx.should_auto_hide_scrollbars() {
                ScrollbarMode::Scrolling
            } else {
                ScrollbarMode::Hover
            };
            assert_eq!(mode(cx), system);
        });
    }
}
