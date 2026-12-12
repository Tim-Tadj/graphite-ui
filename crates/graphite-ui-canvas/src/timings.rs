//! Phase 1 targets at 100 000 items; run with
//! `cargo test -p graphite-ui-canvas --release timings -- --ignored --nocapture`.
use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::item::{Item, ItemId, PaintCx};
use crate::layer::{CanvasLayer, DrawQuery, DrawSink, ItemLayer, LayerProps, Placement};
use crate::paint::{Align, Length, Paint, ShapeStyle, Stroke, TextStyle, Token};
use crate::plan::{Frame, LayerEntry, PlanInput, plan};
use crate::raster::{RasterJob, RasterLayer, Rasterizer, VelloCpu};
use crate::state::CanvasState;
#[cfg(feature = "raster-gpu")]
use crate::text::SystemText;
use crate::tiles::Revisions;
use glam::{DAffine2, DVec2};
use graphite_ui_view::{Cancel, LodPolicy, View2d};
use std::sync::Arc;
use std::time::Instant;

/// A node; `true` gives its label a size in pixels, legible at any zoom.
struct Node(usize, bool);

impl Item for Node {
    fn bounds(&self) -> WorldRect {
        WorldRect::new(DVec2::new(-40., -15.), DVec2::new(40., 15.))
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        let style = ShapeStyle::filled(Paint::Faded(Token::Accent, 0.2))
            .stroke(Stroke::new(Token::Accent, Length::Pixels(1.)));
        painter.rect(self.bounds(), &style);
        painter.line(
            DVec2::new(40., 0.),
            DVec2::new(60., 0.),
            &Stroke::hairline(Token::Muted),
        );
        let text = TextStyle::default()
            .size(if self.1 {
                Length::Pixels(12.)
            } else {
                Length::World(12.)
            })
            .align(Align::Center)
            .angle(if self.0.is_multiple_of(5) { 0.6 } else { 0. });
        painter.text(format!("N{}", self.0), DVec2::ZERO, &text);
    }
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

/// Replaces every item of a layer whose draw order a wide draw has built.
#[test]
#[ignore = "a benchmark: run explicitly"]
fn bulk_replace() {
    for count in [10_000, 100_000] {
        let node = |i: usize| -> Arc<dyn Item> { Arc::new(Node(i, false)) };
        let place = |i: usize| Placement::at(DVec2::new((i % 400) as f64, (i / 400) as f64) * 90.);
        let items = (0..count).map(|i| (ItemId(i as u64), node(i), place(i)));
        let mut layer = ItemLayer::from_items(items);
        let lod = LodPolicy::default();
        let query = DrawQuery {
            region: layer.bounds(),
            pixels_per_unit: 1.,
            lod: &lod,
            texts_only: false,
            max_texts: usize::MAX,
            hidden: &[],
        };
        layer.draw(&query, &mut DrawSink::default());
        let start = Instant::now();
        for i in 0..count {
            layer.insert_placed(ItemId(i as u64), node(i), place(i));
        }
        let replaced = ms(start);
        let start = Instant::now();
        layer.draw(&query, &mut DrawSink::default());
        println!(
            "replace {count} items: {replaced:.1} ms, next wide draw {:.1} ms",
            ms(start)
        );
    }
}

#[test]
#[ignore = "a benchmark: run explicitly"]
fn hundred_thousand_items() {
    for pixel_labels in [false, true] {
        run(pixel_labels);
    }
}

fn run(pixel_labels: bool) {
    const N: usize = 100_000;
    let side = (N as f64).sqrt() as usize;
    let start = Instant::now();
    let layer = ItemLayer::from_items((0..N).map(|i| {
        let at = DVec2::new((i % side) as f64 * 100., (i / side) as f64 * 50.);
        (
            ItemId(i as u64),
            Arc::new(Node(i, pixel_labels)) as Arc<dyn Item>,
            Placement::at(at),
        )
    }));
    let build = ms(start);
    let bounds = layer.bounds();
    let size = DVec2::new(1920., 1080.);
    let mut state = CanvasState {
        layers: vec![LayerEntry {
            id: crate::layer::LayerId(0),
            props: LayerProps::new("nodes"),
            layer: Box::new(layer),
        }],
        size,
        ..CanvasState::default()
    };
    let mut overview = View2d::default();
    overview.fit([bounds.min, bounds.max], size, &Default::default());
    let close = View2d {
        center: bounds.center(),
        scale: 1.5,
        ..overview
    };
    let (revisions, mut lod) = (Revisions::default(), LodPolicy::default());
    lod.max_labels = 1000;
    let plan_at = |state: &CanvasState, view: View2d| {
        let start = Instant::now();
        let made = plan(&PlanInput {
            layers: &state.layers,
            frame: Frame {
                view,
                size,
                pixel: 1.,
            },
            raster: crate::plan::RasterPose::of(&view),
            tile_size: 512,
            revisions: &revisions,
            lod: &lod,
            label_min_scale: 0.,
            pointer: None,
            live: false,
            hidden: &Default::default(),
        });
        (ms(start), made)
    };
    let (first_plan, _) = plan_at(&state, overview);
    let (overview_plan, made) = plan_at(&state, overview);
    let (close_plan, close_made) = plan_at(&state, close);
    assert!(close_made.labels.len() <= lod.max_labels);

    state.view = close;
    let start = Instant::now();
    let picks = 1000;
    for i in 0..picks {
        let at = DVec2::new((i * 37 % 1920) as f64, (i * 53 % 1080) as f64);
        std::hint::black_box(state.pick(at));
    }
    let pick = ms(start) / picks as f64;

    let grid = made.grid;
    let jobs: Vec<RasterJob> = made
        .bands
        .iter()
        .flat_map(|band| match band {
            crate::plan::Band::Tiles { keys, .. } => keys.clone(),
            crate::plan::Band::Native { .. } => Vec::new(),
        })
        .filter(|key| {
            let bounds = grid.tile_bounds(key.at);
            bounds.intersects(
                &Frame {
                    view: overview,
                    size,
                    pixel: 1.,
                }
                .visible(),
            )
        })
        .map(|key| {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: grid.tile_bounds(key.at),
                pixels_per_unit: grid.scale,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
            };
            state.layers[0].layer.draw(&query, &mut sink);
            RasterJob {
                width: 512,
                height: 512,
                to_pixels: grid.tile_transform(key.at),
                pixel: 1.,
                turn: 0.,
                layers: vec![RasterLayer {
                    opacity: 1.,
                    drawings: sink.drawings,
                }],
                palette: graphite_ui::theme::palette(),
                family: "".into(),
                native_text: true,
                legibility: 4.,
                min_dash: 1.,
            }
        })
        .collect();
    let rasterizer = Arc::new(VelloCpu::default());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    // Warm the font database and the per-thread contexts first.
    rasterizer.rasterize(&jobs[0], &Cancel::default());
    let start = Instant::now();
    std::thread::scope(|scope| {
        for chunk in jobs.chunks(jobs.len().div_ceil(threads)) {
            let rasterizer = rasterizer.clone();
            scope.spawn(move || {
                for job in chunk {
                    rasterizer.rasterize(job, &Cancel::default());
                }
            });
        }
    });
    let raster = ms(start);
    let gpu_raster = gpu_raster(&jobs);

    let entry = &mut state.layers[0];
    let layer = (entry.layer.as_mut() as &mut dyn std::any::Any)
        .downcast_mut::<ItemLayer>()
        .expect("an item layer");
    let start = Instant::now();
    let change = layer.transaction(|layer| {
        for i in 0..10_000 {
            let placement = layer.placement(ItemId(i)).expect("placed");
            let moved = Placement::transform(
                DAffine2::from_translation(DVec2::new(5., 0.)) * placement.transform,
            );
            layer.insert_placed(ItemId(i), Arc::new(Node(i as usize, pixel_labels)), moved);
        }
    });
    let replace = ms(start);
    assert_eq!(change.replaced.len(), 10_000);
    let (replan, _) = plan_at(&state, overview);
    assert!(made.labels.len() <= lod.max_labels);

    println!(
        "{N} items, labels in {}: build {build:.0} ms; plan overview {first_plan:.1} ms first, {overview_plan:.2} ms cached; \
         plan close-up {close_plan:.1} ms with {} labels ({} culled), overview {} labels; pick {pick:.3} ms; \
         raster {} overview tiles of 512 px on {threads} threads {raster:.0} ms, through VelloGpu {gpu_raster}; \
         replace 10 000 items {replace:.0} ms then replan {replan:.1} ms",
        if pixel_labels {
            "pixels"
        } else {
            "world units"
        },
        close_made.labels.len(),
        close_made.stats.labels_culled,
        made.labels.len(),
        jobs.len(),
    );
}

/// The same tiles through `VelloGpu`, once its shaders are compiled.
fn gpu_raster(jobs: &[RasterJob]) -> String {
    #[cfg(feature = "raster-gpu")]
    {
        use graphite_ui_view::{GpuPreference, RenderBackend};
        let gpu = crate::gpu::VelloGpu::new(GpuPreference::Auto, Arc::new(SystemText::new()));
        let start = Instant::now();
        if let backend @ RenderBackend::Cpu(_) = gpu.open() {
            return format!("skipped ({backend})");
        }
        let open = ms(start);
        gpu.rasterize(&jobs[0], &Cancel::default());
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let start = Instant::now();
        std::thread::scope(|scope| {
            for chunk in jobs.chunks(jobs.len().div_ceil(threads)) {
                let gpu = &gpu;
                scope.spawn(move || {
                    for job in chunk {
                        gpu.rasterize(job, &Cancel::default());
                    }
                });
            }
        });
        format!("{:.0} ms (device and shaders {open:.0} ms)", ms(start))
    }
    #[cfg(not(feature = "raster-gpu"))]
    {
        let _ = jobs;
        "off (no raster-gpu feature)".into()
    }
}

/// GPUI's per-frame cost of painting the same overview natively: the scene
/// built on the CPU, which every pan frame repeats; tiles skip it.
#[gpui::test]
#[ignore = "a benchmark: run explicitly"]
fn native_painter_at_overview(cx: &mut gpui::TestAppContext) {
    use crate::native::{Batch, Painting, paint_drawing};
    use graphite_ui::gpui_kit::{IntoElement, Render, Styled, canvas};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Bench {
        drawings: Vec<Arc<crate::drawing::Drawing>>,
        to_screen: DAffine2,
        ms: Rc<Cell<f64>>,
    }
    impl Render for Bench {
        fn render(
            &mut self,
            _: &mut graphite_ui::gpui_kit::Window,
            _: &mut graphite_ui::gpui_kit::Context<Self>,
        ) -> impl IntoElement {
            let (drawings, to_screen, ms) =
                (self.drawings.clone(), self.to_screen, self.ms.clone());
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let palette = graphite_ui::theme::palette();
                    let painting = Painting {
                        to_screen,
                        turn: 0.,
                        origin: bounds.origin,
                        palette: &palette,
                        opacity: 1.,
                        min_dash: 1.,
                        recolor: None,
                    };
                    let start = Instant::now();
                    let mut batch = Batch::new();
                    for drawing in &drawings {
                        paint_drawing(drawing, &painting, &mut batch, window, cx);
                    }
                    let paths = batch.finish(window);
                    ms.set(self::ms(start));
                    std::hint::black_box(paths);
                },
            )
            .size_full()
        }
    }

    cx.update(graphite_ui::init);
    const N: usize = 100_000;
    let side = (N as f64).sqrt() as usize;
    let layer = ItemLayer::from_items((0..N).map(|i| {
        let at = DVec2::new((i % side) as f64 * 100., (i / side) as f64 * 50.);
        (
            ItemId(i as u64),
            Arc::new(Node(i, false)) as Arc<dyn Item>,
            Placement::at(at),
        )
    }));
    let bounds = layer.bounds();
    let size = DVec2::new(1920., 1080.);
    let mut view = View2d::default();
    view.fit([bounds.min, bounds.max], size, &Default::default());
    let lod = LodPolicy::default();
    for (name, view) in [
        ("overview", view),
        ("close-up", View2d { scale: 1.5, ..view }),
    ] {
        let frame = Frame {
            view,
            size,
            pixel: 1.,
        };
        let mut sink = DrawSink::default();
        layer.draw(
            &DrawQuery {
                region: frame.visible(),
                pixels_per_unit: view.scale,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
            },
            &mut sink,
        );
        let count = sink.len();
        let to_screen = DAffine2::from_translation(size / 2.)
            * DAffine2::from_scale(DVec2::splat(view.scale))
            * DAffine2::from_translation(-view.center);
        let ms = Rc::new(Cell::new(0.));
        let (_, window) = cx.add_window_view(|_, _| Bench {
            drawings: sink.drawings,
            to_screen,
            ms: ms.clone(),
        });
        let mut frames = Vec::new();
        for _ in 0..3 {
            window.update(|window, cx| window.draw(cx).clear(cx));
            frames.push(ms.get());
        }
        println!(
            "native painter, {name}: {count} item drawings, scene built in {:.1} ms per frame (first {:.1} ms)",
            frames[2], frames[0]
        );
    }
}

/// P4.11: a ten million sample series drawn for a full-HD view.
#[test]
#[ignore = "a benchmark: run explicitly"]
fn ten_million_samples() {
    use crate::series::SampledLine;
    const N: usize = 10_000_000;
    let sample = |i: usize| DVec2::new(i as f64, (i as f64 * 0.001).sin() * 100. + (i % 97) as f64);
    let start = Instant::now();
    let mut line = SampledLine::new(crate::paint::Stroke::hairline(Token::Accent));
    line.extend((0..N).map(sample));
    let build = ms(start);
    let lod = LodPolicy::default();
    let draw = |line: &SampledLine, region: WorldRect| {
        let start = Instant::now();
        let mut sink = DrawSink::default();
        line.draw(
            &DrawQuery {
                region,
                pixels_per_unit: 1920. / region.size().x,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
            },
            &mut sink,
        );
        ms(start)
    };
    let all = WorldRect::new(DVec2::new(0., -200.), DVec2::new(N as f64, 200.));
    let near = WorldRect::new(DVec2::new(5e6, -200.), DVec2::new(5e6 + 20_000., 200.));
    let (overview, close) = (draw(&line, all), draw(&line, near));
    let start = Instant::now();
    line.extend((N..N + 10_000).map(sample));
    let append = ms(start);
    println!(
        "{N} samples: pyramid built in {build:.0} ms; a 1920 px view drawn in {overview:.2} ms over all, \
         {close:.2} ms over 20 000; 10 000 appended in {append:.2} ms"
    );
}

/// What a pointer move costs at 100 000 items: a whole canvas repaint
/// while a ruler watches the pointer, nothing otherwise.
#[gpui::test]
#[ignore = "a benchmark: run explicitly"]
fn pointer_moves(cx: &mut gpui::TestAppContext) {
    use crate::view::CanvasView;
    use graphite_ui_view::{Modifiers, ViewInput};
    use std::cell::Cell;
    use std::rc::Rc;

    cx.update(graphite_ui::init);
    const N: usize = 100_000;
    let side = (N as f64).sqrt() as usize;
    let layer = ItemLayer::from_items((0..N).map(|i| {
        let at = DVec2::new((i % side) as f64 * 100., (i / side) as f64 * 50.);
        (
            ItemId(i as u64),
            Arc::new(Node(i, true)) as Arc<dyn Item>,
            Placement::at(at),
        )
    }));
    let view = View2d {
        center: DVec2::new(5000., 2500.),
        scale: 1.,
        ..View2d::default()
    };
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_view(view)
            .with_rasterizer(Arc::new(VelloCpu::default()))
            .with_layer(LayerProps::new("nodes"), layer)
    });
    for _ in 0..6 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let notified = Rc::new(Cell::new(0));
    let count = notified.clone();
    cx.update(|_, cx| {
        cx.observe(&canvas, move |_, _| count.set(count.get() + 1))
            .detach()
    });
    const MOVES: usize = 50;
    for watched in [false, true] {
        let _watch = watched.then(|| canvas.read_with(cx, |c, _| c.watch_pointer()));
        notified.set(0);
        let mut total = 0.;
        for i in 0..MOVES {
            let position = DVec2::new(300. + i as f64 * 3., 200. + (i % 7) as f64);
            canvas.update(cx, |c, cx| {
                c.input(
                    ViewInput::Move {
                        position,
                        modifiers: Modifiers::default(),
                    },
                    cx,
                )
            });
            let start = Instant::now();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            total += ms(start);
        }
        let stats = canvas.read_with(cx, |c, _| c.stats());
        println!(
            "pointer moves, watched {watched}: {} of {MOVES} repaint; a repaint takes {:.2} ms ({} labels, {} tiles)",
            notified.get(),
            total / MOVES as f64,
            stats.labels_drawn,
            stats.tiles_drawn,
        );
    }
}

/// P6.7: a million item layer panned from cached tiles (the UI thread's
/// frame: input, plan and scene), and 100 000 items zoomed live, each
/// frame a whole-view raster through `VelloGpu`, in full and deferred to
/// what a 16 ms frame affords.
#[gpui::test]
#[ignore = "a benchmark: run explicitly"]
fn phase_six_targets(cx: &mut gpui::TestAppContext) {
    use crate::view::{CanvasView, defer_smallest, view_transform};
    use graphite_ui_view::{Modifiers, ViewInput};

    cx.update(graphite_ui::init);
    let grid = |n: usize| {
        let side = (n as f64).sqrt() as usize;
        ItemLayer::from_items((0..n).map(move |i| {
            let at = DVec2::new((i % side) as f64 * 100., (i / side) as f64 * 50.);
            let node = Arc::new(Node(i, false)) as Arc<dyn Item>;
            (ItemId(i as u64), node, Placement::at(at))
        }))
    };
    let view = View2d {
        center: DVec2::new(50_000., 25_000.),
        scale: 0.5,
        ..View2d::default()
    };
    let layer = grid(1_000_000);
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_view(view)
            .with_rasterizer(Arc::new(VelloCpu::default()))
            .with_layer(LayerProps::new("nodes"), layer)
    });
    for _ in 0..8 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let modifiers = Modifiers::default();
    let mut frames = Vec::new();
    for i in 0..60 {
        let start = Instant::now();
        canvas.update(cx, |c, cx| {
            let mut next = *c.view();
            next.pan(DVec2::new(if i < 30 { 4. } else { -4. }, 0.));
            c.set_view(next, cx);
            let position = DVec2::new(400., 300.);
            c.input(
                ViewInput::Move {
                    position,
                    modifiers,
                },
                cx,
            );
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        frames.push(ms(start));
    }
    let mean = frames.iter().sum::<f64>() / frames.len() as f64;
    let worst = frames.iter().copied().fold(0., f64::max);
    println!(
        "1 000 000 items panned from tiles: {mean:.2} ms a frame on the UI thread, worst {worst:.2} ms"
    );

    let layer = grid(N_ZOOM);
    let size = DVec2::new(1920., 1080.);
    let mut overview = View2d::default();
    let bounds = layer.bounds();
    overview.fit([bounds.min, bounds.max], size, &Default::default());
    let lod = LodPolicy::default();
    let jobs: Vec<RasterJob> = [1., 2., 4.]
        .iter()
        .map(|zoom| {
            let view = View2d {
                scale: overview.scale * zoom,
                ..overview
            };
            let frame = Frame {
                view,
                size,
                pixel: 1.,
            };
            let mut sink = DrawSink::default();
            layer.draw(
                &DrawQuery {
                    region: frame.visible(),
                    pixels_per_unit: view.scale,
                    lod: &lod,
                    texts_only: false,
                    max_texts: usize::MAX,
                    hidden: &[],
                },
                &mut sink,
            );
            RasterJob {
                width: size.x as u32,
                height: size.y as u32,
                to_pixels: view_transform(&view, size),
                pixel: 1.,
                turn: 0.,
                layers: vec![RasterLayer {
                    opacity: 1.,
                    drawings: sink.drawings,
                }],
                palette: graphite_ui::theme::palette(),
                family: graphite_ui::theme::ui_family(),
                native_text: true,
                legibility: 4.,
                min_dash: 1.,
            }
        })
        .collect();
    println!(
        "{N_ZOOM} items zoomed live: {}",
        live_zoom(jobs, defer_smallest)
    );
}

const N_ZOOM: usize = 100_000;

/// Whole-view rasters through `VelloGpu` at each zoom, then deferred to a
/// tenth of the items, as a pacer short of time would.
fn live_zoom(
    jobs: Vec<RasterJob>,
    defer: fn(&mut [RasterLayer], usize, &DAffine2) -> usize,
) -> String {
    #[cfg(feature = "raster-gpu")]
    {
        use crate::text::TextEngine;
        use graphite_ui_view::{GpuPreference, RenderBackend};
        let text = Arc::new(SystemText::new());
        let gpu = crate::gpu::VelloGpu::new(GpuPreference::Auto, text.clone());
        if let backend @ RenderBackend::Cpu(_) = gpu.open() {
            return format!("skipped ({backend})");
        }
        // An application has loaded its fonts before it zooms.
        text.shape("N0", Some(&jobs[0].family), 12.);
        gpu.rasterize(&jobs[0], &Cancel::default());
        let mut parts = Vec::new();
        for mut job in jobs {
            let items: usize = job.layers.iter().map(|l| l.drawings.len()).sum();
            let start = Instant::now();
            gpu.rasterize(&job, &Cancel::default());
            let full = ms(start);
            let to_pixels = job.to_pixels;
            defer(&mut job.layers, items / 10, &to_pixels);
            let start = Instant::now();
            gpu.rasterize(&job, &Cancel::default());
            parts.push(format!(
                "{items} drawn {full:.1} ms ({:.0} fps), a tenth {:.1} ms",
                1e3 / full,
                ms(start)
            ));
        }
        parts.join("; ")
    }
    #[cfg(not(feature = "raster-gpu"))]
    {
        let _ = (jobs, defer);
        "off (no raster-gpu feature)".into()
    }
}

/// What handing one 512 pixel tile to GPUI costs by the way its pixels are
/// given: the conversion, and for straight RGBA the copy made on the UI
/// thread when it is first painted.
#[test]
#[ignore = "a benchmark: run explicitly"]
fn tile_pixels_to_gpui() {
    use crate::bitmap::CanvasImage;
    const SIDE: u32 = 512;
    const RUNS: u32 = 200;
    let pixels = |alpha: u8| -> Vec<u8> {
        let bytes = (0..SIDE * SIDE * 4).map(|i| if i % 4 == 3 { alpha } else { (i % 97) as u8 });
        bytes.collect()
    };
    type Make = fn(Vec<u8>) -> Option<CanvasImage>;
    let ways: [(&str, u8, Make); 5] = [
        ("from_rgba, then the UI thread's copy", 255, |p| {
            CanvasImage::from_rgba(SIDE, SIDE, p)
        }),
        ("from_premultiplied, translucent", 128, |p| {
            CanvasImage::from_premultiplied(SIDE, SIDE, p)
        }),
        ("from_premultiplied, opaque", 255, |p| {
            CanvasImage::from_premultiplied(SIDE, SIDE, p)
        }),
        ("from_opaque", 255, |p| {
            CanvasImage::from_opaque(SIDE, SIDE, p)
        }),
        ("from_bgra", 255, |p| CanvasImage::from_bgra(SIDE, SIDE, p)),
    ];
    for (name, alpha, make) in ways {
        let pixels = pixels(alpha);
        let mut total = 0.;
        for _ in 0..RUNS {
            let given = pixels.clone();
            let start = Instant::now();
            let image = make(given).expect("a tile");
            std::hint::black_box(image.native());
            total += ms(start);
        }
        println!("{name}: {:.3} ms a tile", total / f64::from(RUNS));
    }
}

/// UI-SH-010: a box swept over 10,000 items with a live preview, then
/// held with every one highlighted: the UI thread's work per move and frame.
#[gpui::test]
#[ignore = "a benchmark: run explicitly"]
fn preview_of_ten_thousand(cx: &mut gpui::TestAppContext) {
    use crate::item::Rect;
    use crate::tools::SelectTool;
    use crate::view::CanvasView;
    use graphite_ui_view::{Button, Modifiers, ViewInput};

    cx.update(graphite_ui::init);
    let layer = ItemLayer::from_items((0..10_000).map(|i| {
        let at = DVec2::new((i % 100) as f64, (i / 100) as f64) * 10. + 1.;
        let rect = WorldRect::new(at, at + DVec2::splat(7.));
        let item: Arc<dyn Item> = Arc::new(Rect::new(rect, ShapeStyle::filled(Token::Accent)));
        (ItemId(i), item, Placement::default())
    }));
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(VelloCpu::default()))
            .with_layer(LayerProps::new("items"), layer)
    });
    canvas.update(cx, |c, cx| {
        c.set_tool(Box::new(SelectTool::new().preview(true)), cx)
    });
    for _ in 0..6 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let none = Modifiers::NONE;
    // The grid fitted to the canvas, pressed just off its corner.
    canvas.update(cx, |c, cx| {
        let size = c.state().size();
        let fitted = View2d {
            center: DVec2::splat(500.),
            scale: size.min_element() / 1040.,
            ..View2d::default()
        };
        c.set_view(fitted, cx);
    });
    for _ in 0..6 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let screen = |world: DVec2, cx: &mut gpui::VisualTestContext| {
        canvas.read_with(cx, |c, _| c.world_to_screen(world))
    };
    let from = screen(DVec2::splat(-12.), cx);
    let to = screen(DVec2::splat(1003.), cx);
    canvas.update(cx, |c, cx| {
        let down = ViewInput::Down {
            button: Button::Left,
            position: from,
            modifiers: none,
            clicks: 1,
        };
        c.input(down, cx)
    });
    let mut moves = Vec::new();
    for i in 1..=120 {
        let position = from.lerp(to, i as f64 / 120.);
        let start = Instant::now();
        canvas.update(cx, |c, cx| {
            c.input(
                ViewInput::Move {
                    position,
                    modifiers: none,
                },
                cx,
            )
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        moves.push(ms(start));
    }
    let shown = canvas.read_with(cx, |c, _| c.state().preview().map_or(0, |p| p.len()));
    let mut held = Vec::new();
    for _ in 0..20 {
        canvas.update(cx, |_, cx| cx.notify());
        let start = Instant::now();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        held.push(ms(start));
    }
    let stats = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
        format!(
            "p50 {:.2} p99 {:.2} max {:.2} ms",
            at(0.5),
            at(0.99),
            at(1.)
        )
    };
    println!(
        "preview of {shown}: a move and its frame {}; a frame with all highlighted {}",
        stats(moves),
        stats(held)
    );
}

/// UI-MK-004 and the Space tap: what a pointer move costs a draw tool on
/// 10,000 items with snapping, through the canvas's input path, and what
/// telling a key's tap from a hold costs per input.
#[gpui::test]
#[ignore = "a benchmark: run explicitly"]
fn tool_input(cx: &mut gpui::TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use crate::view::CanvasView;
    use graphite_ui_view::{Button, Modifiers, ViewInput};

    cx.update(graphite_ui::init);
    const N: usize = 10_000;
    let side = (N as f64).sqrt() as usize;
    let layer = ItemLayer::from_items((0..N).map(|i| {
        let at = DVec2::new((i % side) as f64 * 100., (i / side) as f64 * 50.);
        (
            ItemId(i as u64),
            Arc::new(Node(i, true)) as Arc<dyn Item>,
            Placement::at(at),
        )
    }));
    let view = View2d {
        center: DVec2::new(5000., 2500.),
        scale: 0.25,
        ..View2d::default()
    };
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_view(view)
            .with_rasterizer(Arc::new(VelloCpu::default()))
            .with_layer(LayerProps::new("nodes"), layer)
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let stats = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
        format!(
            "p50 {:.4} p99 {:.4} max {:.4} ms",
            at(0.5),
            at(0.99),
            at(1.)
        )
    };
    let none = Modifiers::NONE;
    let path = |i: usize| DVec2::new(200. + (i % 300) as f64 * 2., 150. + (i % 97) as f64 * 3.);
    // (tool, the button held through the moves)
    for (name, kind, pressed) in [
        ("rectangle drag", DrawKind::Rectangle, true),
        ("polyline hover", DrawKind::Polyline, false),
        ("freehand stroke", DrawKind::Freehand, true),
    ] {
        let times = canvas.update(cx, |c, cx| {
            c.set_tool(Box::new(DrawTool::new(kind)), cx);
            let down = |position| ViewInput::Down {
                button: Button::Left,
                position,
                modifiers: none,
                clicks: 1,
            };
            c.input(down(path(0)), cx);
            if !pressed {
                let up = ViewInput::Up {
                    button: Button::Left,
                    position: path(0),
                    modifiers: none,
                };
                c.input(up, cx);
            }
            let times: Vec<f64> = (1..=2000)
                .map(|i| {
                    let start = Instant::now();
                    let position = path(i);
                    c.input(
                        ViewInput::Move {
                            position,
                            modifiers: none,
                        },
                        cx,
                    );
                    ms(start)
                })
                .collect();
            c.cancel(cx);
            c.cancel(cx);
            times
        });
        println!("{name} on {N} items, per move: {}", stats(times));
    }
    let mut tap = crate::view::KeyTap::default();
    let inputs = [
        ViewInput::KeyDown {
            key: "space".into(),
            modifiers: none,
        },
        ViewInput::Move {
            position: DVec2::new(1., 1.),
            modifiers: none,
        },
        ViewInput::KeyUp {
            key: "space".into(),
        },
    ];
    let times: Vec<f64> = (0..30_000)
        .map(|i| {
            let input = &inputs[i % 3];
            let start = Instant::now();
            std::hint::black_box(tap.input(input, false, Some(DVec2::ZERO), i as f64 * 1e-3));
            ms(start)
        })
        .collect();
    println!("tap or hold, per input: {}", stats(times));
}
