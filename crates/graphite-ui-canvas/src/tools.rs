use crate::drawing::{Drawing, Painter};
use crate::edit::{EditKind, EditRequest, HandleSpot, box_scale, constrain_world};
use crate::geom::WorldRect;
use crate::item::{HandleCursor, Proposal};
use crate::paint::{Length, Paint, ShapeStyle, Stroke, Token};
use crate::region::SelectRegion;
use crate::segments::SEGMENT_KINDS;
use crate::snapping::{ANGLE, EDGE, SPACING};
use crate::state::{CanvasEvent, CanvasState, ItemKey, Pick, Space2d};
use glam::{DAffine2, DVec2};
use graphite_ui::strings::Text;
use graphite_ui_view::{
    Button, Containment, Flow, Modifiers, Phase, SelectGesture, SelectOp, SnapKind, Snapped, Tool,
    ToolEvent, TriggerKind, View2d, ViewInput, actions,
};
use std::time::Instant;

/// The id of the binding that duplicates what an Alt-drag moves.
pub const DUPLICATE: &str = "canvas.duplicate";

/// The corners of a box dragged from `from` to `to`, in drag order.
fn box_corners(from: DVec2, to: DVec2) -> [DVec2; 4] {
    [from, DVec2::new(to.x, from.y), to, DVec2::new(from.x, to.y)]
}

/// The rubber band of a box drag: solid rightwards, dashed leftwards when
/// containment is directional.
pub(crate) fn box_overlay(from: DVec2, to: DVec2, dashed: bool, cx: &CanvasState) -> Drawing {
    region_overlay(&box_corners(from, to), dashed, true, cx)
}

/// Self-crossings of a lasso beyond which its fill is left out: filling
/// costs about the square of them each frame.
const MOST_CROSSINGS: usize = 256;

/// A box or lasso outline of screen points, closed back to the first: an
/// accent line, solid or dashed, over an accent fill at 8% when `filled`.
pub(crate) fn region_overlay(
    screen: &[DVec2],
    dashed: bool,
    filled: bool,
    cx: &CanvasState,
) -> Drawing {
    let world: Vec<DVec2> = screen.iter().map(|p| cx.to_world(*p)).collect();
    let mut painter = Painter::new();
    let stroke = Stroke::new(Token::Accent, Length::Pixels(1.));
    let fill = ShapeStyle::filled(Paint::Faded(Token::Accent, 0.08));
    if !dashed {
        let style = if filled {
            fill.stroke(stroke)
        } else {
            ShapeStyle::stroked(stroke)
        };
        painter.polygon(&world, &style);
        return painter.finish();
    }
    if filled {
        painter.polygon(&world, &fill);
    }
    // The dashes run on around corners, as one pattern along the outline.
    let dash = 4.;
    let mut phase = 0f64;
    for i in 0..screen.len() {
        let (a, b) = (screen[i], screen[(i + 1) % screen.len()]);
        let length = a.distance(b);
        let mut at = 0.;
        while at < length {
            let into = phase % (dash * 2.);
            let end = (at
                + if into < dash {
                    dash - into
                } else {
                    dash * 2. - into
                })
            .min(length);
            if into < dash {
                let lerp = |t: f64| cx.to_world(a.lerp(b, t / length));
                painter.line(lerp(at), lerp(end), &stroke);
            }
            phase += end - at;
            at = end;
        }
    }
    painter.finish()
}

pub(crate) use crate::snapping::snap_marks;

/// What an armed tool does once it finishes a shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolMode {
    /// Back to the default tool, with the new item selected.
    Once,
    /// Stays armed for the next shape.
    #[default]
    Sticky,
}

/// Marks that ride beside the pointer while a tool is armed: a dot of the
/// colour it draws in, and a ghost of what a click would place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolCursor {
    pub dot: Option<Paint>,
    /// Drawn in world units with its origin at the pointer's world point.
    pub ghost: Option<std::sync::Arc<Drawing>>,
}

impl ToolCursor {
    pub fn dot(colour: impl Into<Paint>) -> Self {
        Self {
            dot: Some(colour.into()),
            ghost: None,
        }
    }
    pub fn ghost(drawing: Drawing) -> Self {
        Self {
            dot: None,
            ghost: Some(std::sync::Arc::new(drawing)),
        }
    }
    pub fn with_dot(mut self, colour: impl Into<Paint>) -> Self {
        self.dot = Some(colour.into());
        self
    }
}

/// What a press on the select tool turns into once it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    /// Not yet past the threshold.
    Waiting,
    Box,
    Lasso,
    Move {
        by: DVec2,
        speed: Option<f64>,
    },
    Handle {
        to: DVec2,
        modifiers: Modifiers,
        speed: Option<f64>,
    },
    Scale {
        about: DVec2,
        factor: DVec2,
    },
}

struct Press {
    start: DVec2,
    modifiers: Modifiers,
    clicks: usize,
    pick: Option<Pick>,
    handle: Option<HandleSpot>,
    /// The press already applied its selection change.
    selected: bool,
    duplicate: bool,
    /// A marquee binding started it: these modifiers chose it, not the policy.
    marquee: Option<Modifiers>,
    /// The lasso's modifiers, when it started on empty space holding them.
    lasso: Option<Modifiers>,
    grab: Grab,
    /// The press point and, for a lasso, the points drawn since, in world units.
    outline: Vec<DVec2>,
    /// How often the lasso drawn so far crosses itself, its closing line aside.
    crossings: usize,
    /// Where a box or lasso was last swept to, the view then and the
    /// world area it covered.
    swept: Option<(DVec2, View2d, WorldRect)>,
    /// The last drag sample in world units, timed for its speed.
    last: Option<(DVec2, Instant)>,
}

/// Click to select, drag items, handles or the selection box, Alt-drag to
/// duplicate, and drag on empty space for a box, with the canvas's selection
/// policy and containment; with [`Self::lasso`], a modifier drag on empty
/// space draws a lasso instead. Boxes and lassos select by what items draw
/// and, with [`Self::preview`], show live what a release would select. A
/// drag the preset binds to something else (a map's left drag) is left to
/// the bindings.
pub struct SelectTool {
    press: Option<Press>,
    /// Pixels a press moves before it becomes a drag.
    pub threshold: f64,
    /// Items move when dragged; off leaves drags on items to the bindings.
    pub move_items: bool,
    lasso: Option<Modifiers>,
    preview: bool,
}

impl Default for SelectTool {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectTool {
    pub fn new() -> Self {
        Self {
            press: None,
            threshold: 3.,
            move_items: true,
            lasso: None,
            preview: false,
        }
    }
    /// A drag from empty space holding `modifiers` (and maybe the policy's)
    /// draws a freehand lasso, closed back to the press point.
    pub fn lasso(mut self, modifiers: Modifiers) -> Self {
        self.lasso = Some(modifiers);
        self
    }
    /// Keeps `CanvasState::preview` as the selection a box or lasso release
    /// would leave, drawn as the selection tint without handles.
    pub fn preview(mut self, preview: bool) -> Self {
        self.preview = preview;
        self
    }

    fn down(
        &mut self,
        position: DVec2,
        modifiers: Modifiers,
        clicks: usize,
        cx: &mut CanvasState,
    ) -> Flow {
        let handle = cx.handle_at(position);
        let binding = cx
            .binding(TriggerKind::Drag(Button::Left), modifiers)
            .map(|b| {
                (
                    b.action.clone(),
                    b.trigger.held.is_some(),
                    b.trigger.modifiers,
                )
            });
        let pick = cx.pick(position).filter(|p| cx.is_selectable(p.key()));
        let marquee = match &binding {
            Some((id, _, mods)) if id == actions::MARQUEE => Some(*mods),
            _ => None,
        };
        let duplicate = matches!(&binding, Some((id, _, _)) if id == DUPLICATE);
        let lasso = self.lasso.filter(|m| {
            handle.is_none() && pick.is_none() && without(*m, modifiers) == Modifiers::NONE
        });
        if handle.is_none() && marquee.is_none() && !duplicate && lasso.is_none() {
            let on_item = pick.is_some() && self.move_items && modifiers == Modifiers::NONE;
            if let Some((_, held, _)) = &binding
                && (*held || !on_item)
            {
                return Flow::Pass;
            }
        }
        let mut press = Press {
            start: position,
            modifiers,
            clicks,
            pick: pick.filter(|_| marquee.is_none()),
            handle,
            selected: false,
            duplicate,
            marquee,
            lasso,
            grab: Grab::Waiting,
            outline: vec![cx.to_world(position)],
            crossings: 0,
            swept: None,
            last: Some((cx.to_world(position), Instant::now())),
        };
        if handle.is_none()
            && let Some(pick) = press.pick
            && !cx.selection().contains(pick.key())
        {
            let op = cx.selection_policy.op(modifiers, &SelectGesture::Click);
            cx.select(op, &cx.unit(pick.key()));
            press.selected = true;
        }
        let lifts = match (handle, press.pick) {
            (Some(spot), _) => spot
                .item
                .map_or_else(|| self.editable_selection(cx), |k| vec![k]),
            // A linked child dragged on its own moves alone.
            (None, Some(pick))
                if self.move_items
                    && cx.link_of(pick.key()).is_some()
                    && cx.is_editable(pick.key()) =>
            {
                vec![pick.key()]
            }
            (None, Some(_)) if self.move_items => self.editable_selection(cx),
            _ => Vec::new(),
        };
        cx.lift(&lifts);
        self.press = Some(press);
        Flow::Consumed
    }

    fn editable_selection(&self, cx: &CanvasState) -> Vec<ItemKey> {
        let rows: Vec<ItemKey> = cx.selection().rows().iter().copied().collect();
        if rows.iter().all(|k| cx.is_editable(*k)) {
            rows
        } else {
            Vec::new()
        }
    }

    fn drag(&mut self, position: DVec2, modifiers: Modifiers, cx: &mut CanvasState) {
        let Some(press) = &mut self.press else {
            return;
        };
        let (sample, now) = (cx.to_world(position), Instant::now());
        let speed = press
            .last
            .and_then(|(at, t)| drag_speed(at, t, sample, now));
        press.last = Some((sample, now));
        if press.grab == Grab::Waiting {
            if press.start.distance(position) < self.threshold.max(1.) {
                return;
            }
            let lifted = !cx.lifted().is_empty();
            press.grab = match (press.handle, press.pick) {
                (Some(spot), _) if lifted => {
                    cx.prepare_snapping(spot.handle.anchor);
                    match spot.item {
                        Some(_) => Grab::Handle {
                            to: spot.handle.at,
                            modifiers,
                            speed,
                        },
                        None => Grab::Scale {
                            about: DVec2::ZERO,
                            factor: DVec2::ONE,
                        },
                    }
                }
                (None, Some(_)) if lifted => {
                    cx.prepare_snapping(None);
                    Grab::Move {
                        by: DVec2::ZERO,
                        speed,
                    }
                }
                (None, Some(_)) => {
                    cx.drop_lift();
                    return;
                }
                _ if press.lasso.is_some() => Grab::Lasso,
                _ => Grab::Box,
            };
        }
        if matches!(press.grab, Grab::Box | Grab::Lasso) {
            sweep_to(press, position, self.preview, cx);
            return;
        }
        let start = cx.to_world(press.start);
        let world = cx.to_world(position);
        let lifted_bounds = cx
            .lifted
            .iter()
            .map(|l| l.bounds)
            .fold(WorldRect::EMPTY, WorldRect::union);
        let mut painter = Painter::new();
        match &mut press.grab {
            Grab::Waiting | Grab::Box | Grab::Lasso => {}
            Grab::Move {
                by,
                speed: held_speed,
            } => {
                *held_speed = speed;
                let proposed = world - start;
                let b = lifted_bounds;
                let points = [b.min, b.center(), b.max].map(|p| p + proposed).to_vec();
                let snapped = cx.snap(points, Vec::new());
                let mut moved = proposed + snapped.offset;
                if let [key] = cx.lifted()[..]
                    && let Some((item, placement)) = cx.item(key)
                    && let Proposal::Move {
                        by: m,
                        speed: live_speed,
                        ..
                    } = constrain_world(
                        item.as_ref(),
                        &placement.transform,
                        Proposal::move_by(moved, modifiers, speed),
                    )
                {
                    moved = m;
                    *held_speed = live_speed;
                }
                *by = moved;
                cx.set_lift_transform(DAffine2::from_translation(moved));
                snap_marks(&snapped, &mut painter);
            }
            Grab::Handle {
                to,
                modifiers: held,
                speed: held_speed,
            } => {
                *held_speed = speed;
                let Some(spot) = press.handle else {
                    return;
                };
                let Some(key) = spot.item else {
                    return;
                };
                let grabbed = world + (spot.handle.at - start);
                let snapped = cx.snap(
                    vec![grabbed],
                    vec![SnapKind::GRID, SnapKind::VERTEX, EDGE, ANGLE],
                );
                let Some((item, placement)) = cx.item(key) else {
                    return;
                };
                let proposal =
                    Proposal::handle(spot.handle.part, grabbed + snapped.offset, modifiers, speed);
                let Proposal::Handle {
                    to: target,
                    modifiers: live,
                    speed: live_speed,
                    ..
                } = constrain_world(item.as_ref(), &placement.transform, proposal)
                else {
                    return;
                };
                let local = placement.transform.inverse().transform_point2(target);
                if let Some(reshaped) = item.with_handle(spot.handle.part, local, live, live_speed)
                {
                    *to = target;
                    *held = live;
                    *held_speed = live_speed;
                    cx.set_lifted_item(key, reshaped.as_ref(), placement);
                    snap_marks(&snapped, &mut painter);
                }
            }
            Grab::Scale { about, factor } => {
                let Some(spot) = press.handle else {
                    return;
                };
                let grabbed = world + (spot.handle.at - start);
                let snapped = cx.snap(vec![grabbed], vec![SnapKind::GRID, SnapKind::VERTEX, EDGE]);
                if let Some((a, f)) =
                    box_scale(&lifted_bounds, spot.handle.part, grabbed + snapped.offset)
                {
                    (*about, *factor) = (a, f);
                    let request = EditRequest::new(
                        Vec::new(),
                        EditKind::Scale {
                            about: a,
                            factor: f,
                        },
                        "",
                    );
                    cx.set_lift_transform(request.transform().unwrap_or_default());
                    snap_marks(&snapped, &mut painter);
                }
            }
        }
        let overlay = painter.finish();
        cx.set_overlay((!overlay.is_empty()).then_some(overlay));
    }

    fn release(&mut self, position: DVec2, cx: &mut CanvasState) {
        let Some(press) = self.press.take() else {
            return;
        };
        let mut press = press;
        let items = cx.lifted();
        match press.grab {
            Grab::Box | Grab::Lasso => {
                let preview = self.preview;
                let op = sweep_to(&mut press, position, preview, cx);
                cx.set_overlay(None);
                let hits = cx.end_sweep().unwrap_or_default();
                cx.select(op, &hits);
            }
            Grab::Move { by, .. } if by != DVec2::ZERO => {
                let (kind, label) = if press.duplicate {
                    (EditKind::Duplicate(by), Text::CanvasDuplicate)
                } else {
                    (EditKind::Move(by), Text::CanvasMove)
                };
                cx.request_edit(EditRequest::new(items, kind, label.get()));
            }
            Grab::Handle {
                to,
                modifiers,
                speed,
            } => {
                if let Some(part) = press.handle.map(|s| s.handle.part) {
                    let request = EditRequest::new(
                        items,
                        EditKind::Handle {
                            part,
                            to,
                            modifiers,
                            speed,
                        },
                        Text::CanvasReshape.get(),
                    );
                    cx.request_edit(request);
                }
            }
            Grab::Scale { about, factor } if factor != DVec2::ONE => {
                let request = EditRequest::new(
                    items,
                    EditKind::Scale { about, factor },
                    Text::CanvasResize.get(),
                );
                cx.request_edit(request);
            }
            Grab::Waiting => self.click(&press, cx),
            _ => {}
        }
        cx.set_overlay(None);
        cx.drop_lift();
    }

    fn click(&self, press: &Press, cx: &mut CanvasState) {
        if press.handle.is_some() {
            return;
        }
        let op = cx
            .selection_policy
            .op(press.modifiers, &SelectGesture::Click);
        let pick = press.pick.or_else(|| {
            cx.pick(press.start)
                .filter(|p| press.marquee.is_none() && cx.is_selectable(p.key()))
        });
        match pick {
            Some(pick) => {
                if !press.selected {
                    cx.select(op, &cx.unit(pick.key()));
                }
                if press.clicks >= 2 {
                    cx.emit(CanvasEvent::DoubleClicked(pick));
                    let binding = cx
                        .binding(TriggerKind::DoubleClick(Button::Left), press.modifiers)
                        .map(|b| b.action.clone());
                    if let Some(id) = binding {
                        cx.run_action(id, Phase::Once, press.start, DVec2::ZERO, 1.);
                    }
                } else {
                    cx.emit(CanvasEvent::Clicked(pick));
                }
            }
            None if op == SelectOp::Replace => {
                cx.clear_selection();
                if press.clicks >= 2 {
                    let binding = cx
                        .binding(TriggerKind::DoubleClick(Button::Left), press.modifiers)
                        .map(|b| b.action.clone());
                    if let Some(id) = binding {
                        cx.run_action(id, Phase::Once, press.start, DVec2::ZERO, 1.);
                    }
                }
            }
            None => {}
        }
    }
}

/// Sweeps a box or lasso drag to `position`: the region, the items it
/// selects and its overlay; returns the operation a release applies.
fn sweep_to(press: &mut Press, position: DVec2, preview: bool, cx: &mut CanvasState) -> SelectOp {
    let lasso = press.grab == Grab::Lasso;
    // The outline is kept in world units, so that a pan or zoom during the
    // drag leaves what it has drawn in place; direction is judged on screen.
    let anchor = press.outline[0];
    let start = cx.to_screen(anchor);
    let corner = *press.outline.last().unwrap_or(&anchor);
    if lasso && cx.to_screen(corner).distance(position) >= 1. {
        let added = cx.to_world(position);
        if press.crossings <= MOST_CROSSINGS {
            press.crossings += crossings(&press.outline, corner, added);
        }
        press.outline.push(added);
    }
    let (from, to) = (start, position);
    let gesture = if lasso {
        SelectGesture::Lasso { from, to }
    } else {
        SelectGesture::Box { from, to }
    };
    let world: Vec<DVec2> = if lasso {
        press.outline.clone()
    } else {
        box_corners(start, position)
            .map(|p| cx.to_world(p))
            .to_vec()
    };
    let region = SelectRegion::new(world, cx.units_per_pixel());
    // The world area of a screen box, whatever the view's rotation.
    let area =
        |a: DVec2, b: DVec2| WorldRect::from_points(box_corners(a, b).map(|c| cx.to_world(c)));
    // Where the region changed since the last sweep, from which only the
    // items there are tested again.
    let mut near = None;
    let changed = match press.swept {
        Some((last, view, _)) if view == *cx.view() => {
            if lasso {
                // A new vertex flips what lies in the triangle it adds, and
                // only that: testing every item in its bounds would take
                // half the page each move for a lasso drawn round it.
                let added = *press.outline.last().unwrap_or(&anchor);
                near = Some([anchor, corner, added]);
                vec![WorldRect::from_points([anchor, corner, added])]
            } else {
                let (p, lo, hi) = (start, last.min(position), last.max(position));
                vec![
                    area(
                        DVec2::new(lo.x, p.y.min(lo.y)),
                        DVec2::new(hi.x, p.y.max(hi.y)),
                    ),
                    area(
                        DVec2::new(p.x.min(lo.x), lo.y),
                        DVec2::new(p.x.max(hi.x), hi.y),
                    ),
                ]
            }
        }
        Some((_, _, covered)) => vec![covered.union(region.bounds())],
        None => vec![region.bounds()],
    };
    press.swept = Some((position, *cx.view(), region.bounds()));
    let mut modifiers = press.modifiers;
    if let Some(chosen) = press.marquee {
        modifiers = without(modifiers, chosen);
    }
    if lasso && let Some(chosen) = press.lasso {
        modifiers = without(modifiers, chosen);
    }
    let op = cx.selection_policy.op(modifiers, &gesture);
    let containment = cx.containment.resolve(&gesture);
    let near = near.as_ref().map(|n| &n[..]);
    cx.sweep_near(&region, &changed, near, containment, op, preview);
    let dashed = press.marquee.is_none()
        && cx.containment == Containment::Directional
        && containment == Containment::Touching;
    let (screen, filled) = if lasso {
        let last = *press.outline.last().unwrap_or(&anchor);
        let closing = || crossings(&press.outline[1..], last, anchor);
        (
            press.outline.iter().map(|p| cx.to_screen(*p)).collect(),
            press.crossings <= MOST_CROSSINGS && press.crossings + closing() <= MOST_CROSSINGS,
        )
    } else {
        (box_corners(start, position).to_vec(), true)
    };
    cx.set_overlay(Some(region_overlay(&screen, dashed, filled, cx)));
    op
}

/// How many edges of the open path `points`, but the last, which meets
/// it, the segment `a`..`b` crosses.
fn crossings(points: &[DVec2], a: DVec2, b: DVec2) -> usize {
    let side = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
    let edges = points.len().saturating_sub(2);
    points
        .windows(2)
        .take(edges)
        .filter(|e| {
            let (c, d) = (e[0], e[1]);
            side(a, b, c) * side(a, b, d) < 0. && side(c, d, a) * side(c, d, b) < 0.
        })
        .count()
}

/// `modifiers` without those in `chosen`.
fn without(modifiers: Modifiers, chosen: Modifiers) -> Modifiers {
    Modifiers::new(
        modifiers.ctrl && !chosen.ctrl,
        modifiers.alt && !chosen.alt,
        modifiers.shift && !chosen.shift,
        modifiers.platform && !chosen.platform,
    )
}

impl Tool<Space2d> for SelectTool {
    fn id(&self) -> &str {
        "canvas.select"
    }

    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                position,
                modifiers,
                clicks,
            } => self.down(*position, *modifiers, *clicks, cx),
            ViewInput::Move {
                position,
                modifiers,
                ..
            } => {
                if self.press.is_none() {
                    let cursor = cx.handle_at(*position).map(|s| s.handle.cursor);
                    cx.set_cursor(cursor);
                    return Flow::Pass;
                }
                self.drag(*position, *modifiers, cx);
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                position,
                ..
            } if self.press.is_some() => {
                self.release(*position, cx);
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }

    fn view_changed(&mut self, cx: &mut CanvasState) {
        // The box or lasso keeps its corner under the pointer as the view
        // moves, as a wheel pan or a glide moves it under a still pointer.
        if let Some(press) = &mut self.press
            && matches!(press.grab, Grab::Box | Grab::Lasso)
            && let Some(position) = cx.pointer()
        {
            sweep_to(press, position, self.preview, cx);
        }
    }

    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        let had = self.press.take().is_some();
        cx.end_sweep();
        cx.set_overlay(None);
        cx.drop_lift();
        had
    }
}

/// Left drag pans under an open hand, closed while dragging; it never
/// selects or edits. A modal tool, or the default for viewers.
#[derive(Default)]
pub struct PanTool {
    /// The press and the last pointer position of a drag.
    drag: Option<(DVec2, DVec2)>,
    click_through: bool,
}

/// Pixels a press may move and still be a click.
const CLICK_SLOP: f64 = 4.;

impl PanTool {
    pub fn new() -> Self {
        Self::default()
    }
    /// A click (under 4 pixels of travel) on an item reports
    /// [`CanvasEvent::Clicked`] without selecting it, so that links follow.
    pub fn click_through(mut self, on: bool) -> Self {
        self.click_through = on;
        self
    }
}

impl Tool<Space2d> for PanTool {
    fn id(&self) -> &str {
        "canvas.pan"
    }
    fn activate(&mut self, cx: &mut CanvasState) {
        cx.set_cursor(Some(HandleCursor::Grab));
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                position,
                ..
            } => {
                self.drag = Some((*position, *position));
                cx.set_cursor(Some(HandleCursor::Move));
                Flow::Consumed
            }
            ViewInput::Move { position, .. } => {
                let Some((_, last)) = &mut self.drag else {
                    cx.set_cursor(Some(HandleCursor::Grab));
                    return Flow::Pass;
                };
                let delta = *position - std::mem::replace(last, *position);
                cx.run_action(actions::PAN, Phase::Update, *position, delta, 0.);
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                position,
                ..
            } => {
                let Some((start, _)) = self.drag.take() else {
                    return Flow::Pass;
                };
                cx.set_cursor(Some(HandleCursor::Grab));
                if self.click_through
                    && start.distance(*position) < CLICK_SLOP
                    && let Some(pick) = cx.pick(start)
                {
                    cx.emit(CanvasEvent::Clicked(pick));
                }
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }
    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        cx.set_cursor(Some(HandleCursor::Grab));
        self.drag.take().is_some()
    }
    fn deactivate(&mut self, cx: &mut CanvasState) {
        self.drag = None;
        cx.set_cursor(None);
    }
}

/// Drag a rectangle to zoom to it; click zooms in about the point, Alt
/// click out.
#[derive(Default)]
pub struct ZoomTool {
    start: Option<DVec2>,
}

impl Tool<Space2d> for ZoomTool {
    fn id(&self) -> &str {
        "canvas.zoom"
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                position,
                ..
            } => {
                self.start = Some(*position);
                cx.set_cursor(Some(HandleCursor::Crosshair));
                Flow::Consumed
            }
            ViewInput::Move { position, .. } => {
                let Some(start) = self.start else {
                    return Flow::Pass;
                };
                cx.set_overlay(Some(box_overlay(start, *position, false, cx)));
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                position,
                modifiers,
            } => {
                let Some(start) = self.start.take() else {
                    return Flow::Pass;
                };
                cx.set_overlay(None);
                if start.distance(*position) < 4. {
                    let amount = if modifiers.alt { -1. } else { 1. };
                    cx.run_action(actions::ZOOM, Phase::Once, *position, DVec2::ZERO, amount);
                } else {
                    let corners = [
                        start,
                        *position,
                        DVec2::new(start.x, position.y),
                        DVec2::new(position.x, start.y),
                    ];
                    cx.request_fit(WorldRect::from_points(corners.map(|c| cx.to_world(c))));
                }
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }
    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        cx.set_overlay(None);
        self.start.take().is_some()
    }
}

/// Picks one world point, snapped, reports it as
/// [`CanvasEvent::PointPicked`] and finishes; push it as a modal tool.
#[derive(Default)]
pub struct PointTool {
    prepared: bool,
}

impl PointTool {
    fn snapped(cx: &CanvasState, position: DVec2) -> (DVec2, Snapped<DVec2>) {
        let world = cx.to_world(position);
        let snapped = cx.snap(
            vec![world],
            [
                &[SnapKind::GRID, SnapKind::VERTEX, EDGE, SPACING][..],
                &SEGMENT_KINDS,
            ]
            .concat(),
        );
        (world + snapped.offset, snapped)
    }
}

impl Tool<Space2d> for PointTool {
    fn id(&self) -> &str {
        "canvas.point"
    }
    fn activate(&mut self, cx: &mut CanvasState) {
        cx.set_cursor(Some(HandleCursor::Crosshair));
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        if !self.prepared {
            cx.prepare_snapping(None);
            self.prepared = true;
        }
        match &event.input {
            ViewInput::Move { position, .. } => {
                let (at, snapped) = Self::snapped(cx, *position);
                let mut painter = Painter::new();
                snap_marks(&snapped, &mut painter);
                painter.push_pixels(at);
                let style = ShapeStyle::stroked(Stroke::new(Token::Accent, Length::Pixels(1.5)));
                painter.ellipse(DVec2::ZERO, DVec2::splat(4.), &style);
                painter.pop_transform();
                cx.set_overlay(Some(painter.finish()));
                cx.set_cursor(Some(HandleCursor::Crosshair));
                Flow::Consumed
            }
            ViewInput::Down {
                button: Button::Left,
                ..
            } => Flow::Consumed,
            ViewInput::Up {
                button: Button::Left,
                position,
                ..
            } => {
                let (at, _) = Self::snapped(cx, *position);
                cx.set_overlay(None);
                cx.emit(CanvasEvent::PointPicked(at));
                Flow::Finished
            }
            _ => Flow::Pass,
        }
    }
    fn deactivate(&mut self, cx: &mut CanvasState) {
        cx.set_overlay(None);
        cx.set_cursor(None);
    }
}

// ViewInput carries no timestamp, so the tool times its own moves.
fn drag_speed(from: DVec2, at: Instant, to: DVec2, now: Instant) -> Option<f64> {
    let secs = now.duration_since(at).as_secs_f64();
    (secs > 0.).then(|| from.distance(to) / secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn drag_speed_is_distance_over_elapsed() {
        let at = Instant::now();
        for (name, to, elapsed, expected) in [
            (
                "ten units in half a second",
                DVec2::new(10., 0.),
                Duration::from_millis(500),
                Some(20.),
            ),
            ("still", DVec2::ZERO, Duration::from_millis(500), Some(0.)),
            ("no elapsed", DVec2::new(10., 0.), Duration::ZERO, None),
        ] {
            assert_eq!(
                drag_speed(DVec2::ZERO, at, to, at + elapsed),
                expected,
                "{name}"
            );
        }
    }
}
