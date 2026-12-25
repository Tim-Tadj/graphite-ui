//! Five hundred generated drawing sheets in one canvas, drawn by the
//! example's own renderer threads at the scale the view rests at. A later
//! revision of the first sheet lies over its right part, tinted and multiplied.
//! `GRAPHITE_SHEETS_COUNT=1000` sets how many, `GRAPHITE_SHEETS_COLUMNS=5`
//! lays them out in rows instead of one column, `GRAPHITE_SHEETS_SCALE=0.3`
//! sets the zoom, `GRAPHITE_SHEETS_DELAY=40` makes each tile take that many
//! milliseconds longer, and `GRAPHITE_SHEETS_PAN=600` pans that many frames,
//! `GRAPHITE_SHEETS_STEP=30` logical pixels each, and prints frame, plan,
//! paint and tile times; `GRAPHITE_SHEETS_ZOOM=12` zooms in that many steps,
//! each left to rest until its tiles are drawn, and prints the canvas's time
//! in the frames of each kind. `GRAPHITE_UI_DARK=1`
//! starts dark, `GRAPHITE_UI_SIZE=1280x800` sizes the window and
//! `GRAPHITE_UI_BACKGROUND=1` opens it without the focus.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    Styled, Window, WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::prelude::*;
use graphite_ui::theme::{Palette, PaletteSource};
use graphite_ui::{Assets, Commands};
use graphite_ui_canvas::glam::{DAffine2, DVec2};
use graphite_ui_canvas::{
    Align, CanvasImage, CanvasPane, CanvasView, Drawing, LayerBlend, LayerProps, Length, Painter,
    RasterJob, RasterLayer, Rasterizer, ShapeStyle, Sheet, SheetLayer, SheetReply, SheetRequest,
    SheetSource, Stroke, TextStyle, Token, VelloCpu, WorldRect, commands,
};
use graphite_ui_view::View2d;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

fn env<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.parse().ok()
}

/// Landscape and portrait sheets in drawing units.
fn sheet_size(index: usize) -> DVec2 {
    match index % 5 {
        3 => DVec2::new(841., 1189.),
        _ => DVec2::new(1189., 841.),
    }
}

/// A sheet's content: a frame, a title block, a plan of rooms and notes. The
/// plan is narrower when `revised`.
fn sheet_drawing(index: usize, revised: bool) -> Drawing {
    let size = sheet_size(index);
    let mut painter = Painter::new();
    let line = |width| Stroke::new(Token::Text, Length::World(width));
    painter.rect(
        WorldRect::new(DVec2::ZERO, size),
        &ShapeStyle::filled(Token::Surface),
    );
    let frame = WorldRect::new(DVec2::splat(20.), size - 20.);
    painter.rect(frame, &ShapeStyle::stroked(line(1.4)));
    let title = WorldRect::new(frame.max - DVec2::new(300., 90.), frame.max);
    painter.rect(title, &ShapeStyle::stroked(line(0.9)));
    let text = |points| TextStyle::default().size(Length::World(points));
    painter.text(
        format!("Sheet {}", index + 1),
        title.min + DVec2::new(14., 38.),
        &text(26.),
    );
    let note = format!("Level {} plan · 1:100", index % 12 + 1);
    painter.text(note, title.min + DVec2::new(14., 70.), &text(13.));
    let rooms = 3 + index % 4;
    let plan = WorldRect::new(
        frame.min + 60.,
        DVec2::new(
            frame.max.x - if revised { 100. } else { 60. },
            title.min.y - 40.,
        ),
    );
    let step = plan.size() / rooms as f64;
    let tones = [Token::Accent, Token::Info, Token::Success, Token::Warning];
    for row in 0..rooms {
        for column in 0..rooms {
            let at = plan.min + step * DVec2::new(column as f64, row as f64);
            let room = WorldRect::new(at, at + step);
            let tone = tones[(index + row * 3 + column) % tones.len()];
            let fill = graphite_ui_canvas::Paint::Faded(tone, 0.12);
            painter.rect(room, &ShapeStyle::filled(fill).stroke(line(0.7)));
            let label = text(step.y.min(step.x) * 0.09).align(Align::Center);
            let number = index * 100 + row * rooms + column + 1;
            painter.text(format!("Room {number}"), room.center(), &label);
            let door = at + DVec2::new(step.x * 0.5, step.y);
            painter.line(
                door,
                door + DVec2::new(step.x * 0.2, -step.y * 0.2),
                &line(0.5),
            );
        }
    }
    painter.finish()
}

struct Job {
    request: SheetRequest,
    reply: SheetReply,
    revised: bool,
}

/// What waits to be drawn, shared by the canvas and the renderer threads.
#[derive(Default)]
struct Queue {
    waiting: Mutex<Vec<Job>>,
    ready: Condvar,
    drawn: AtomicU64,
    micros: AtomicU64,
}

impl Queue {
    /// The next request: overviews first, then the newest scale, then the
    /// nearest; requests no longer wanted are dropped.
    fn next(&self) -> Job {
        let mut waiting = self.waiting.lock().unwrap();
        loop {
            waiting.retain(|job| !job.reply.is_cancelled());
            let rank = |request: &SheetRequest| {
                let order = (!request.overview, u64::MAX - request.generation);
                (order, request.distance)
            };
            let best = (0..waiting.len()).min_by(|a, b| {
                let (a, b) = (rank(&waiting[*a].request), rank(&waiting[*b].request));
                a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
            });
            match best {
                Some(best) => return waiting.swap_remove(best),
                None => waiting = self.ready.wait(waiting).unwrap(),
            }
        }
    }
}

/// The application's renderer: the canvas only queues requests here.
struct Renderer {
    queue: Arc<Queue>,
    revised: bool,
}

impl SheetSource for Renderer {
    fn request(&self, request: SheetRequest, reply: SheetReply) {
        let job = Job {
            request,
            reply,
            revised: self.revised,
        };
        self.queue.waiting.lock().unwrap().push(job);
        self.queue.ready.notify_one();
    }
}

fn render_loop(queue: Arc<Queue>, rasterizer: Arc<VelloCpu>, job: RasterJob, delay: u64) {
    loop {
        let Job {
            request,
            reply,
            revised,
        } = queue.next();
        let start = Instant::now();
        let to_pixels = DAffine2::from_scale(DVec2::splat(request.scale))
            * DAffine2::from_translation(-request.rect.min);
        let job = RasterJob {
            width: request.width,
            height: request.height,
            to_pixels,
            layers: vec![RasterLayer::new(vec![Arc::new(sheet_drawing(
                request.sheet,
                revised,
            ))])],
            ..job.clone()
        };
        let Some(pixels) = rasterizer.rasterize(&job, reply.cancel()) else {
            continue;
        };
        std::thread::sleep(Duration::from_millis(delay));
        match CanvasImage::from_bgra(pixels.width, pixels.height, pixels.bgra) {
            Some(image) => reply.finish(image),
            None => reply.fail("the tile has no pixels"),
        }
        let micros = start.elapsed().as_micros() as u64;
        queue.micros.fetch_add(micros, Ordering::Relaxed);
        queue.drawn.fetch_add(1, Ordering::Relaxed);
    }
}

struct Demo {
    canvas: Entity<CanvasView>,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let count = env("GRAPHITE_SHEETS_COUNT").unwrap_or(500);
        let columns: usize = env("GRAPHITE_SHEETS_COLUMNS").unwrap_or(1);
        let sheets = Sheet::grid((0..count).map(sheet_size), columns, 40.);
        let queue = Arc::new(Queue::default());
        // Paper stays white in the dark theme, as documents do.
        let light = Palette::new(&PaletteSource::LIGHT);
        let job = RasterJob {
            width: 1,
            height: 1,
            to_pixels: DAffine2::IDENTITY,
            pixel: 1.,
            turn: 0.,
            layers: Vec::new(),
            palette: light,
            family: theme::ui_family(),
            native_text: false,
            legibility: 3.,
            min_dash: 1.,
        };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        let delay = env("GRAPHITE_SHEETS_DELAY").unwrap_or(0);
        let rasterizer = Arc::new(VelloCpu::default());
        for _ in 0..threads {
            let (queue, rasterizer, job) = (queue.clone(), rasterizer.clone(), job.clone());
            std::thread::spawn(move || render_loop(queue, rasterizer, job, delay));
        }
        let paper = ShapeStyle::filled(Token::Surface.resolve(&light));
        let source = |revised| Renderer {
            queue: queue.clone(),
            revised,
        };
        let layer = SheetLayer::new(source(false), sheets).paper(paper);
        let sheet = sheet_size(0);
        let revision = SheetLayer::new(source(true), Sheet::grid([sheet], 1, 40.));
        let revised = LayerProps::new("Revision")
            .pickable(false)
            .tint(Token::Danger.resolve(&light))
            .blend(LayerBlend::Multiply)
            .clip(WorldRect::new(DVec2::new(sheet.x * 0.4, 0.), sheet));
        let scale = env("GRAPHITE_SHEETS_SCALE").unwrap_or(0.9);
        let width = columns as f64 * 1229. - 40.;
        let canvas = cx.new(|cx| {
            CanvasView::new(cx)
                .with_layer(LayerProps::new("Sheets").pickable(false), layer)
                .with_layer(revised, revision)
                .with_view(View2d {
                    center: DVec2::new(width / 2., 380. / scale),
                    scale,
                    ..View2d::default()
                })
        });
        Commands::register(commands(canvas.read(cx).preset()), cx).detach();
        let focus = canvas.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let zoom = env::<usize>("GRAPHITE_SHEETS_ZOOM");
        if let Some(frames) = zoom.or(env("GRAPHITE_SHEETS_PAN")) {
            let pan = Pan {
                canvas: canvas.clone(),
                queue,
                left: frames,
                zoom: zoom.map(|_| (0, 0)),
                rows: Vec::new(),
                pixels: env("GRAPHITE_SHEETS_STEP").unwrap_or(30.),
                last: Instant::now(),
                drawn: 0,
                frames: Vec::new(),
            };
            window.on_next_frame(move |window, cx| pan.step(window, cx));
        }
        Self { canvas }
    }
}

/// A scripted pan down the sheets, a few logical pixels a frame, that records
/// each frame: its interval, plan and paint times and the tiles that arrived.
struct Pan {
    canvas: Entity<CanvasView>,
    queue: Arc<Queue>,
    left: usize,
    pixels: f64,
    last: Instant,
    drawn: u64,
    frames: Vec<(f64, f64, f64, u64)>,
    /// A zoom instead: the frames into the step under way and those it has
    /// rested for; and of each frame, whether the view moved, the canvas's
    /// time and the tiles that arrived.
    zoom: Option<(usize, usize)>,
    rows: Vec<(bool, f64, u64)>,
}

impl Pan {
    fn step(mut self, window: &mut Window, cx: &mut App) {
        let stats = self.canvas.read(cx).stats();
        let drawn = self.queue.drawn.load(Ordering::Relaxed);
        let interval = self.last.elapsed().as_secs_f64() * 1e3;
        self.frames
            .push((interval, stats.plan_ms, stats.paint_ms, drawn - self.drawn));
        if let Some((moved, rested)) = self.zoom {
            self.rows
                .push((moved <= Self::MOVES, stats.frame_ms, drawn - self.drawn));
            self.drawn = drawn;
            if self.left == 0 {
                return self.report_zoom();
            }
            // In for one half of the steps and out for the other.
            let factor = if self.left % 12 < 6 { 1.07 } else { 1. / 1.07 };
            let still = stats.source_pending == 0 && stats.tiles_pending == 0;
            self.zoom = Some(match (moved < Self::MOVES, still && rested >= 20) {
                (true, _) => (moved + 1, 0),
                (false, true) => {
                    self.left -= 1;
                    (0, 0)
                }
                (false, false) => (moved + 1, if still { rested + 1 } else { 0 }),
            });
            if moved < Self::MOVES {
                self.canvas.update(cx, |canvas, cx| {
                    let mut view = *canvas.view();
                    view.scale *= factor;
                    canvas.set_view(view, cx);
                });
            }
            self.canvas.update(cx, |_, cx| cx.notify());
            return window.on_next_frame(move |window, cx| self.step(window, cx));
        }
        (self.last, self.drawn) = (Instant::now(), drawn);
        if self.left == 0 {
            return self.report(stats.source_pending);
        }
        self.left -= 1;
        self.canvas.update(cx, |canvas, cx| {
            let mut view = *canvas.view();
            view.center.y += self.pixels / view.scale;
            canvas.set_view(view, cx);
        });
        window.on_next_frame(move |window, cx| self.step(window, cx));
    }
    /// The frames of a zoom step that move the view.
    const MOVES: usize = 8;

    fn report_zoom(&self) {
        let tiles: u64 = self.rows.iter().map(|row| row.2).sum();
        println!("tiles drawn {tiles}");
        for (name, moving) in [("zooming", true), ("resting", false)] {
            let rows = self.rows.iter().skip(10).filter(|row| row.0 == moving);
            let mut ms: Vec<f64> = rows.clone().map(|row| row.1).collect();
            ms.sort_by(f64::total_cmp);
            let at = |q: usize| ms[(ms.len() * q / 100).min(ms.len() - 1)];
            println!(
                "{name}: frames {} · canvas ms p50 {:.2} p99 {:.2} max {:.2}, {} over 16.7 · most tiles in a frame {}",
                ms.len(),
                at(50),
                at(99),
                at(100),
                ms.iter().filter(|ms| **ms > 1e3 / 60.).count(),
                rows.map(|row| row.2).max().unwrap_or(0),
            );
        }
        std::process::exit(0);
    }
    fn report(&self, pending: usize) {
        // The first frames open the window and draw the first tiles.
        let frames = &self.frames[self.frames.len().min(10)..];
        let column = |pick: fn(&(f64, f64, f64, u64)) -> f64| {
            let mut values: Vec<f64> = frames.iter().map(pick).collect();
            values.sort_by(f64::total_cmp);
            let mean = values.iter().sum::<f64>() / values.len().max(1) as f64;
            let high = values[(values.len() * 95 / 100).min(values.len() - 1)];
            (mean, high, values[values.len() - 1])
        };
        // Tiles that arrived during one frame are first painted in the next.
        let mean_paint = |fresh: bool| {
            let pairs = frames.windows(2).map(|pair| (pair[0].3, pair[1].2));
            let of: Vec<_> = pairs.filter(|(tiles, _)| (*tiles > 0) == fresh).collect();
            let tiles = of.iter().map(|f| f.0).sum::<u64>() as f64 / of.len().max(1) as f64;
            let paint = of.iter().map(|f| f.1).sum::<f64>() / of.len().max(1) as f64;
            (paint, tiles, of.len())
        };
        let drawn = self.queue.drawn.load(Ordering::Relaxed).max(1);
        let each = self.queue.micros.load(Ordering::Relaxed) as f64 / drawn as f64 / 1e3;
        let (still, _, still_frames) = mean_paint(false);
        let (fresh, tiles, fresh_frames) = mean_paint(true);
        println!(
            "frames {} · tiles drawn {drawn} ({each:.1} ms each) · pending {pending}",
            frames.len()
        );
        for (name, (mean, high, max)) in [
            ("frame", column(|f| f.0)),
            ("plan", column(|f| f.1)),
            ("paint", column(|f| f.2)),
        ] {
            println!("{name} ms: mean {mean:.2} · p95 {high:.2} · max {max:.2}");
        }
        println!(
            "paint ms: {still:.2} over {still_frames} frames without new tiles · {fresh:.2} over {fresh_frames} frames with {tiles:.1} new tiles each"
        );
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
                window.set_window_title("Sheets");
                cx.new(|cx| Demo::new(window, cx))
            })
            .expect("failed to open the sheets window");
        });
}
