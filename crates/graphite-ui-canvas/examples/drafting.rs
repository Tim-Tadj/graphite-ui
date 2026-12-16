//! A floor plan to draw and measure on: the plan's walls are given to the
//! canvas as segments to snap to, shapes are drawn into a layer of their
//! own with undo, and measurements read in metres at the plan's scale.
//! Shape tools return to Select after each shape unless Sticky is on; a
//! Space tap arms the last one again, and Space held mid-drag moves the
//! shape. Callouts and text boxes fit their text as it is typed, and a
//! callout's leader follows its box; room names read over walls through a
//! halo. `GRAPHITE_DRAFTING_STAGE=draw` (or `measure`, `close`, `centre`,
//! `callout`, `typed`) stages that gesture mid-way, for captures.
//! A number typed mid-shape fixes the next segment (`4.5`, `4.5<90`, `<90`),
//! in metres while measuring; F8 locks ortho. `GRAPHITE_UI_DARK=1` starts dark,
//! `GRAPHITE_UI_SIZE=1280x800` sizes the window and
//! `GRAPHITE_UI_BACKGROUND=1` opens it without the focus.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, WindowBounds, WindowOptions, application, div, open_window, px,
    size,
};
use graphite_ui::prelude::*;
use graphite_ui::{Assets, Button as PushButton, Commands, UndoStack};
use graphite_ui_canvas::glam::{DAffine2, DVec2};
use graphite_ui_canvas::leader::{Knee, Leader, Side, route};
use graphite_ui_canvas::{
    Align, AutoFit, Calibration, CanvasEvent, CanvasPane, CanvasView, DecimalUnits, DrawKind,
    DrawTool, EditableText, Ellipse, GridLayer, GridStyle, Halo, Handle, HandleKind, Item, ItemId,
    ItemLayer, Label, LayerId, LayerProps, Length, Marker, MeasureKind, MeasureTool, Measurement,
    Paint, PaintCx, Painter, Part, Placement, Polyline, Readout, SegmentIndex, SelectTool,
    ShapeStyle, Stroke, TextItem, TextStyle, Token, ToolCursor, ToolMode, UnitFormat, WorldRect,
    commands,
};
use graphite_ui_view::{Button, Modifiers, View2d, ViewInput};
use std::sync::Arc;
use std::time::Duration;

/// The plan is drawn at 50 canvas units to the metre.
const SCALE: f64 = 0.02;
const MARKUP: LayerId = LayerId(2);

/// Outer walls, partitions and a row of columns.
fn plan() -> (Vec<Vec<DVec2>>, Vec<DVec2>) {
    let p = DVec2::new;
    let walls = vec![
        vec![
            p(0., 0.),
            p(600., 0.),
            p(600., 400.),
            p(0., 400.),
            p(0., 0.),
        ],
        vec![p(220., 0.), p(220., 240.), p(0., 240.)],
        vec![p(220., 240.), p(400., 240.), p(400., 400.)],
        vec![p(400., 160.), p(600., 160.)],
    ];
    let columns = vec![p(310., 100.), p(400., 100.), p(490., 100.)];
    (walls, columns)
}

/// A length typed in metres, centimetres or millimetres; metres when bare.
fn metres(text: &str) -> Option<f64> {
    let text = text.trim();
    let (number, factor) = [("mm", 0.001), ("cm", 0.01), ("m", 1.)]
        .iter()
        .find_map(|(unit, factor)| Some((text.strip_suffix(unit)?, *factor)))
        .unwrap_or((text, 1.));
    let number: f64 = number.trim().replace(',', ".").parse().ok()?;
    Some(number * factor)
}

/// The live segment, with its angle while one holds it, then the total.
fn readout(kind: MeasureKind) -> impl Fn(&graphite_ui_canvas::Progress) -> Readout {
    move |progress| {
        let units = DecimalUnits::new("m", 2);
        let mut segment = units.length(progress.length);
        if progress.held {
            segment = format!("{segment}  {:.0}°", progress.angle);
        }
        let readout = Readout::new().line(Glyph::Ruler, segment);
        match kind {
            MeasureKind::Length => readout,
            _ => readout.line(
                Glyph::Grid,
                progress.measurement.readout(&progress.scale, &units),
            ),
        }
    }
}

/// A measurement kept on the canvas, as the tool showed it.
struct Dimension(Measurement);

impl Item for Dimension {
    fn bounds(&self) -> WorldRect {
        WorldRect::from_points(self.0.points.iter().copied())
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        let scale = Calibration::uniform(SCALE);
        self.0.paint(painter, &scale, &DecimalUnits::new("m", 2));
    }
}

const TIP: Part = Part(20);
const KNEE: Part = Part(21);
/// The text size of callouts, in plan units.
const SIZE: f64 = 12.;

/// A box of text with a leader to what it points at.
#[derive(Clone)]
struct Callout {
    text: TextItem,
    tip: DVec2,
    knee: Knee,
    leader: Leader,
}

impl Callout {
    /// Pressed at `tip`, released at `at`: the box grows away from the tip.
    fn new(text: &str, tip: DVec2, at: DVec2) -> Self {
        let style = TextStyle::default().size(Length::World(SIZE));
        let frame = ShapeStyle::filled(Token::Surface).stroke(Stroke::hairline(Token::Danger));
        let side = Side::facing(&WorldRect::new(at, at), tip);
        let fit = AutoFit {
            anchor: side.anchor(),
            ..AutoFit::ems(SIZE)
        };
        let text = TextItem::new(text, at, style).frame(frame).auto_fit(fit);
        Self::routed(text, tip, Knee::Auto { stub: 1.5 * SIZE }, Some(side))
    }
    fn routed(text: TextItem, tip: DVec2, knee: Knee, side: Option<Side>) -> Self {
        let leader = route(tip, &text.rect(), knee, side);
        Self {
            text,
            tip,
            knee,
            leader,
        }
    }
    fn with_text(&self, text: &str) -> Self {
        let text = self.text.with_text(text.to_owned());
        Self::routed(text, self.tip, self.knee, Some(self.leader.side))
    }
}

impl Item for Callout {
    fn bounds(&self) -> WorldRect {
        WorldRect::from_points(self.leader.points).union(self.text.rect())
    }
    fn paint(&self, painter: &mut Painter, cx: &PaintCx) {
        let stroke = Stroke::new(Token::Danger, Length::Pixels(1.5)).start(Marker::Arrow);
        painter.polyline(&self.leader.points, &stroke);
        self.text.paint(painter, cx);
    }
    fn handles(&self) -> Vec<Handle> {
        let mut handles = self.text.handles();
        handles.push(Handle::new(TIP, self.tip).kind(HandleKind::Round));
        handles.push(Handle::new(KNEE, self.leader.knee()).kind(HandleKind::Round));
        handles
    }
    fn with_handle(
        &self,
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        speed: Option<f64>,
    ) -> Option<Arc<dyn Item>> {
        Some(Arc::new(self.reshaped(part, to, modifiers, speed)?))
    }
    fn editable_text(&self, part: Part) -> Option<EditableText> {
        self.text.editable_text(part)
    }
    fn retyped(&self, _: Part, text: &str) -> Option<Arc<dyn Item>> {
        Some(Arc::new(self.with_text(text)))
    }
}

impl Callout {
    fn reshaped(
        &self,
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        speed: Option<f64>,
    ) -> Option<Self> {
        let side = Some(self.leader.side);
        let rect = self.text.rect();
        Some(match part {
            TIP => Self::routed(self.text.clone(), to, self.knee, side),
            KNEE => {
                let knee = Knee::dragged(to, 1.5 * SIZE, self.tip, &rect, side);
                Self::routed(self.text.clone(), self.tip, knee, side)
            }
            _ => {
                let text = self.text.with_handle(part, to, modifiers, speed)?;
                let text = self.text.clone().in_rect(text.bounds());
                Self::routed(text, self.tip, self.knee, side)
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Select,
    Draw(DrawKind),
    Measure(MeasureKind),
}

struct Demo {
    canvas: Entity<CanvasView>,
    mode: Mode,
    sticky: bool,
    reading: SharedString,
    /// What the markup layer holds of each callout, kept as it is reshaped.
    callouts: std::collections::HashMap<ItemId, Callout>,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (walls, columns) = plan();
        let wall = Stroke::new(Token::Text, Length::Pixels(2.));
        let mut drawn = ItemLayer::new();
        for (i, points) in walls.iter().enumerate() {
            drawn.insert(
                ItemId(i as u64 + 1),
                Polyline::new(points.clone(), wall.clone()),
            );
        }
        for (i, at) in columns.iter().enumerate() {
            let style = ShapeStyle::filled(Paint::Faded(Token::Muted, 0.4)).stroke(wall.clone());
            drawn.insert(
                ItemId(i as u64 + 100),
                Ellipse::new(*at, DVec2::splat(8.), style),
            );
        }
        // Room names over the walls they cross, haloed so that they read.
        let halo = Halo::new(Token::Background, Length::World(5.));
        let name = TextStyle::default()
            .size(Length::World(18.))
            .align(Align::Center)
            .halo(halo);
        let rooms = [
            ("Store", DVec2::new(220., 120.), 0.),
            ("Hall", DVec2::new(310., 240.), 0.),
            ("Office", DVec2::new(500., 160.), -0.3),
        ];
        for (i, (text, at, angle)) in rooms.into_iter().enumerate() {
            let style = name.clone().angle(angle);
            drawn.insert(ItemId(i as u64 + 200), Label::new(text, at, style));
        }
        let lines = walls.iter().map(|points| (&points[..], false));
        let index = SegmentIndex::from_polylines(lines).centers(columns);
        let history = cx.new(|_| UndoStack::new());
        let canvas = cx.new(|cx| {
            let mut canvas = CanvasView::new(cx)
                .with_history(history)
                .with_layer(
                    LayerProps::new("Grid"),
                    GridLayer::new(GridStyle::default()),
                )
                .with_layer(LayerProps::new("Plan").pickable(false), drawn)
                .with_layer(LayerProps::new("Markup"), ItemLayer::new())
                .with_view(View2d {
                    center: DVec2::new(300., 200.),
                    scale: 0.85,
                    ..View2d::default()
                });
            canvas.set_segments(0, Arc::new(index), DAffine2::IDENTITY);
            canvas
        });
        Commands::register(commands(canvas.read(cx).preset()), cx).detach();
        cx.subscribe(&canvas, |this, canvas, event: &CanvasEvent, cx| {
            let measurement = match event {
                CanvasEvent::KeyTapped { key, .. } if key == "space" => {
                    canvas.update(cx, |canvas, cx| canvas.rearm_last_tool(cx));
                    return;
                }
                CanvasEvent::ToolFinished { .. } => {
                    // A once tool has gone back to Select by now.
                    let tool = canvas.update(cx, |c, _| c.tools_mut().0.active().id().to_owned());
                    if tool == "canvas.select" {
                        this.mode = Mode::Select;
                        cx.notify();
                    }
                    return;
                }
                CanvasEvent::Measured { measurement, .. } => measurement,
                CanvasEvent::Edited(request) => {
                    if let graphite_ui_canvas::EditKind::Handle {
                        part,
                        to,
                        modifiers,
                        speed,
                    } = request.kind.clone()
                    {
                        for key in &request.items {
                            let at = canvas.read(cx).state().item(*key).map(|(_, at)| at);
                            if let (Some(callout), Some(at)) = (this.callouts.get_mut(&key.1), at) {
                                let local = at.transform.inverse().transform_point2(to);
                                if let Some(reshaped) =
                                    callout.reshaped(part, local, modifiers, speed)
                                {
                                    *callout = reshaped;
                                }
                            }
                        }
                    }
                    return;
                }
                CanvasEvent::TextEdited { item, text, .. } => {
                    this.retype(*item, text, &canvas, cx);
                    return;
                }
                _ => return,
            };
            let scale = Calibration::uniform(SCALE);
            let label = measurement.kind.label().get();
            let reading = measurement.readout(&scale, &DecimalUnits::new("m", 2));
            this.reading = format!("{label}: {reading}").into();
            let item = Arc::new(Dimension(measurement.clone()));
            canvas.update(cx, |canvas, cx| {
                canvas.insert_item(MARKUP, item, Placement::default(), label, cx);
            });
            cx.notify();
        })
        .detach();
        let focus = canvas.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let mut demo = Self {
            canvas,
            mode: Mode::Select,
            sticky: false,
            reading: SharedString::default(),
            callouts: Default::default(),
        };
        demo.add_callouts(cx);
        if let Ok(stage) = std::env::var("GRAPHITE_DRAFTING_STAGE") {
            demo.stage(stage, cx);
        }
        demo
    }

    /// Puts typed text into a callout or text box, refitted.
    fn retype(
        &mut self,
        key: (LayerId, ItemId),
        text: &str,
        canvas: &Entity<CanvasView>,
        cx: &mut Context<Self>,
    ) {
        let text = text.to_owned();
        canvas.update(cx, |canvas, cx| {
            let (Some(item), Some((_, at))) = (self.callouts.get(&key.1), canvas.state().item(key))
            else {
                return;
            };
            let item = item.with_text(&text);
            self.callouts.insert(key.1, item.clone());
            let op = graphite_ui_canvas::ItemOp::set(key.1, Arc::new(item), at);
            canvas.transact("Edit text", cx, |canvas, cx| {
                canvas.apply_transaction(key.0, &[op], cx);
            });
        });
    }

    /// Callouts on three sides of their tips and a text box.
    fn add_callouts(&mut self, cx: &mut Context<Self>) {
        let p = DVec2::new;
        let notes = [
            ("Column grid C", p(310., 100.), p(360., 40.)),
            (
                "Check the opening width against the door schedule",
                p(220., 120.),
                p(110., 60.),
            ),
            ("Store", p(500., 280.), p(500., 330.)),
        ];
        let mut added = Vec::new();
        self.canvas.update(cx, |canvas, cx| {
            canvas.transact("Add callouts", cx, |canvas, cx| {
                for (text, tip, at) in notes {
                    let item = Callout::new(text, tip, at);
                    let placed = Placement::default();
                    if let Some(id) =
                        canvas.insert_item(MARKUP, Arc::new(item.clone()), placed, "", cx)
                    {
                        added.push((id, item));
                    }
                }
            });
        });
        self.callouts.extend(added);
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        let fill = ShapeStyle::filled(Paint::Faded(Token::Danger, 0.12))
            .stroke(Stroke::new(Token::Danger, Length::Pixels(1.5)));
        let format: Arc<dyn UnitFormat> = Arc::new(DecimalUnits::new("m", 2));
        // Freehand and measuring stay armed, as markup tools usually do.
        let sticky =
            self.sticky || matches!(mode, Mode::Draw(DrawKind::Freehand) | Mode::Measure(_));
        self.canvas.update(cx, |canvas, cx| {
            match mode {
                Mode::Select => canvas.set_tool(Box::new(SelectTool::default()), cx),
                Mode::Draw(kind) => {
                    let tool = DrawTool::new(kind)
                        .style(fill)
                        .layer(MARKUP)
                        .reposition_key("space")
                        .join_within(Duration::from_millis(600))
                        .typed_input(true);
                    canvas.set_tool(Box::new(tool), cx);
                    canvas.set_tool_cursor(Some(ToolCursor::dot(Token::Danger)), cx);
                }
                Mode::Measure(kind) => {
                    let scale = Calibration::uniform(SCALE);
                    let tool = MeasureTool::new(kind)
                        .scale(scale)
                        .format(format)
                        .typed_input(true)
                        .typed_parse(metres)
                        .typed_unit("m")
                        .readout(readout(kind));
                    canvas.set_tool(Box::new(tool), cx)
                }
            }
            let once = if sticky {
                ToolMode::Sticky
            } else {
                ToolMode::Once
            };
            canvas.set_tool_mode(once);
        });
        cx.notify();
    }

    /// Draws a cloud and measures a wall, then leaves a polyline or an
    /// area half placed, once the canvas has a size.
    fn stage(&mut self, stage: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            this.update(cx, |this, cx| {
                let p = DVec2::new;
                let cloud = [p(430., 190.), p(570., 190.), p(570., 370.), p(430., 370.)];
                this.play(Mode::Draw(DrawKind::Cloud), &cloud, true, cx);
                let wall = [p(1., 239.), p(219., 241.)];
                this.play(Mode::Measure(MeasureKind::Length), &wall, false, cx);
                let (mode, points) = match stage.as_str() {
                    "measure" => (
                        Mode::Measure(MeasureKind::Area),
                        vec![p(1., 241.), p(399., 241.), p(399., 399.), p(1., 399.)],
                    ),
                    "typed" => {
                        let points = [p(40., 300.), p(160., 300.), p(160., 340.)];
                        this.play(Mode::Measure(MeasureKind::Polyline), &points, false, cx);
                        this.canvas.update(cx, |canvas, cx| {
                            for text in ["1", ".", "5"] {
                                canvas.input(ViewInput::Text(text.into()), cx);
                            }
                        });
                        return;
                    }
                    "close" => (
                        Mode::Draw(DrawKind::Polygon),
                        vec![p(40., 280.), p(180., 270.), p(150., 370.), p(43., 283.)],
                    ),
                    "callout" => {
                        let item = Callout::new("Pump P-101", p(120., 300.), p(160., 350.));
                        let placed = Placement::default();
                        let id = this.canvas.update(cx, |canvas, cx| {
                            let id = canvas.insert_item(
                                MARKUP,
                                Arc::new(item.clone()),
                                placed,
                                "",
                                cx,
                            )?;
                            canvas.edit_text((MARKUP, id), Part::BODY, cx);
                            Some(id)
                        });
                        this.callouts.extend(id.map(|id| (id, item)));
                        return;
                    }
                    "centre" => {
                        this.press(
                            Mode::Draw(DrawKind::Ellipse),
                            p(110., 310.),
                            p(170., 350.),
                            cx,
                        );
                        return;
                    }
                    _ => (
                        Mode::Draw(DrawKind::Polyline),
                        vec![p(40., 300.), p(120., 300.), p(120., 360.), p(221., 242.)],
                    ),
                };
                this.play(mode, &points, false, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Presses at `from` and drags to `to` holding Alt, so that the shape
    /// grows about its centre, without a release.
    fn press(&mut self, mode: Mode, from: DVec2, to: DVec2, cx: &mut Context<Self>) {
        self.set_mode(mode, cx);
        self.canvas.update(cx, |canvas, cx| {
            let modifiers = Modifiers::ALT;
            let (from, to) = (canvas.world_to_screen(from), canvas.world_to_screen(to));
            let button = Button::Left;
            let down = ViewInput::Down {
                button,
                position: from,
                modifiers,
                clicks: 1,
            };
            canvas.input(down, cx);
            for t in [0.5, 1.] {
                let position = from.lerp(to, t);
                canvas.input(
                    ViewInput::Move {
                        position,
                        modifiers,
                    },
                    cx,
                );
            }
        });
    }

    /// Clicks through world points with a tool; the last is only hovered
    /// unless `finish` double clicks it.
    fn play(&mut self, mode: Mode, points: &[DVec2], finish: bool, cx: &mut Context<Self>) {
        self.set_mode(mode, cx);
        self.canvas.update(cx, |canvas, cx| {
            let modifiers = Modifiers::NONE;
            for (i, world) in points.iter().enumerate() {
                let position = canvas.world_to_screen(*world);
                canvas.input(
                    ViewInput::Move {
                        position,
                        modifiers,
                    },
                    cx,
                );
                let last = i + 1 == points.len();
                let closes = matches!(mode, Mode::Measure(MeasureKind::Length));
                if last && !finish && !closes {
                    break;
                }
                for clicks in 1..=(1 + usize::from(last && finish)) {
                    let button = Button::Left;
                    canvas.input(
                        ViewInput::Down {
                            button,
                            position,
                            modifiers,
                            clicks,
                        },
                        cx,
                    );
                    canvas.input(
                        ViewInput::Up {
                            button,
                            position,
                            modifiers,
                        },
                        cx,
                    );
                }
            }
        });
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = theme::metrics();
        let modes = std::iter::once((
            Mode::Select,
            graphite_ui::strings::Text::CanvasToolSelect.get(),
        ))
        .chain(DrawKind::ALL.map(|kind| (Mode::Draw(kind), kind.label().get())))
        .chain(MeasureKind::ALL.map(|kind| (Mode::Measure(kind), kind.label().get())));
        let buttons = modes.enumerate().map(|(i, (mode, label))| {
            PushButton::new(("mode", i), label)
                .small()
                .ghost()
                .selected(self.mode == mode)
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
        });
        let bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(m.s4))
            .p(px(m.s8))
            .children(buttons)
            .child(
                PushButton::new("sticky", "Sticky")
                    .small()
                    .ghost()
                    .selected(self.sticky)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sticky = !this.sticky;
                        this.set_mode(this.mode, cx);
                    })),
            )
            .child(div().flex_1())
            .child(graphite_ui::text::small(self.reading.clone()));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette().background)
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(CanvasPane::new(&self.canvas)),
            )
    }
}

fn window_options(cx: &App) -> WindowOptions {
    let parsed = std::env::var("GRAPHITE_UI_SIZE").ok().and_then(|wanted| {
        let (width, height) = wanted.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    let (width, height) = parsed.unwrap_or((1280., 800.));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        focus: std::env::var_os("GRAPHITE_UI_BACKGROUND").is_none(),
        ..WindowOptions::default()
    }
}

fn main() {
    application()
        .with_assets(Assets::default())
        .run(|cx: &mut App| {
            graphite_ui::init(cx);
            theme::set_appearance(
                theme::Appearance::from_dark(std::env::var_os("GRAPHITE_UI_DARK").is_some()),
                cx,
            );
            open_window(window_options(cx), cx, |window, cx| {
                window.set_window_title("Drafting");
                cx.new(|cx| Demo::new(window, cx))
            })
            .expect("failed to open the drafting window");
        });
}
