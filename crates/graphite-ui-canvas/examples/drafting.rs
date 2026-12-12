//! A floor plan to draw and measure on: the plan's walls are given to the
//! canvas as segments to snap to, shapes are drawn into a layer of their
//! own with undo, and measurements read in metres at the plan's scale.
//! Shape tools return to Select after each shape unless Sticky is on; a
//! Space tap arms the last one again, and Space held mid-drag moves the
//! shape. `GRAPHITE_DRAFTING_STAGE=draw` (or `measure`, `close`, `centre`)
//! stages that gesture mid-way, for captures. `GRAPHITE_UI_DARK=1` starts dark,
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
use graphite_ui_canvas::{
    Calibration, CanvasEvent, CanvasPane, CanvasView, DecimalUnits, DrawKind, DrawTool, Ellipse,
    GridLayer, GridStyle, Item, ItemId, ItemLayer, LayerId, LayerProps, Length, MeasureKind,
    MeasureTool, Measurement, Paint, PaintCx, Painter, Placement, Polyline, SegmentIndex,
    SelectTool, ShapeStyle, Stroke, Token, ToolCursor, ToolMode, UnitFormat, WorldRect, commands,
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
                CanvasEvent::Measured(measurement) => measurement,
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
        };
        if let Ok(stage) = std::env::var("GRAPHITE_DRAFTING_STAGE") {
            demo.stage(stage, cx);
        }
        demo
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
                        .join_within(Duration::from_millis(600));
                    canvas.set_tool(Box::new(tool), cx);
                    canvas.set_tool_cursor(Some(ToolCursor::dot(Token::Danger)), cx);
                }
                Mode::Measure(kind) => {
                    let scale = Calibration::uniform(SCALE);
                    let tool = MeasureTool::new(kind).scale(scale).format(format);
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
                    "close" => (
                        Mode::Draw(DrawKind::Polygon),
                        vec![p(40., 280.), p(180., 270.), p(150., 370.), p(43., 283.)],
                    ),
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
