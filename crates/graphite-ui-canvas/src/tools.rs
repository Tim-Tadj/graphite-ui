use crate::drawing::{Drawing, Painter};
use crate::edit::{EditKind, EditRequest, HandleSpot, box_scale, constrain_world};
use crate::geom::WorldRect;
use crate::item::{HandleCursor, Proposal};
use crate::paint::{Length, Marker, Paint, ShapeStyle, Stroke, Token};
use crate::segments::SEGMENT_KINDS;
use crate::snapping::{ANGLE, EDGE, SPACING};
use crate::state::{CanvasEvent, CanvasState, ItemKey, Pick, Space2d};
use glam::{DAffine2, DVec2};
use graphite_ui::strings::Text;
use graphite_ui_view::{
    Button, Containment, Flow, Modifiers, Phase, SelectGesture, SelectOp, SnapKind, Snapped, Tool,
    ToolEvent, TriggerKind, ViewInput, actions,
};

/// The id of the binding that duplicates what an Alt-drag moves.
pub const DUPLICATE: &str = "canvas.duplicate";

/// The rubber band of a box drag: solid rightwards, dashed leftwards when
/// containment is directional.
pub(crate) fn box_overlay(from: DVec2, to: DVec2, dashed: bool, cx: &CanvasState) -> Drawing {
    let screen = [from, DVec2::new(to.x, from.y), to, DVec2::new(from.x, to.y)];
    let corners = screen.map(|c| cx.to_world(c));
    let mut painter = Painter::new();
    painter.polygon(
        &corners,
        &ShapeStyle::filled(Paint::Faded(Token::Accent, 0.1)),
    );
    let stroke = Stroke::new(Token::Accent, Length::Pixels(1.));
    for i in 0..4 {
        let (a, b) = (screen[i], screen[(i + 1) % 4]);
        if !dashed {
            painter.line(cx.to_world(a), cx.to_world(b), &stroke);
            continue;
        }
        let (dash, length) = (4., a.distance(b));
        let mut at = 0.;
        while at < length {
            let end = (at + dash).min(length);
            painter.line(
                cx.to_world(a.lerp(b, at / length)),
                cx.to_world(a.lerp(b, end / length)),
                &stroke,
            );
            at += dash * 2.;
        }
    }
    painter.finish()
}

/// The guides and marks of the snaps used, drawn while they hold: a
/// square on an endpoint, a triangle on a midpoint, a circle on a centre,
/// a diamond along a segment and a cross elsewhere.
pub(crate) fn snap_marks(snapped: &Snapped<DVec2>, painter: &mut Painter) {
    // Solid accent at one and a half pixels, with end bars, reads over grids and fills.
    let stroke = Stroke::new(Token::Accent, Length::Pixels(1.5));
    let ended = stroke.clone().start(Marker::Bar).end(Marker::Bar);
    let outline = ShapeStyle::stroked(stroke.clone());
    let arm = 5.;
    for snap in snapped.used.iter().flatten() {
        if let Some([a, b]) = snap.guide {
            painter.line(a, b, &ended);
            continue;
        }
        painter.push_pixels(snap.position);
        let corners = |points: &[(f64, f64)]| -> Vec<DVec2> {
            points
                .iter()
                .map(|(x, y)| DVec2::new(*x, *y) * arm)
                .collect()
        };
        match &snap.kind {
            k if *k == SnapKind::ENDPOINT => painter.rect(
                WorldRect::from_center(DVec2::ZERO, DVec2::splat(arm * 2.)),
                &outline,
            ),
            k if *k == SnapKind::MIDPOINT => {
                painter.polygon(&corners(&[(0., -1.), (1., 1.), (-1., 1.)]), &outline)
            }
            k if *k == SnapKind::CENTER => {
                painter.ellipse(DVec2::ZERO, DVec2::splat(arm), &outline)
            }
            k if *k == SnapKind::NEAREST => painter.polygon(
                &corners(&[(0., -1.), (1., 0.), (0., 1.), (-1., 0.)]),
                &outline,
            ),
            _ => {
                painter.line(DVec2::new(-arm, -arm), DVec2::new(arm, arm), &stroke);
                painter.line(DVec2::new(-arm, arm), DVec2::new(arm, -arm), &stroke);
            }
        }
        painter.pop_transform();
    }
}

/// What a press on the select tool turns into once it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    /// Not yet past the threshold.
    Waiting,
    Box,
    Move {
        by: DVec2,
    },
    Handle {
        to: DVec2,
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
    grab: Grab,
}

/// Click to select, drag items, handles or the selection box, Alt-drag to
/// duplicate, and drag on empty space for a box, with the canvas's selection
/// policy and containment. A drag the preset binds to something else (Space
/// to pan, a map's left drag) is left to the bindings.
pub struct SelectTool {
    press: Option<Press>,
    /// Pixels a press moves before it becomes a drag.
    pub threshold: f64,
    /// Items move when dragged; off leaves drags on items to the bindings.
    pub move_items: bool,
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
        }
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
        let pick = cx.pick(position).filter(|p| cx.is_editable(p.key()));
        let marquee = match &binding {
            Some((id, _, mods)) if id == actions::MARQUEE => Some(*mods),
            _ => None,
        };
        let duplicate = matches!(&binding, Some((id, _, _)) if id == DUPLICATE);
        if handle.is_none() && marquee.is_none() && !duplicate {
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
            grab: Grab::Waiting,
        };
        if handle.is_none()
            && let Some(pick) = press.pick
            && !cx.selection().contains(pick.key())
        {
            let op = cx.selection_policy.op(modifiers, &SelectGesture::Click);
            cx.select(op, &[pick.key()]);
            press.selected = true;
        }
        let lifts = match (handle, press.pick) {
            (Some(spot), _) => spot
                .item
                .map_or_else(|| self.editable_selection(cx), |k| vec![k]),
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

    fn drag(&mut self, position: DVec2, cx: &mut CanvasState) {
        let Some(press) = &mut self.press else {
            return;
        };
        if press.grab == Grab::Waiting {
            if press.start.distance(position) < self.threshold.max(1.) {
                return;
            }
            let lifted = !cx.lifted().is_empty();
            press.grab = match (press.handle, press.pick) {
                (Some(spot), _) if lifted => {
                    cx.prepare_snapping(spot.handle.anchor);
                    match spot.item {
                        Some(_) => Grab::Handle { to: spot.handle.at },
                        None => Grab::Scale {
                            about: DVec2::ZERO,
                            factor: DVec2::ONE,
                        },
                    }
                }
                (None, Some(_)) if lifted => {
                    cx.prepare_snapping(None);
                    Grab::Move { by: DVec2::ZERO }
                }
                (None, Some(_)) => {
                    cx.drop_lift();
                    return;
                }
                _ => Grab::Box,
            };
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
            Grab::Waiting => {}
            Grab::Box => {
                let dashed = press.marquee.is_none()
                    && cx.containment == Containment::Directional
                    && position.x < press.start.x;
                cx.set_overlay(Some(box_overlay(press.start, position, dashed, cx)));
                return;
            }
            Grab::Move { by } => {
                let proposed = world - start;
                let b = lifted_bounds;
                let points = [b.min, b.center(), b.max].map(|p| p + proposed).to_vec();
                let snapped = cx.snap(points, Vec::new());
                let mut moved = proposed + snapped.offset;
                if let [key] = cx.lifted()[..]
                    && let Some((item, placement)) = cx.item(key)
                    && let Proposal::Move(m) =
                        constrain_world(item.as_ref(), &placement.transform, Proposal::Move(moved))
                {
                    moved = m;
                }
                *by = moved;
                cx.set_lift_transform(DAffine2::from_translation(moved));
                snap_marks(&snapped, &mut painter);
            }
            Grab::Handle { to } => {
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
                let proposal = Proposal::Handle {
                    part: spot.handle.part,
                    to: grabbed + snapped.offset,
                };
                let Proposal::Handle { to: target, .. } =
                    constrain_world(item.as_ref(), &placement.transform, proposal)
                else {
                    return;
                };
                let local = placement.transform.inverse().transform_point2(target);
                if let Some(reshaped) = item.with_handle(spot.handle.part, local) {
                    *to = target;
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
        cx.set_overlay(None);
        let items = cx.lifted();
        match press.grab {
            Grab::Box => {
                let gesture = SelectGesture::Box {
                    from: press.start,
                    to: position,
                };
                let containment = cx.containment.resolve(&gesture);
                let corners = [
                    press.start,
                    position,
                    DVec2::new(press.start.x, position.y),
                    DVec2::new(position.x, press.start.y),
                ];
                let rect = WorldRect::from_points(corners.map(|c| cx.to_world(c)));
                let hits = cx.region(rect, containment);
                let modifiers = match press.marquee {
                    Some(chosen) => without(press.modifiers, chosen),
                    None => press.modifiers,
                };
                let op = cx.selection_policy.op(modifiers, &gesture);
                cx.select(op, &hits);
            }
            Grab::Move { by } if by != DVec2::ZERO => {
                let (kind, label) = if press.duplicate {
                    (EditKind::Duplicate(by), Text::CanvasDuplicate)
                } else {
                    (EditKind::Move(by), Text::CanvasMove)
                };
                cx.request_edit(EditRequest::new(items, kind, label.get()));
            }
            Grab::Handle { to } => {
                if let Some(part) = press.handle.map(|s| s.handle.part) {
                    let request = EditRequest::new(
                        items,
                        EditKind::Handle { part, to },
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
        cx.drop_lift();
    }

    fn click(&self, press: &Press, cx: &mut CanvasState) {
        if press.handle.is_some() {
            return;
        }
        let op = cx
            .selection_policy
            .op(press.modifiers, &SelectGesture::Click);
        match press
            .pick
            .or_else(|| cx.pick(press.start).filter(|_| press.marquee.is_none()))
        {
            Some(pick) => {
                if !press.selected {
                    cx.select(op, &[pick.key()]);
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
            ViewInput::Move { position, .. } => {
                if self.press.is_none() {
                    let cursor = cx.handle_at(*position).map(|s| s.handle.cursor);
                    cx.set_cursor(cursor);
                    return Flow::Pass;
                }
                self.drag(*position, cx);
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

    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        let had = self.press.take().is_some();
        cx.set_overlay(None);
        cx.drop_lift();
        had
    }
}

/// Left drag pans; a modal tool, or the default for viewers.
#[derive(Default)]
pub struct PanTool {
    last: Option<DVec2>,
}

impl Tool<Space2d> for PanTool {
    fn id(&self) -> &str {
        "canvas.pan"
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                position,
                ..
            } => {
                self.last = Some(*position);
                cx.set_cursor(Some(HandleCursor::Move));
                Flow::Consumed
            }
            ViewInput::Move { position, .. } => {
                let Some(last) = self.last.replace(*position) else {
                    return Flow::Pass;
                };
                cx.run_action(actions::PAN, Phase::Update, *position, *position - last, 0.);
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                ..
            } if self.last.take().is_some() => Flow::Consumed,
            _ => Flow::Pass,
        }
    }
    fn cancel(&mut self, _: &mut CanvasState) -> bool {
        self.last.take().is_some()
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
