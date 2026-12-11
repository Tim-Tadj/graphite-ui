//! Ten thousand shapes, strokes and labels on one sheet, all in view: the
//! case a canvas of many small items must zoom, pan and take edits in.
//! `GRAPHITE_ITEMS_COUNT=10000` sets how many. `GRAPHITE_ITEMS_BENCH=400`
//! zooms that many frames within the scale tiles stretch to, as many past
//! it, then in steps that each rest; pans as many, then adds strokes one
//! at a time and removes them again, and prints each stage's frame
//! interval, the canvas's own time in the frame, its slowest frame and
//! those over 16.7 ms, and how long a stroke took to show and to leave; `GRAPHITE_ITEMS_LIVE=1` (or
//! `0`) forces zooms to draw the whole view each frame (or never to).
//! `GRAPHITE_UI_DARK=1` starts
//! dark, `GRAPHITE_UI_SIZE=1600x1000` sizes the window and
//! `GRAPHITE_UI_BACKGROUND=1` opens it without the focus.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    Styled, Window, WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::prelude::*;
use graphite_ui::{Assets, Commands};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    CanvasOptions, CanvasPane, CanvasView, Ellipse, InkSample, InkStroke, Item, ItemId, ItemLayer,
    ItemOp, Label, LayerId, LayerProps, Length, Paint, PathShape, Placement, Polyline, Rect,
    ShapeStyle, Stroke, TextStyle, Token, WorldRect, cloud_path, commands,
};
use graphite_ui_view::View2d;
use std::sync::Arc;
use std::time::Instant;

const SHEET: DVec2 = DVec2::new(3370., 2384.);
const ITEMS: LayerId = LayerId(1);

fn env<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.parse().ok()
}

/// A repeatable stream of numbers in 0..1 (splitmix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn point(&mut self, within: DVec2) -> DVec2 {
        DVec2::new(self.next(), self.next()) * within
    }
}

/// A wandering stroke of `count` samples from `at`.
fn stroke(random: &mut Random, at: DVec2, count: usize, paint: Token) -> InkStroke {
    let mut heading = random.next() * std::f64::consts::TAU;
    let mut samples = vec![InkSample::new(at, 0.)];
    for i in 1..count {
        heading += random.next() - 0.5;
        let from = samples[i - 1].at;
        samples.push(InkSample::new(
            from + DVec2::from_angle(heading) * 3.,
            i as f64 / 120.,
        ));
    }
    InkStroke::from_samples(paint, 1.5, &samples)
}

/// The `index`th item of the sheet: lines, boxes, ellipses, clouds, strokes
/// and labels in turn, each some tens of units across.
fn item(index: usize, random: &mut Random) -> Arc<dyn Item> {
    let at = random.point(SHEET - 80.) + 40.;
    let paints = [Token::Accent, Token::Danger, Token::Success, Token::Text];
    let paint = paints[index % paints.len()];
    let line = Stroke::new(paint, Length::Pixels(1.5));
    let size = DVec2::new(20. + random.next() * 40., 12. + random.next() * 30.);
    match index % 10 {
        0..=3 => {
            let mut points = vec![at];
            for _ in 0..3 + index % 5 {
                let last = points[points.len() - 1];
                points.push(last + (random.point(DVec2::splat(40.)) - 20.));
            }
            Arc::new(Polyline::new(points, line))
        }
        4 | 5 => {
            let style = ShapeStyle::filled(Paint::Faded(paint, 0.15)).stroke(line);
            Arc::new(Rect::new(WorldRect::new(at, at + size), style))
        }
        6 => Arc::new(Ellipse::new(at, size / 2., ShapeStyle::stroked(line))),
        7 => {
            let corners = [at, at + size.with_y(0.), at + size, at + size.with_x(0.)];
            Arc::new(PathShape::new(
                cloud_path(&corners, 6.),
                ShapeStyle::stroked(line),
            ))
        }
        8 => Arc::new(stroke(random, at, 40, paint)),
        _ => Arc::new(Label::new(
            format!("R{index}"),
            at,
            TextStyle::default().size(Length::World(9.)).paint(paint),
        )),
    }
}

struct Demo {
    canvas: Entity<CanvasView>,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let count: usize = env("GRAPHITE_ITEMS_COUNT").unwrap_or(10_000);
        let mut random = Random(7);
        let paper = ShapeStyle::filled(Token::Surface).stroke(Stroke::hairline(Token::Border));
        let mut sheet = ItemLayer::new();
        sheet.insert(
            ItemId(1),
            Rect::new(WorldRect::new(DVec2::ZERO, SHEET), paper),
        );
        let items = ItemLayer::from_items((0..count).map(|i| {
            let id = ItemId(i as u64 + 1);
            (id, item(i, &mut random), Placement::default())
        }));
        let canvas = cx.new(|cx| {
            let mut options = CanvasOptions::default().stats(true);
            options.live_zoom = env::<u8>("GRAPHITE_ITEMS_LIVE").map(|live| live != 0);
            CanvasView::new(cx)
                .with_options(options)
                .with_layer(LayerProps::new("Sheet").pickable(false), sheet)
                .with_layer(LayerProps::new("Items"), items)
        });
        Commands::register(commands(canvas.read(cx).preset()), cx).detach();
        let focus = canvas.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if let Some(frames) = env::<usize>("GRAPHITE_ITEMS_BENCH") {
            let bench = Bench {
                canvas: canvas.clone(),
                frames: frames.max(20),
                stage: Stage::Settle(0),
                home: View2d::default(),
                last: Instant::now(),
                rows: Vec::new(),
                random,
                added: None,
                shown: Vec::new(),
                strokes: Vec::new(),
                gone: Vec::new(),
                wanted: None,
                sharp: Vec::new(),
            };
            window.on_next_frame(move |window, cx| bench.step(window, cx));
        }
        Self { canvas }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// Waits for the tiles of the resting view, counting frames.
    Settle(usize),
    Zoom(usize),
    /// Past the scale tiles stretch to and back, so tiles are drawn anew.
    Wide(usize),
    /// Jumps of scale, each left to rest until its tiles are drawn.
    Steps(usize, Instant),
    Pan(usize),
    Add(usize),
    Remove(usize),
}

/// A scripted run that records every frame: its interval and the canvas's
/// own time in it, then how long each added stroke took to reach the screen.
struct Bench {
    canvas: Entity<CanvasView>,
    frames: usize,
    stage: Stage,
    home: View2d,
    last: Instant,
    /// The interval, the canvas's frame time and its plan time, per stage.
    rows: Vec<(&'static str, f64, f64, f64)>,
    random: Random,
    /// When the stroke not yet on screen was added, or the one still on
    /// it removed, and the frames since.
    added: Option<(Instant, usize)>,
    shown: Vec<(f64, usize)>,
    strokes: Vec<ItemId>,
    gone: Vec<(f64, usize)>,
    /// When a step's new tiles were first wanted, and how long each step's took.
    wanted: Option<Instant>,
    sharp: Vec<f64>,
}

impl Bench {
    const STROKES: usize = 40;
    /// The scales of the `steps` stage, as multiples of the resting one.
    const STEPS: [f64; 12] = [1.5, 2.3, 3.4, 5., 3.4, 2.3, 1.5, 1., 0.66, 0.44, 0.66, 1.];

    fn step(mut self, window: &mut Window, cx: &mut App) {
        let stats = self.canvas.read(cx).stats();
        let interval = self.last.elapsed().as_secs_f64() * 1e3;
        self.last = Instant::now();
        let name = match self.stage {
            Stage::Settle(_) => "",
            Stage::Zoom(_) => "zoom",
            Stage::Wide(_) => "wide",
            Stage::Steps(..) => "steps",
            Stage::Pan(_) => "pan",
            Stage::Add(_) => "add",
            Stage::Remove(_) => "remove",
        };
        self.rows
            .push((name, interval, stats.frame_ms, stats.plan_ms));
        let rested = stats.tiles_pending == 0 && stats.tiles_drawn > 0;
        if matches!(self.stage, Stage::Steps(..)) {
            match self.wanted {
                None if !rested => self.wanted = Some(Instant::now()),
                Some(since) if rested => {
                    self.sharp.push(since.elapsed().as_secs_f64() * 1e3);
                    self.wanted = None;
                }
                _ => {}
            }
        }
        let turn = |i: usize| (i as f64 / 90. * std::f64::consts::TAU).cos();
        let mut view = self.home;
        self.stage = match self.stage {
            Stage::Settle(n) if rested && n >= 30 => {
                self.home = *self.canvas.read(cx).view();
                Stage::Zoom(0)
            }
            Stage::Settle(n) => {
                if self.rows.len() == 1 {
                    self.canvas.update(cx, |canvas, cx| canvas.fit(cx));
                }
                view = *self.canvas.read(cx).view();
                Stage::Settle(if rested { n + 1 } else { 0 })
            }
            // Out to half the resting scale and back, so every item stays in view.
            Stage::Zoom(i) if i < self.frames => {
                view.scale *= 0.75 + 0.25 * turn(i);
                Stage::Zoom(i + 1)
            }
            Stage::Zoom(_) => Stage::Wide(0),
            Stage::Wide(i) if i < self.frames => {
                view.scale *= 8f64.powf(0.5 - 0.5 * turn(i));
                Stage::Wide(i + 1)
            }
            Stage::Wide(_) => Stage::Steps(0, Instant::now()),
            Stage::Steps(n, since) if n < Self::STEPS.len() => {
                view.scale *= Self::STEPS[n];
                if rested && since.elapsed().as_millis() > 250 {
                    Stage::Steps(n + 1, Instant::now())
                } else {
                    Stage::Steps(n, since)
                }
            }
            Stage::Steps(..) => Stage::Pan(0),
            Stage::Pan(i) if i < self.frames => {
                view.center.x += 200. * (1. - turn(i)) / view.scale;
                Stage::Pan(i + 1)
            }
            Stage::Pan(_) => Stage::Add(0),
            Stage::Add(Self::STROKES) if self.added.is_none() && rested => Stage::Remove(0),
            Stage::Add(n) => self.add(n, rested, stats.items_bridged > 0, cx),
            Stage::Remove(n) => self.remove(n, rested || stats.areas_patched > 0, cx),
        };
        if self.stage == Stage::Remove(Self::STROKES) && self.added.is_none() {
            return self.report(cx);
        }
        self.canvas.update(cx, |canvas, cx| {
            if *canvas.view() != view {
                canvas.set_view(view, cx);
            }
            cx.notify();
        });
        window.on_next_frame(move |window, cx| self.step(window, cx));
    }

    /// Adds a stroke once the last is in its tiles, and notes when each
    /// first reached the screen: drawn over the tiles, or in them.
    fn add(&mut self, n: usize, rested: bool, bridged: bool, cx: &mut App) -> Stage {
        if let Some((at, frames)) = &mut self.added {
            *frames += 1;
            if rested || bridged {
                self.shown.push((at.elapsed().as_secs_f64() * 1e3, *frames));
                self.added = None;
            }
            return Stage::Add(n);
        }
        if !rested || n == Self::STROKES {
            return Stage::Add(n);
        }
        let at = self.random.point(SHEET - 400.) + 200.;
        let ink = Arc::new(stroke(&mut self.random, at, 60, Token::Danger));
        let id = self.canvas.update(cx, |canvas, cx| {
            canvas.insert_item(ITEMS, ink, Placement::default(), "Stroke", cx)
        });
        self.strokes.extend(id);
        self.added = Some((Instant::now(), 0));
        Stage::Add(n + 1)
    }

    /// Removes a stroke once the last has left the screen, and notes when
    /// each did: drawn over in its tiles, or out of them.
    fn remove(&mut self, n: usize, gone: bool, cx: &mut App) -> Stage {
        if let Some((at, frames)) = &mut self.added {
            *frames += 1;
            if gone {
                self.gone.push((at.elapsed().as_secs_f64() * 1e3, *frames));
                self.added = None;
            }
            return Stage::Remove(n);
        }
        let Some(id) = self.strokes.pop() else {
            return Stage::Remove(Self::STROKES);
        };
        self.canvas.update(cx, |canvas, cx| {
            canvas.apply_transaction(ITEMS, &[ItemOp::remove(id)], cx);
        });
        self.added = Some((Instant::now(), 0));
        Stage::Remove(n + 1)
    }

    fn report(&self, cx: &App) {
        let quantile = |values: &mut Vec<f64>, q: f64| {
            values.sort_by(f64::total_cmp);
            values[((values.len() as f64 * q) as usize).min(values.len() - 1)]
        };
        let canvas = self.canvas.read(cx);
        let stats = canvas.stats();
        println!(
            "items {} of {} drawn, {} simplified, {} too small · tiles {} · tile ms {:.1} · scale {:.3} · {:?} · {:?}",
            stats.items_drawn,
            canvas.layer::<ItemLayer>(ITEMS).map_or(0, ItemLayer::len),
            stats.items_simplified,
            stats.items_dropped,
            stats.tiles_drawn,
            stats.raster_ms,
            canvas.view().scale,
            canvas.backend(),
            canvas.viewport_size()
        );
        for stage in ["zoom", "wide", "steps", "pan", "add", "remove"] {
            // The first frames of a stage still show the one before.
            let rows: Vec<_> = self.rows.iter().filter(|r| r.0 == stage).skip(3).collect();
            let column = |pick: fn(&(&str, f64, f64, f64)) -> f64| {
                let mut values: Vec<f64> = rows.iter().map(|r| pick(r)).collect();
                (quantile(&mut values, 0.5), quantile(&mut values, 0.99))
            };
            let (interval, canvas, plan) = (column(|r| r.1), column(|r| r.2), column(|r| r.3));
            let slowest = rows.iter().map(|r| r.2).fold(0., f64::max);
            let late = rows.iter().filter(|r| r.2 > 1e3 / 60.).count();
            println!(
                "{stage}: frames {} · interval ms p50 {:.2} p99 {:.2} · canvas ms p50 {:.2} p99 {:.2} max {slowest:.2}, {late} over 16.7 · plan ms p50 {:.2} p99 {:.2}",
                rows.len(),
                interval.0,
                interval.1,
                canvas.0,
                canvas.1,
                plan.0,
                plan.1
            );
        }
        let mut sharp = self.sharp.clone();
        println!(
            "steps: tiles of a new scale drawn in ms p50 {:.1} max {:.1}",
            quantile(&mut sharp, 0.5),
            quantile(&mut sharp, 1.)
        );
        for (name, taken) in [("to screen", &self.shown), ("off screen", &self.gone)] {
            let mut ms: Vec<f64> = taken.iter().map(|s| s.0).collect();
            let mut frames: Vec<f64> = taken.iter().map(|s| s.1 as f64).collect();
            println!(
                "stroke {name}: ms p50 {:.2} p99 {:.2} · frames p50 {:.0} max {:.0}",
                quantile(&mut ms, 0.5),
                quantile(&mut ms, 0.99),
                quantile(&mut frames, 0.5),
                quantile(&mut frames, 1.),
            );
        }
        std::process::exit(0);
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(palette().sunken)
            .child(CanvasPane::new(&self.canvas))
    }
}

fn window_options(cx: &App) -> WindowOptions {
    let parsed = std::env::var("GRAPHITE_UI_SIZE").ok().and_then(|wanted| {
        let (width, height) = wanted.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    let (width, height) = parsed.unwrap_or((1600., 1000.));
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
                window.set_window_title("Items");
                cx.new(|cx| Demo::new(window, cx))
            })
            .expect("failed to open the items window");
        });
}
