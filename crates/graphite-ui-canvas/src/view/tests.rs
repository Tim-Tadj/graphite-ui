use super::*;
use crate::commands::{ids, presets};
use crate::drawing::{Drawing, Painter};
use crate::geom::WorldRect;
use crate::item::Rect;
use crate::item::{HandleCursor, ItemId, Part};
use crate::layer::ItemLayer;
use crate::layer::{ItemOp, LayerBlend, LayerCache, LayerId, LayerProps};
use crate::paint::{ShapeStyle, Stroke, Token};
use crate::plan::Band;
use crate::raster::{RasterLayer, TilePixels};
use crate::segments::SegmentIndex;
use crate::state::{CanvasEvent, CanvasState, ItemKey, Link, Space2d};
use crate::tiles::TileKey;
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{
    AppContext, Bounds, Context, Corners, Entity, HitboxBehavior, IntoElement, MouseDownEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, RenderImage, ScrollEvent, Styled, Window,
    canvas, div, point, px, size,
};
use graphite_ui::gpui_kit::{
    Hsla, Modifiers, MouseButton, Rgba, ScrollDelta, TestAppContext, VisualTestContext,
};
use graphite_ui::theme::{self};
use graphite_ui::{Commands, UndoStack};
use graphite_ui_view::{
    Cancel, CancelStep, Clock, FrameHook, LoadStatus, SelectOp, SnapshotOptions, Tool, View2d,
    ViewInfo, ViewInput, actions,
};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn live_frames_defer_the_smallest_and_previews_follow_the_view() {
    let square = |side: f64| {
        let mut painter = Painter::new();
        let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(side));
        painter.rect(rect, &ShapeStyle::filled(Token::Accent));
        Arc::new(painter.finish())
    };
    let layer = |sides: &[f64]| RasterLayer::new(sides.iter().map(|s| square(*s)).collect());
    let sides = |layers: &[RasterLayer]| -> Vec<Vec<f64>> {
        let side = |d: &Arc<Drawing>| d.bounds().size().x;
        layers
            .iter()
            .map(|l| l.drawings.iter().map(side).collect())
            .collect()
    };
    // (layers, budget, then what is left and how many were deferred)
    type Case = (Vec<Vec<f64>>, usize, Vec<Vec<f64>>, usize);
    let cases: [Case; 3] = [
        (vec![vec![1., 5.]], 5, vec![vec![1., 5.]], 0),
        (
            vec![vec![4., 1., 9.], vec![2., 8.]],
            3,
            vec![vec![4., 9.], vec![8.]],
            2,
        ),
        (vec![vec![3., 3., 3.]], 2, vec![vec![3., 3.]], 1),
    ];
    for (i, (given, budget, left, deferred)) in cases.into_iter().enumerate() {
        let mut layers: Vec<RasterLayer> = given.iter().map(|s| layer(s)).collect();
        let cut = defer_smallest(&mut layers, budget, &DAffine2::IDENTITY);
        assert_eq!((sides(&layers), cut), (left, deferred), "case {i}");
    }

    let state = CanvasState {
        size: DVec2::new(200., 100.),
        view: View2d {
            scale: 2.,
            ..View2d::default()
        },
        ..CanvasState::default()
    };
    let size = state.size;
    // (the view a preview was drawn for, then where it lies now)
    let cases = [
        (state.view, WorldRect::new(DVec2::ZERO, size)),
        (
            View2d::default(),
            WorldRect::new(DVec2::new(-100., -50.), DVec2::new(300., 150.)),
        ),
        (
            View2d {
                rotation: 0.4,
                ..View2d::default()
            },
            WorldRect::new(DVec2::ZERO, size),
        ),
    ];
    for (view, expected) in cases {
        assert_eq!(preview_rect(&view, size, &state), expected, "{view:?}");
    }
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
}

/// Settles, then expects frames to load, draw and ask for nothing more. A
/// canvas that draws without end never settles: the test times out.
fn assert_idle(canvas: &Entity<CanvasView>, case: &str, cx: &mut VisualTestContext) {
    settle(cx);
    let notified = Rc::new(std::cell::Cell::new(false));
    let seen = notified.clone();
    let watch = cx.update(|_, cx| cx.observe(canvas, move |_, _| seen.set(true)));
    let before = canvas.read_with(cx, |c, _| c.stats().tiles_uploaded);
    settle(cx);
    let stats = canvas.read_with(cx, |c, _| c.stats());
    assert_eq!(stats.tiles_uploaded, before, "{case}");
    assert_eq!(
        (stats.tiles_pending, stats.source_pending),
        (0, 0),
        "{case}"
    );
    assert!(!notified.get(), "{case} asked for a frame");
    drop(watch);
}

#[gpui::test]
fn input_selects_zooms_and_pans(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let mut layer = ItemLayer::new();
    for (id, x) in [(1, 0.), (2, 100.)] {
        let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 40., 40.));
        layer.insert(
            ItemId(id),
            Rect::new(rect, ShapeStyle::filled(Token::Accent)),
        );
    }
    let view = View2d {
        center: DVec2::new(70., 20.),
        ..View2d::default()
    };
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(crate::raster::VelloCpu::default()))
            .with_view(view)
            .with_layer(LayerProps::new("items"), layer)
    });
    settle(cx);
    let read = |cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| (c.state.view, c.selection().rows().clone()))
    };
    let screen = |world: DVec2, cx: &mut VisualTestContext| {
        let at = canvas.read_with(cx, |c, _| c.world_to_screen(world));
        point(px(at.x as f32), px(at.y as f32))
    };
    let none = Modifiers::default();
    let key = |id| (LayerId(0), ItemId(id));

    let pressed = Rc::new(std::cell::Cell::new(None));
    let seen = pressed.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
            if let CanvasEvent::Pointer { input, world } = event
                && matches!(input, ViewInput::Down { .. })
            {
                seen.set(Some(*world));
            }
        })
        .detach()
    });
    let first = screen(DVec2::splat(20.), cx);
    cx.simulate_click(first, none);
    assert_eq!(
        read(cx).1.iter().copied().collect::<Vec<_>>(),
        vec![key(1)],
        "a click selects"
    );
    let world = pressed.get().expect("the press is reported");
    assert!(world.distance(DVec2::splat(20.)) < 1e-6, "in world units");
    let empty = screen(DVec2::new(70., 100.), cx);
    cx.simulate_click(empty, none);
    assert!(read(cx).1.is_empty(), "a click on nothing clears");

    let (from, to) = (
        screen(DVec2::new(-10., -10.), cx),
        screen(DVec2::new(150., 50.), cx),
    );
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(read(cx).1.len(), 2, "a box selects both");

    let anchor = DVec2::new(120., 30.);
    let at = screen(anchor, cx);
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..ScrollEvent::default()
    });
    settle(cx);
    let zoomed = read(cx).0;
    assert!(zoomed.scale > 1., "the wheel zooms in");
    let held = screen(anchor, cx);
    let slip = DVec2::new(
        f32::from(held.x - at.x).into(),
        f32::from(held.y - at.y).into(),
    )
    .length();
    assert!(slip < 0.5, "the point under the cursor moved {slip} px");

    let start = point(px(200.), px(200.));
    let end = point(px(230.), px(190.));
    cx.simulate_mouse_down(start, MouseButton::Middle, none);
    cx.simulate_mouse_move(end, MouseButton::Middle, none);
    cx.simulate_mouse_up(end, MouseButton::Middle, none);
    settle(cx);
    let panned = read(cx).0;
    let moved = (zoomed.center - panned.center) * zoomed.scale;
    assert!(
        moved.distance(DVec2::new(30., -10.)) < 1e-6,
        "middle drag pans {moved}"
    );
    let stats = canvas.read_with(cx, |c, _| c.stats());
    assert!(stats.tiles_wanted > 0 && stats.bands == 1, "{stats:?}");
    assert!(stats.items_drawn >= 2, "{stats:?}");
    // Past a tile's width only empty tiles start; the count is still
    // what is on screen.
    canvas.update(cx, |c, cx| {
        let mut next = *c.view();
        next.pan(DVec2::new(600., 0.));
        c.set_view(next, cx);
    });
    settle(cx);
    let stats = canvas.read_with(cx, |c, _| c.stats());
    assert!(stats.items_drawn >= 2, "{stats:?}");
}

#[gpui::test]
fn corner_overlays_never_overlap(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let options = CanvasOptions::default()
        .stats(true)
        .zoom_control(true)
        .scale_bar("mm")
        .minimap(true);
    let (_, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_options(options)
            .with_layer(LayerProps::new("items"), ItemLayer::new())
    });
    let names = [
        "canvas-zoom",
        "canvas-scale-bar",
        "canvas-minimap",
        "canvas-stats",
    ];
    for (width, height) in [(1280., 960.), (480., 260.)] {
        cx.simulate_resize(size(px(width), px(height)));
        settle(cx);
        let bounds = names.map(|name| cx.debug_bounds(name).expect(name));
        for (i, a) in bounds.iter().enumerate() {
            for (j, b) in bounds.iter().enumerate().skip(i + 1) {
                assert!(
                    !a.intersects(b),
                    "{} and {} at {width}x{height}: {a:?} {b:?}",
                    names[i],
                    names[j]
                );
            }
        }
    }
}

/// Two 40 unit squares at x 0 and 100 in an editable layer, at scale 1.
#[gpui::test]
fn sources_load_off_the_ui_thread_and_hooks_run_while_they_ask(cx: &mut TestAppContext) {
    use crate::bitmap::{CanvasImage, ImageSampling};
    use crate::series::SampledLine;
    use crate::source::{SourceTile, TileContent, TileLayer, TilePyramid, TileSource};
    struct White(TilePyramid);
    impl TileSource for White {
        fn pyramid(&self) -> &TilePyramid {
            &self.0
        }
        fn load(&self, _: SourceTile, _: &Cancel) -> Result<TileContent, String> {
            let image = CanvasImage::from_rgba(2, 2, vec![255; 16]).ok_or("size")?;
            Ok(TileContent::Image(image, ImageSampling::Linear))
        }
    }
    struct Grow(LayerId);
    impl FrameHook<Space2d> for Grow {
        fn before_plan(&mut self, _: &Clock, state: &mut CanvasState) -> bool {
            let Some(line) = state.layer_mut::<SampledLine>(self.0) else {
                return false;
            };
            let n = line.len();
            if n < 5 {
                line.extend([DVec2::new(n as f64, 0.)]);
            }
            line.len() < 5
        }
    }
    cx.update(graphite_ui::init);
    let extent = WorldRect::new(DVec2::ZERO, DVec2::splat(1024.));
    let tiles = TileLayer::new(White(TilePyramid::halving(extent, 3, 256)));
    let line = SampledLine::new(Stroke::hairline(Token::Accent));
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_layer(LayerProps::new("imagery"), tiles)
            .with_layer(LayerProps::new("series"), line)
    });
    canvas.update(cx, |c, cx| c.add_frame_hook(Grow(LayerId(1)), cx));
    for _ in 0..4 {
        settle(cx);
    }
    canvas.update(cx, |c, _| {
        let stats = c.stats();
        assert_eq!((stats.source_pending, stats.source_failed), (0, 0));
        assert!(c.quality().is_full(), "{:?}", c.quality());
        let line = c.layer::<SampledLine>(LayerId(1)).expect("the series");
        assert_eq!(line.len(), 5, "frames come while the hook asks");
    });
}

#[gpui::test]
fn sheets_are_asked_of_their_source_and_answers_draw_again(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let sheets = LayerProps::new("sheets");
    let tinted = sheets.clone().tint(theme::palette().accent);
    let away = WorldRect::new(DVec2::splat(-900.), DVec2::splat(-800.));
    // (props, and those set while requests are under way)
    sheets_draw_again(sheets.clone(), None, cx);
    sheets_draw_again(tinted, None, cx);
    sheets_draw_again(sheets.clone(), Some(sheets.clip(away)), cx);
}

fn sheets_draw_again(props: LayerProps, then: Option<LayerProps>, cx: &mut TestAppContext) {
    use crate::bitmap::CanvasImage;
    use crate::sheets::{Sheet, SheetLayer, SheetReply, SheetRequest, SheetSource};
    use std::sync::Mutex;
    type Asked = Arc<Mutex<Vec<(SheetRequest, SheetReply)>>>;
    struct Queue(Asked);
    impl SheetSource for Queue {
        fn request(&self, request: SheetRequest, reply: SheetReply) {
            self.0.lock().unwrap().push((request, reply));
        }
    }
    let asked = Asked::default();
    let tiled = props.styled() || then.is_some();
    let sheets = Sheet::column((0..500).map(|_| DVec2::new(400., 300.)), 20.);
    let layer = SheetLayer::new(Queue(asked.clone()), sheets);
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        let view = View2d {
            center: DVec2::new(200., 150.),
            ..View2d::default()
        };
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(crate::raster::VelloCpu::default()))
            .with_layer(props, layer)
            .with_view(view)
    });
    settle(cx);
    let pending = canvas.update(cx, |c, _| c.stats().source_pending);
    let waiting: Vec<_> = std::mem::take(&mut *asked.lock().unwrap());
    assert!(pending > 0 && waiting.len() < 40, "only sheets in view");
    assert!(waiting.iter().all(|(_, reply)| !reply.is_cancelled()));
    if let Some(props) = then {
        canvas.update(cx, |c, cx| c.set_layer_props(LayerId(0), props, cx));
        settle(cx);
    }
    // Answered off the UI thread, the canvas draws again by itself.
    let notified = Rc::new(std::cell::Cell::new(false));
    let seen = notified.clone();
    cx.update(|_, cx| cx.observe(&canvas, move |_, _| seen.set(true)).detach());
    let answers = cx.executor().spawn(async move {
        for (request, reply) in waiting {
            let bytes = vec![255; (request.width * request.height * 4) as usize];
            reply.finish(CanvasImage::from_bgra(request.width, request.height, bytes).unwrap());
        }
    });
    answers.detach();
    cx.run_until_parked();
    assert!(notified.get(), "it asked for a frame");
    assert_idle(&canvas, "all answered", cx);
    canvas.update(cx, |c, _| {
        assert_eq!(c.stats().source_pending, 0);
        let mut quality = c.quality();
        quality
            .0
            .retain(|d| !tiled || d.cause != graphite_ui_view::Cause::CpuBackend);
        assert!(quality.is_full(), "{quality:?}");
    });
}

#[gpui::test]
fn ink_reports_timed_samples_and_commits_on_release(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
            if matches!(
                event,
                CanvasEvent::InkSample(_) | CanvasEvent::InkCommitted(_)
            ) {
                seen.borrow_mut().push(event.clone());
            }
        })
        .detach()
    });
    canvas.update(cx, |c, cx| {
        c.set_tool(Box::new(crate::ink::InkTool::default()), cx)
    });
    let none = Modifiers::none();
    let path = [(10., 60.), (30., 70.), (50., 65.)].map(|(x, y)| point(px(x), px(y)));
    cx.simulate_mouse_down(path[0], MouseButton::Left, none);
    cx.simulate_mouse_move(path[1], MouseButton::Left, none);
    cx.simulate_mouse_move(path[2], MouseButton::Left, none);
    cx.simulate_mouse_up(path[2], MouseButton::Left, none);
    let events = events.borrow();
    let samples = events
        .iter()
        .filter(|e| matches!(e, CanvasEvent::InkSample(_)))
        .count();
    let Some(CanvasEvent::InkCommitted(stroke)) = events.last() else {
        panic!("committed last: {events:?}");
    };
    assert_eq!(
        (samples, stroke.len()),
        (4, 3),
        "the release repeats the last point"
    );
    assert!(stroke.windows(2).all(|w| w[0].time <= w[1].time));
    canvas.update(cx, |c, _| assert!(c.state().overlay.is_none()));
}

fn scene(cx: &mut TestAppContext) -> (Entity<CanvasView>, &mut VisualTestContext) {
    cx.update(graphite_ui::init);
    let mut layer = ItemLayer::new();
    for (id, x) in [(1, 0.), (2, 100.)] {
        let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 40., 40.));
        layer.insert(
            ItemId(id),
            Rect::new(rect, ShapeStyle::filled(Token::Accent)),
        );
    }
    let view = View2d {
        center: DVec2::new(70., 20.),
        ..View2d::default()
    };
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_view(view)
            .with_layer(LayerProps::new("items"), layer)
    });
    settle(cx);
    (canvas, cx)
}

fn snapshot(
    canvas: &Entity<CanvasView>,
    options: &SnapshotOptions,
    cx: &mut VisualTestContext,
) -> image::RgbaImage {
    let job = cx.update(|_, cx| canvas.read(cx).snapshot(options, cx));
    let taken = Rc::new(std::cell::RefCell::new(None));
    let into = taken.clone();
    cx.update(|_, cx| {
        cx.spawn(async move |_| *into.borrow_mut() = job.await)
            .detach()
    });
    cx.run_until_parked();
    taken.borrow_mut().take().expect("a snapshot")
}

/// The colour at `world` of the canvas's tiles over `shown`.
fn tiles_at(c: &CanvasView, world: DVec2, mut shown: [f32; 3]) -> [f32; 3] {
    let plan = c.plan.as_ref().expect("a plan");
    let size = f64::from(plan.grid.size);
    let at = (plan.grid.device(world) / size).floor().as_ivec2();
    for band in &plan.bands {
        let Band::Tiles { keys, .. } = band else {
            continue;
        };
        let key = keys.iter().find(|key| key.at == at).expect("a tile");
        let Some(image) = &c.tiles.get(key).expect("a drawn tile").image else {
            continue;
        };
        let pixel = plan.grid.tile_transform(at).transform_point2(world);
        let from = (pixel.y as usize * plan.grid.size as usize + pixel.x as usize) * 4;
        let bgra = &image.as_bytes(0).expect("pixels")[from..from + 4];
        let alpha = f32::from(bgra[3]) / 255.;
        for (shown, channel) in shown.iter_mut().zip([bgra[2], bgra[1], bgra[0]]) {
            *shown = f32::from(channel) * alpha + *shown * (1. - alpha);
        }
    }
    shown
}

/// A sheet of black ink on white paper over a brown one that ends before it,
/// and half-clear white beside them.
fn overlaid(cx: &mut TestAppContext) -> (Entity<CanvasView>, &mut VisualTestContext) {
    cx.update(graphite_ui::init);
    let below = strips(&[(0., 100., color(BROWN, 1.))]);
    let above = strips(&[
        (20., 160., color(WHITE, 1.)),
        (30., 50., color(BLACK, 1.)),
        (130., 150., color(BLACK, 1.)),
        (170., 190., color(WHITE, 0.5)),
    ]);
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        let options = CanvasOptions {
            background: color(WHITE, 1.),
            rest_ms: 0.,
            ..CanvasOptions::default()
        };
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(crate::raster::VelloCpu::default()))
            .with_options(options)
            .with_layer(LayerProps::new("below"), below)
            .with_layer(LayerProps::new("above"), above)
    });
    cx.simulate_resize(size(px(240.), px(160.)));
    settle(cx);
    (canvas, cx)
}

const WHITE: [f32; 3] = [255.; 3];
const BLACK: [f32; 3] = [0.; 3];
const BROWN: [f32; 3] = [204., 153., 102.];
const TINT: [f32; 3] = [51., 102., 204.];

fn color(rgb: [f32; 3], a: f32) -> Paint {
    let [r, g, b] = rgb.map(|c| c / 255.);
    Paint::Color(Rgba { r, g, b, a }.into())
}

/// Rectangles from one x to another, 60 high.
fn strips(rects: &[(f64, f64, Paint)]) -> ItemLayer {
    let mut layer = ItemLayer::new();
    for (id, (from, to, fill)) in rects.iter().enumerate() {
        let rect = WorldRect::new(DVec2::new(*from, 0.), DVec2::new(*to, 60.));
        let style = ShapeStyle::filled(*fill);
        layer.insert(ItemId(id as u64), Rect::new(rect, style));
    }
    layer
}

#[gpui::test]
fn layers_draw_with_their_tint_blend_and_clip(cx: &mut TestAppContext) {
    let (canvas, cx) = overlaid(cx);
    let tint: Hsla = Rgba {
        r: 0.2,
        g: 0.4,
        b: 0.8,
        a: 1.,
    }
    .into();
    let mix = |a: [f32; 3], b: [f32; 3], f: fn(f32, f32) -> f32| {
        std::array::from_fn(|i| f(a[i] / 255., b[i] / 255.) * 255.)
    };
    let product = mix(TINT, BROWN, |a, b| a * b);
    let plain = LayerProps::new("above");
    let left = WorldRect::new(DVec2::ZERO, DVec2::new(60., 60.));
    let multiplied = plain.clone().tint(tint).blend(LayerBlend::Multiply);
    let difference = plain.clone().blend(LayerBlend::Difference);
    // (props, then ink and paper over the sheet below, paper and ink past it,
    // half-clear white)
    let cases = [
        (plain.clone(), [BLACK, WHITE, WHITE, BLACK, WHITE]),
        (plain.clone().tint(tint), [TINT, WHITE, WHITE, TINT, WHITE]),
        (
            plain.clone().tint(tint.opacity(0.5)),
            [
                TINT.map(|c| c / 2.),
                WHITE,
                WHITE,
                TINT.map(|c| c / 2.),
                WHITE,
            ],
        ),
        (multiplied.clone(), [product, BROWN, WHITE, TINT, WHITE]),
        (
            multiplied.clone().opacity(0.5),
            [
                mix(product, BROWN, |a, b| (a + b) / 2.),
                BROWN,
                WHITE,
                mix(TINT, WHITE, |a, b| (a + b) / 2.),
                WHITE,
            ],
        ),
        (
            difference,
            [
                BROWN,
                mix(WHITE, BROWN, |a, b| a - b),
                BLACK,
                WHITE,
                WHITE.map(|c| c / 2.),
            ],
        ),
        (
            plain.clone().clip(left),
            [BLACK, BROWN, WHITE, WHITE, WHITE],
        ),
        (multiplied.clip(left), [product, BROWN, WHITE, WHITE, WHITE]),
        (
            plain.clone().clip(WorldRect::EMPTY),
            [BROWN, BROWN, WHITE, WHITE, WHITE],
        ),
        (plain.clone(), [BLACK, WHITE, WHITE, BLACK, WHITE]),
    ];
    let points = [40., 80., 120., 140., 180.].map(|x| DVec2::new(x, 30.));
    let decoy = plain.tint(tint.opacity(0.2));
    for (rotation, cache) in [(0., LayerCache::Raster), (0.4, LayerCache::Native)] {
        canvas.update(cx, |c, cx| {
            let view = View2d {
                center: DVec2::new(80., 30.),
                rotation,
                ..View2d::default()
            };
            c.set_view(view, cx);
            c.set_layer_props(LayerId(0), LayerProps::new("below").cache(cache), cx);
        });
        let mut frames = Vec::new();
        for (props, expected) in &cases {
            let props = props.clone().cache(cache);
            // Tiles of other props are under way as these are set.
            canvas.update(cx, |c, cx| c.set_layer_props(LayerId(1), decoy.clone(), cx));
            cx.update(|window, cx| window.draw(cx).clear(cx));
            canvas.update(cx, |c, cx| c.set_layer_props(LayerId(1), props.clone(), cx));
            settle(cx);
            let image = snapshot(&canvas, &SnapshotOptions::default(), cx);
            canvas.read_with(cx, |c, _| {
                for (world, expected) in points.iter().zip(expected) {
                    // A native layer is not in tiles.
                    let native = cache == LayerCache::Native && world.x < 100.;
                    let under = if native { BROWN } else { WHITE };
                    let screen = c.world_to_screen(*world) * image.width() as f64 / c.state.size.x;
                    let pixel = image.get_pixel(screen.x as u32, screen.y as u32).0;
                    let taken = [pixel[0], pixel[1], pixel[2]].map(f32::from);
                    let tiles = if props.styled() || cache == LayerCache::Raster {
                        tiles_at(c, *world, under)
                    } else {
                        taken
                    };
                    let outside = props.clip.is_some_and(|clip| !clip.contains(*world));
                    if outside && cache == LayerCache::Native {
                        assert_eq!(tiles_at(c, *world, TINT), TINT, "clear outside the clip");
                    }
                    for shown in [taken, tiles] {
                        assert!(
                            shown
                                .iter()
                                .zip(expected)
                                .all(|(a, b)| (a - b).abs() <= 1.5),
                            "{props:?} turned {rotation} at {world}: {shown:?}, not {expected:?}"
                        );
                    }
                }
                // White on white leaves no line, along its edges either.
                for x in (0..90).map(|i| 153. + 0.5 * f64::from(i)) {
                    let screen = c.world_to_screen(DVec2::new(x, 30.)) * image.width() as f64
                        / c.state.size.x;
                    let pixel = image.get_pixel(screen.x as u32, screen.y as u32).0;
                    let white = pixel.iter().all(|c| *c >= 254);
                    assert!(white || props.tint.is_none(), "{props:?} at {x}: {pixel:?}");
                }
            });
            frames.push(image);
        }
        assert_eq!(frames.first(), frames.last(), "default props again");
    }
}

/// Tiles that hold a native layer are drawn again when it changes, and only
/// then, also where the layer cannot say what changed.
#[gpui::test]
fn native_layers_in_tiles_draw_again_only_when_they_change(cx: &mut TestAppContext) {
    use crate::layer::ImmediateLayer;
    let (canvas, cx) = overlaid(cx);
    let ink = Rc::new(std::cell::Cell::new(WHITE));
    let inked = ink.clone();
    let live = ImmediateLayer::new(move |painter, _| {
        let rect = WorldRect::new(DVec2::new(110., 0.), DVec2::new(130., 60.));
        painter.rect(rect, &ShapeStyle::filled(color(inked.get(), 1.)));
    });
    let mixed = strips(&[(0., 160., color(WHITE, 1.))]);
    let Paint::Color(tint) = color(TINT, 1.) else {
        unreachable!()
    };
    let (plain, top) = (LayerProps::new("live"), LayerProps::new("top"));
    let (off, blended) = (
        top.clone().visible(false),
        top.clone().blend(LayerBlend::Multiply),
    );
    let (live, top) = canvas.update(cx, |c, cx| {
        let center = DVec2::new(80., 30.);
        c.set_view(
            View2d {
                center,
                ..View2d::default()
            },
            cx,
        );
        (
            c.add_layer(plain.clone(), live, cx),
            c.add_layer(top, mixed, cx),
        )
    });
    // (the live layer, the one above, black ink of the live layer as shown)
    for (props, above, black) in [
        (plain.clone().tint(tint), off, TINT),
        (plain.clone(), blended.clone(), BLACK),
        (plain.visible(false), blended, WHITE),
    ] {
        let case = format!("{props:?} below {above:?}");
        canvas.update(cx, |c, cx| {
            c.set_layer_props(live, props, cx);
            c.set_layer_props(top, above, cx);
        });
        for (color, shown) in [(WHITE, WHITE), (BLACK, black)] {
            ink.set(color);
            canvas.update(cx, |_, cx| cx.notify());
            assert_idle(&canvas, &case, cx);
            let at = DVec2::new(120., 30.);
            let taken = canvas.read_with(cx, |c, _| tiles_at(c, at, WHITE));
            assert_eq!(taken, shown, "{case}");
        }
    }
    canvas.update(cx, |c, cx| {
        let native = LayerProps::new("below").cache(LayerCache::Native);
        c.set_layer_props(LayerId(0), native, cx);
    });
    assert_idle(&canvas, "native items below a blend", cx);
    canvas.update(cx, |c, cx| {
        c.update_layer::<ItemLayer, _>(LayerId(0), cx, |layer| {
            *layer = strips(&[(0., 100., color(BLACK, 1.))]);
        });
    });
    assert_idle(&canvas, "changed items below a blend", cx);
    let taken = canvas.read_with(cx, |c, _| tiles_at(c, DVec2::new(10., 30.), WHITE));
    assert_eq!(taken, BLACK, "changed items below a blend");
}

/// A layer with a style has tiles of its own, and a change of props draws
/// again only the tiles that show it.
#[gpui::test]
fn a_change_of_props_draws_that_layer_again(cx: &mut TestAppContext) {
    let (canvas, cx) = overlaid(cx);
    let tinted = |name: &'static str| LayerProps::new(name).tint(theme::palette().accent);
    let all = [
        LayerProps::new("below"),
        LayerProps::new("above"),
        tinted("tinted"),
        LayerProps::new("mixed").blend(LayerBlend::Multiply),
        tinted("top"),
    ];
    canvas.update(cx, |c, cx| {
        for props in &all[2..] {
            let mut layer = ItemLayer::new();
            let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(60.));
            let style = ShapeStyle::filled(Token::Accent);
            layer.insert(ItemId(0), Rect::new(rect, style));
            c.add_layer(props.clone(), layer, cx);
        }
    });
    settle(cx);
    let sets = |cx: &mut VisualTestContext| -> Vec<(u32, Vec<TileKey>)> {
        canvas.read_with(cx, |c, _| {
            let bands = &c.plan.as_ref().expect("a plan").bands;
            let tiles = bands.iter().filter_map(|band| match band {
                Band::Tiles { set, keys, .. } => Some((*set, keys.clone())),
                Band::Native { .. } => None,
            });
            tiles.collect()
        })
    };
    let ids = |sets: &[(u32, Vec<TileKey>)]| sets.iter().map(|set| set.0).collect::<Vec<_>>();
    assert_eq!(ids(&sets(cx)), [0, 2, 3, 4], "plain neighbours share");
    // (the layer changed, the tile sets drawn again)
    for (index, redrawn) in [(0, vec![0, 3]), (2, vec![2, 3]), (3, vec![3]), (4, vec![4])] {
        let before = sets(cx);
        let props = all[index].clone().opacity(0.5);
        canvas.update(cx, |c, cx| {
            c.set_layer_props(LayerId(index as u32), props, cx)
        });
        settle(cx);
        let mut after = sets(cx);
        after.retain(|set| !before.contains(set));
        assert_eq!(ids(&after), redrawn, "layer {index}");
    }
}

#[gpui::test]
fn snapshots_draw_a_region_at_any_size(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let origin = canvas.read_with(cx, |c, _| c.world_to_screen(DVec2::ZERO));
    let accent = theme::palette().accent.to_rgb();
    // (transparent, then the alpha between the items)
    for (transparent, gap) in [(false, 255), (true, 0)] {
        let mut options = SnapshotOptions::default();
        options.region = Some([origin.x, origin.y, 140., 40.]);
        (options.size, options.scale, options.transparent) = (Some((70, 20)), 4., transparent);
        let image = snapshot(&canvas, &options, cx);
        assert_eq!(image.dimensions(), (280, 80));
        // World (20, 20) is inside the first item; (70, 20) is between them.
        let item = image.get_pixel(40, 40).0;
        let expected = [accent.r, accent.g, accent.b].map(|c| (c * 255.).round() as u8);
        assert!(
            item[..3]
                .iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 2)
        );
        assert_eq!(image.get_pixel(140, 40).0[3], gap, "{transparent}");
    }
}

fn at(canvas: &Entity<CanvasView>, world: DVec2, cx: &mut VisualTestContext) -> Point<Pixels> {
    let p = canvas.read_with(cx, |c, _| c.world_to_screen(world));
    point(px(p.x as f32), px(p.y as f32))
}

fn bounds(canvas: &Entity<CanvasView>, id: u64, cx: &mut VisualTestContext) -> WorldRect {
    canvas.read_with(cx, |c, _| {
        c.state.item_bounds((LayerId(0), ItemId(id))).unwrap()
    })
}

#[gpui::test]
fn gestures_edit_items_through_transactions_and_history(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
            if matches!(
                event,
                CanvasEvent::Edited(_) | CanvasEvent::EditRequested(_)
            ) {
                seen.borrow_mut().push(event.clone());
            }
        })
        .detach()
    });
    canvas.update(cx, |c, _| {
        c.set_history(Some(history.clone()));
        c.state.snap_enabled = false;
    });
    let none = Modifiers::default();
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let square =
        |x: f64, y: f64, side: DVec2| WorldRect::new(DVec2::new(x, y), DVec2::new(x, y) + side);
    let side = DVec2::splat(40.);
    // (name, select first, press, release, modifiers, item, its bounds after, event)
    type Case = (
        &'static str,
        Vec<u64>,
        DVec2,
        DVec2,
        Modifiers,
        u64,
        WorldRect,
        &'static str,
    );
    let cases: Vec<Case> = vec![
        (
            "drag an item moves it",
            vec![],
            DVec2::new(20., 20.),
            DVec2::new(50., 27.),
            none,
            1,
            square(30., 7., side),
            "edited",
        ),
        (
            "a corner handle reshapes it",
            vec![1],
            DVec2::new(70., 47.),
            DVec2::new(90., 60.),
            none,
            1,
            WorldRect::new(DVec2::new(30., 7.), DVec2::new(90., 60.)),
            "edited",
        ),
        (
            "the box of two resizes both",
            vec![1, 2],
            DVec2::new(140., 60.),
            DVec2::new(250., 60.),
            none,
            2,
            square(170., 0., DVec2::new(80., 40.)),
            "edited",
        ),
        (
            "alt drag asks for copies",
            vec![],
            DVec2::new(240., 20.),
            DVec2::new(240., 120.),
            alt,
            2,
            square(170., 0., DVec2::new(80., 40.)),
            "requested",
        ),
    ];
    // A pan that leaves the view a part of a pixel off the whole pixels a plan rounds to.
    canvas.update(cx, |c, cx| {
        let mut view = *c.view();
        view.center += DVec2::new(0.37, 0.21);
        c.set_view(view, cx);
    });
    for (name, select, from, to, modifiers, id, expected, event) in cases {
        canvas.update(cx, |c, cx| {
            let keys: Vec<ItemKey> = select.iter().map(|i| (LayerId(0), ItemId(*i))).collect();
            c.select(SelectOp::Replace, &keys, cx);
        });
        settle(cx);
        let (a, b) = (at(&canvas, from, cx), at(&canvas, to, cx));
        canvas.update(cx, |c, _| c.plan = None);
        cx.simulate_mouse_down(a, MouseButton::Left, modifiers);
        let sprite = |c: &CanvasView| c.lift_sprite.as_ref().map(|s| Arc::as_ptr(&s.image));
        let pressed = canvas.read_with(cx, |c, _| sprite(c));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let kept = canvas.read_with(cx, |c, _| sprite(c));
        assert_eq!(
            kept, pressed,
            "{name}: the sprite made at the press is the one the first frame blits"
        );
        cx.simulate_mouse_move(b, MouseButton::Left, modifiers);
        let lifted = canvas.read_with(cx, |c, _| {
            c.state.hidden.values().map(Vec::len).sum::<usize>()
        });
        assert!(lifted > 0, "{name}: lifted out of the tiles while dragged");
        let mid_drag = canvas.read_with(cx, |c, _| {
            c.state
                .lifted
                .iter()
                .map(|l| (l.bounds.transform(&l.transform), l.transform))
                .collect::<Vec<_>>()
        });
        let delta = to - from;
        let shown_expected = if event == "requested" {
            WorldRect::new(expected.min + delta, expected.max + delta)
        } else {
            expected
        };
        let blit = !mid_drag.is_empty()
            && mid_drag
                .iter()
                .all(|(_, t)| t.matrix2 == glam::DMat2::IDENTITY && *t == mid_drag[0].1)
            && mid_drag[0].1.translation != DVec2::ZERO;
        if blit {
            assert!(
                mid_drag.iter().any(|(shown, _)| {
                    (shown.min - shown_expected.min).length() < 1e-6
                        && (shown.max - shown_expected.max).length() < 1e-6
                }),
                "{name}: mid-drag lifted bounds {:?} != {shown_expected:?}",
                mid_drag.iter().map(|(shown, _)| *shown).collect::<Vec<_>>()
            );
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
            let (sprite_rect, to_screen, turn) = canvas
                .read_with(cx, |c, _| {
                    c.lift_sprite.as_ref().map(|s| {
                        let plan = c.plan.as_ref().expect("a plan mid-drag");
                        (s.rect, plan.to_screen, plan.turn)
                    })
                })
                .unwrap_or_else(|| panic!("{name}: blitted sprite kept after a frame"));
            let shift = to_screen.matrix2.mul_vec2(mid_drag[0].1.translation);
            let (blitted, placed) = canvas.update(cx, |c, _| {
                let drawings: Vec<Arc<Drawing>> =
                    c.state.lifted.iter().map(|l| l.drawing.clone()).collect();
                let palette = c.palette;
                let painting = crate::native::Painting {
                    to_screen,
                    turn,
                    origin: point(px(0.), px(0.)),
                    palette: &palette,
                    opacity: 1.,
                    min_dash: c.options.lod.min_dash_pixels,
                    recolor: None,
                };
                let bounds = Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(c.state.size.x as f32), px(c.state.size.y as f32)),
                );
                let mut batch = crate::native::Batch::new();
                let blitted = c.paint_lifted(&drawings, &painting, bounds, shift, &mut batch);
                let placed = batch.entries.iter().map(|e| e.bounds).collect::<Vec<_>>();
                (blitted, placed)
            });
            let want = WorldRect::new(sprite_rect.min + shift, sprite_rect.max + shift);
            assert!(blitted, "{name}: lifted items blitted mid-drag");
            assert_eq!(placed.len(), 1, "{name}: one recorded blit, got {placed:?}");
            assert!(
                (placed[0].min - want.min).length() < 1.
                    && (placed[0].max - want.max).length() < 1.,
                "{name}: recorded blit {:?} != moved sprite {want:?}",
                placed[0]
            );
            let covered = placed[0].transform(&to_screen.inverse());
            assert!(
                covered.min.x <= shown_expected.min.x + 1.
                    && covered.min.y <= shown_expected.min.y + 1.
                    && covered.max.x >= shown_expected.max.x - 1.
                    && covered.max.y >= shown_expected.max.y - 1.,
                "{name}: blit covers {shown_expected:?}, got {covered:?}"
            );
        }
        cx.simulate_mouse_up(b, MouseButton::Left, modifiers);
        settle(cx);
        assert!(
            canvas.read_with(cx, |c, _| c.state.hidden.is_empty()),
            "{name}: back in the tiles"
        );
        let found = bounds(&canvas, id, cx);
        assert!(
            (found.min - expected.min).length() < 1e-6
                && (found.max - expected.max).length() < 1e-6,
            "{name}: {found:?}"
        );
        let last = events.borrow().last().cloned();
        let kind = match last {
            Some(CanvasEvent::Edited(_)) => "edited",
            Some(CanvasEvent::EditRequested(_)) => "requested",
            _ => "none",
        };
        assert_eq!(kind, event, "{name}");
    }
    // Two nudges are one step; undo walks back gesture by gesture.
    canvas.update(cx, |c, cx| {
        c.select(SelectOp::Replace, &[(LayerId(0), ItemId(1))], cx);
        c.run_command(ids::NUDGE_RIGHT, cx);
        c.run_command(ids::NUDGE_RIGHT_FAR, cx);
    });
    assert_eq!(bounds(&canvas, 1, cx).min, DVec2::new(41., 7.));
    let steps = history.read_with(cx, |h, _| h.position());
    assert_eq!(steps, 4, "move, reshape, resize and one nudge step");
    for (undone, x) in [(1, 30.), (2, 30.), (3, 30.), (4, 0.)] {
        cx.update(|window, cx| UndoStack::undo(&history, window, cx));
        assert_eq!(bounds(&canvas, 1, cx).min.x, x, "after {undone} undos");
    }
    cx.update(|window, cx| UndoStack::redo(&history, window, cx));
    assert_eq!(bounds(&canvas, 1, cx).min.x, 30., "redo moves again");
}

/// The sprite a press makes is the one the first frame blits, at pixel ratios the view's scale
/// does not multiply into exactly.
#[gpui::test]
fn the_press_sprite_is_kept_at_fractional_pixel_ratios(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let mut layer = ItemLayer::new();
    let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(40.));
    layer.insert(
        ItemId(1),
        Rect::new(rect, ShapeStyle::filled(Token::Accent)),
    );
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(crate::raster::VelloCpu::default()))
            .with_layer(LayerProps::new("items"), layer)
    });
    settle(cx);
    let area = canvas.read_with(cx, |c, _| c.state.size);
    let bounds = Bounds::new(
        point(px(0.), px(0.)),
        size(px(area.x as f32), px(area.y as f32)),
    );
    // (device pixels per logical pixel, view scale)
    for (pixel, scale) in [(1., 1.), (1.5, 0.6), (1.25, 0.35), (1.75, 0.6)] {
        cx.simulate_scale_factor_change(pixel as f32);
        canvas.update(cx, |c, cx| {
            let mut view = *c.view();
            view.scale = scale;
            view.center = DVec2::new(20.37, 20.21);
            c.set_view(view, cx);
            c.select(SelectOp::Replace, &[(LayerId(0), ItemId(1))], cx);
        });
        settle(cx);
        let (made, kept) = canvas.update(cx, |c, cx| {
            let sprite = |c: &CanvasView| c.lift_sprite.as_ref().map(|s| Arc::as_ptr(&s.image));
            c.raster = crate::plan::RasterPose::of(&c.state.view);
            c.plan = None;
            let position = c.world_to_screen(DVec2::new(20., 20.));
            let modifiers = graphite_ui_view::Modifiers::NONE;
            c.handle(
                ViewInput::Move {
                    position,
                    modifiers,
                },
                cx,
            );
            let button = graphite_ui_view::Button::Left;
            c.handle(
                ViewInput::Down {
                    button,
                    position,
                    modifiers,
                    clicks: 1,
                },
                cx,
            );
            let made = sprite(c);
            c.prepare(bounds, pixel as f32, cx);
            let plan = c.plan.as_ref().expect("a plan");
            let (to_screen, turn, palette) = (plan.to_screen, plan.turn, c.palette);
            let painting = crate::native::Painting {
                to_screen,
                turn,
                origin: point(px(0.), px(0.)),
                palette: &palette,
                opacity: 1.,
                min_dash: c.options.lod.min_dash_pixels,
                recolor: None,
            };
            let drawings: Vec<Arc<Drawing>> =
                c.state.lifted.iter().map(|l| l.drawing.clone()).collect();
            let mut batch = crate::native::Batch::new();
            c.paint_lifted(&drawings, &painting, bounds, DVec2::ZERO, &mut batch);
            (made, sprite(c))
        });
        assert!(
            made.is_some(),
            "pixel {pixel}, scale {scale}: a sprite at the press"
        );
        assert_eq!(kept, made, "pixel {pixel}, scale {scale}");
        canvas.update(cx, |c, cx| {
            let up = ViewInput::Up {
                button: graphite_ui_view::Button::Left,
                position: c.world_to_screen(DVec2::new(20., 20.)),
                modifiers: graphite_ui_view::Modifiers::NONE,
            };
            c.handle(up, cx);
        });
        settle(cx);
    }
}

/// The sprite a press makes is the one the first frame blits in the rest window after a
/// zoom: tiles still stand at the rested scale while the view is already zoomed.
#[gpui::test]
fn the_press_sprite_is_kept_in_the_rest_window_after_a_zoom(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let mut layer = ItemLayer::new();
    let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(40.));
    layer.insert(
        ItemId(1),
        Rect::new(rect, ShapeStyle::filled(Token::Accent)),
    );
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(crate::raster::VelloCpu::default()))
            .with_layer(LayerProps::new("items"), layer)
    });
    settle(cx);
    let area = canvas.read_with(cx, |c, _| c.state.size);
    let bounds = Bounds::new(
        point(px(0.), px(0.)),
        size(px(area.x as f32), px(area.y as f32)),
    );
    // (device pixels per logical pixel, rested scale, zoomed scale)
    for (pixel, rested, zoomed) in [(1.5, 1., 0.6), (1.75, 1., 1.6)] {
        cx.simulate_scale_factor_change(pixel as f32);
        canvas.update(cx, |c, cx| {
            let mut view = *c.view();
            view.scale = rested;
            view.center = DVec2::new(20.37, 20.21);
            c.set_view(view, cx);
            c.raster = crate::plan::RasterPose::of(&view);
            view.scale = zoomed;
            c.set_view(view, cx);
            c.select(SelectOp::Replace, &[(LayerId(0), ItemId(1))], cx);
        });
        let (made, kept) = canvas.update(cx, |c, cx| {
            let sprite = |c: &CanvasView| c.lift_sprite.as_ref().map(|s| Arc::as_ptr(&s.image));
            assert_eq!(c.raster.scale, rested, "the rest window is still open");
            c.plan = None;
            let position = c.world_to_screen(DVec2::new(20., 20.));
            let modifiers = graphite_ui_view::Modifiers::NONE;
            c.handle(
                ViewInput::Move {
                    position,
                    modifiers,
                },
                cx,
            );
            c.handle(
                ViewInput::Down {
                    button: graphite_ui_view::Button::Left,
                    position,
                    modifiers,
                    clicks: 1,
                },
                cx,
            );
            let made = sprite(c);
            c.prepare(bounds, pixel as f32, cx);
            let plan = c.plan.as_ref().expect("a plan");
            let (to_screen, turn, palette) = (plan.to_screen, plan.turn, c.palette);
            let painting = crate::native::Painting {
                to_screen,
                turn,
                origin: point(px(0.), px(0.)),
                palette: &palette,
                opacity: 1.,
                min_dash: c.options.lod.min_dash_pixels,
                recolor: None,
            };
            let drawings: Vec<Arc<Drawing>> =
                c.state.lifted.iter().map(|l| l.drawing.clone()).collect();
            let mut batch = crate::native::Batch::new();
            c.paint_lifted(&drawings, &painting, bounds, DVec2::ZERO, &mut batch);
            (made, sprite(c))
        });
        assert!(
            made.is_some(),
            "pixel {pixel}, rested {rested}, zoomed {zoomed}: a sprite at the press"
        );
        assert_eq!(
            kept, made,
            "pixel {pixel}, rested {rested}, zoomed {zoomed}"
        );
        canvas.update(cx, |c, cx| {
            let up = ViewInput::Up {
                button: graphite_ui_view::Button::Left,
                position: c.world_to_screen(DVec2::new(20., 20.)),
                modifiers: graphite_ui_view::Modifiers::NONE,
            };
            c.handle(up, cx);
        });
        settle(cx);
    }
}

/// Tiles that finish together reach GPUI a few a frame, each frame
/// asking for the next, so no frame uploads a whole view of them; once
/// the view rests, a slow display's frames take more of them.
#[gpui::test]
fn finished_tiles_are_uploaded_within_the_frame_budget(cx: &mut TestAppContext) {
    let hz = |hz: f64| Some(Duration::from_secs_f64(1. / hz));
    // (display, seconds the view has been still, milliseconds a new
    // tile costs, paced milliseconds, tiles a frame)
    for (interval, still, each, paced, tiles) in [
        (None, 0., 1., 3.2, 3),
        (hz(360.), 0., 0.5, 1.5, 3),
        (hz(360.), 0., 9., 1.5, 1),
        (hz(30.), 0., 0.25, 4., 16),
        (hz(30.), 0.04, 0.5, 4., 8),
        (hz(30.), 0.06, 0.5, 8., 16),
        (hz(360.), 1., 9., 8., 1),
        (None, 1., 1., 8., 8),
    ] {
        assert_eq!(paced_ms(interval, still), paced, "{interval:?} {still} s");
        assert_eq!(admitted(paced, each), tiles, "{interval:?} at {each} ms");
    }
    cx.update(graphite_ui::init);
    let mut layer = ItemLayer::new();
    let sheet = WorldRect::new(DVec2::ZERO, DVec2::splat(4000.));
    layer.insert(
        ItemId(1),
        Rect::new(sheet, ShapeStyle::filled(Token::Accent)),
    );
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        let mut options = CanvasOptions::default().tile_size(256);
        options.cache.max_in_flight = 16;
        CanvasView::new(cx)
            .with_options(options)
            .with_layer(LayerProps::new("items"), layer)
    });
    settle(cx);
    let before = canvas.read_with(cx, |c, _| c.stats().tiles_uploaded);
    canvas.update(cx, |c, cx| {
        let mut view = *c.view();
        view.scale *= 3.;
        c.set_view(view, cx);
        c.upload_ms.0 = 1.;
        let area = c.state.size;
        let bounds = Bounds::new(
            point(px(0.), px(0.)),
            size(px(area.x as f32), px(area.y as f32)),
        );
        c.prepare(bounds, c.pixel as f32, cx);
        // Moving for as long as the test takes.
        c.moved.1 = f64::INFINITY;
        let asked: Vec<TileKey> = (c.plan.iter().flat_map(|plan| &plan.bands))
            .flat_map(|band| match band {
                Band::Tiles { keys, .. } => keys.clone(),
                Band::Native { .. } => Vec::new(),
            })
            .filter(|key| c.tiles.status(key) == Some(LoadStatus::Pending))
            .collect();
        assert!(asked.len() > 6, "{} tiles in flight", asked.len());
        for key in asked {
            let pixels = TilePixels {
                width: 256,
                height: 256,
                bgra: vec![255; 256 * 256 * 4],
            };
            c.finish_tile(key, Some(pixels), Counts::default(), 0., cx);
        }
    });
    let (stats, held) = canvas.read_with(cx, |c, _| (c.stats(), c.tiles.bytes()));
    assert_eq!(stats.tiles_uploaded - before, 3, "one frame's share");
    let waiting = canvas.read_with(cx, |c, _| c.finished.len());
    assert!(waiting > 0);
    assert_eq!(
        stats.cache_bytes,
        held + waiting * 256 * 256 * 4,
        "tiles waiting count as held"
    );
    cx.run_until_parked();
    let stats = canvas.read_with(cx, |c, _| c.stats());
    assert!(stats.tiles_uploaded - before > 6 && stats.tiles_pending == 0);
}

/// The canvas reports each size it is laid out at, the first included,
/// with no frame callback, and shows a tool's pointer before the
/// application's.
#[gpui::test]
fn sizes_are_reported_and_the_cursor_shown_can_be_read(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let sizes = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = sizes.clone();
    let (canvas, cx) = cx.add_window_view(|_, cx| {
        cx.subscribe(&cx.entity(), move |_, _, event: &CanvasEvent, _| {
            if let CanvasEvent::Resized(size) = event {
                seen.borrow_mut().push(*size);
            }
        })
        .detach();
        CanvasView::new(cx)
    });
    cx.run_until_parked();
    let first = canvas.read_with(cx, |c, _| c.viewport_size());
    assert_eq!(*sizes.borrow(), [first]);
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.run_until_parked();
    assert_eq!(*sizes.borrow(), [first, DVec2::new(640., 480.)]);

    use HandleCursor::{Hand, Move, Text};
    // (the application's, the tool's, shown)
    for (given, tool, shown) in [
        (None, None, None),
        (Some(Text), None, Some(Text)),
        (Some(Hand), Some(Move), Some(Move)),
        (None, Some(Move), Some(Move)),
    ] {
        canvas.update(cx, |c, cx| {
            c.set_cursor(given, cx);
            c.tools_mut().1.set_cursor(tool);
        });
        let cursor = canvas.read_with(cx, |c, _| c.cursor());
        assert_eq!(cursor, shown, "{given:?} under {tool:?}");
    }
}

#[test]
fn a_wake_already_due_does_not_spin() {
    // (due, now, seconds waited)
    for (at, now, wait) in [
        (1.1, 1., 0.1),
        (1.002, 1., 0.004),
        (1., 1., 0.05),
        (0.5, 1., 0.05),
    ] {
        assert!((retry_delay(at, now) - wait).abs() < 1e-9, "{at} at {now}");
    }
}

#[gpui::test]
fn shapes_and_measurements_land_on_snapped_points(cx: &mut TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use crate::measure::{Calibration, MeasureKind, MeasureTool};
    let (canvas, cx) = scene(cx);
    let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
            if matches!(event, CanvasEvent::Drawn(_) | CanvasEvent::Measured { .. }) {
                seen.borrow_mut().push(event.clone());
            }
        })
        .detach()
    });
    let p = DVec2::new;
    // One wall under the two squares of the scene, crossed by another.
    let walls = [[p(0., 60.), p(100., 60.)], [p(80., 50.), p(80., 90.)]];
    canvas.update(cx, |c, _| {
        c.set_history(Some(history.clone()));
        let index = Arc::new(SegmentIndex::new(walls));
        c.set_segments(7, index, DAffine2::IDENTITY);
    });
    settle(cx);
    let none = graphite_ui_view::Modifiers::NONE;
    let shift = graphite_ui_view::Modifiers::SHIFT;
    let alt = graphite_ui_view::Modifiers::ALT;
    type Step = (DVec2, graphite_ui_view::Modifiers, usize);
    // Presses and releases at world points; a release far from its
    // press is a drag. `clicks` of zero is the Enter key.
    let play =
        |tool: Option<Box<dyn Tool<Space2d>>>, steps: &[Step], cx: &mut VisualTestContext| {
            canvas.update(cx, |c, cx| {
                if let Some(tool) = tool {
                    c.set_tool(tool, cx);
                }
                for &(world, modifiers, clicks) in steps {
                    let position = c.world_to_screen(world);
                    if clicks == 0 {
                        let key = "enter".into();
                        c.input(ViewInput::KeyDown { key, modifiers }, cx);
                        continue;
                    }
                    c.input(
                        ViewInput::Move {
                            position,
                            modifiers,
                        },
                        cx,
                    );
                    let button = graphite_ui_view::Button::Left;
                    c.input(
                        ViewInput::Down {
                            button,
                            position,
                            modifiers,
                            clicks,
                        },
                        cx,
                    );
                    c.input(
                        ViewInput::Up {
                            button,
                            position,
                            modifiers,
                        },
                        cx,
                    );
                }
            });
            events.borrow().last().cloned()
        };
    let draw =
        |kind| Some(Box::new(DrawTool::new(kind).layer(LayerId(0))) as Box<dyn Tool<Space2d>>);
    // (kind, steps, points drawn)
    let shapes: Vec<(DrawKind, Vec<Step>, Vec<DVec2>)> = vec![
        (
            DrawKind::Line,
            vec![(p(1., 61.), none, 1), (p(50.5, 61.), none, 1)],
            vec![p(0., 60.), p(50., 60.)],
        ),
        (
            DrawKind::Line,
            vec![(p(79., 61.), none, 1), (p(60., 90.), shift, 1)],
            vec![p(80., 60.), p(55., 85.)],
        ),
        (
            DrawKind::Polygon,
            vec![
                (p(10., 100.), none, 1),
                (p(90., 100.), none, 1),
                (p(90., 130.), none, 1),
                (p(90., 130.), none, 2),
            ],
            vec![p(10., 100.), p(90., 100.), p(90., 130.)],
        ),
        (
            DrawKind::Rectangle,
            vec![(p(120., 100.), none, 1), (p(160., 70.), shift, 1)],
            vec![p(120., 100.), p(160., 60.)],
        ),
    ];
    for (i, (kind, steps, points)) in shapes.into_iter().enumerate() {
        let key = (LayerId(0), ItemId(3 + i as u64));
        let Some(CanvasEvent::Drawn(drawn)) = play(draw(kind), &steps, cx) else {
            panic!("{kind:?}: no shape drawn");
        };
        assert_eq!((drawn.kind, drawn.item), (kind, Some(key)));
        let off = drawn
            .points
            .iter()
            .zip(&points)
            .map(|(a, b)| a.distance(*b));
        assert!(
            drawn.points.len() == points.len() && off.fold(0., f64::max) < 1e-9,
            "{kind:?}: {:?}",
            drawn.points
        );
        let found = canvas.read_with(cx, |c, _| c.state.item_bounds(key));
        assert_eq!(found, Some(WorldRect::from_points(points)), "{kind:?}");
    }
    assert_eq!(history.read_with(cx, |h, _| h.position()), 4);
    let last = (LayerId(0), ItemId(6));
    cx.update(|window, cx| UndoStack::undo(&history, window, cx));
    assert!(canvas.read_with(cx, |c, _| c.state.item(last).is_none()));
    cx.update(|window, cx| UndoStack::redo(&history, window, cx));
    assert!(canvas.read_with(cx, |c, _| c.state.item(last).is_some()));

    // Line work that arrives while a tool is up snaps its next point.
    canvas.update(cx, |c, cx| {
        c.set_tool(draw(DrawKind::Line).expect("a tool"), cx);
        let late = Arc::new(SegmentIndex::new([[p(300., 300.), p(340., 300.)]]));
        c.set_segments(8, late, DAffine2::IDENTITY);
    });
    let steps = [(p(301., 301.), none, 1), (p(339.5, 301.), none, 1)];
    let Some(CanvasEvent::Drawn(drawn)) = play(None, &steps, cx) else {
        panic!("no line drawn");
    };
    assert_eq!(drawn.points, [p(300., 300.), p(340., 300.)]);

    // A shortcut that takes Backspace or Enter still reaches the path
    // being drawn, and the path shows at once, before its tiles do.
    let corners = [p(40., 200.), p(80., 200.), p(80., 240.)];
    settle(cx);
    play(
        draw(DrawKind::Polyline),
        &corners.map(|at| (at, none, 1)),
        cx,
    );
    canvas.update(cx, |c, cx| {
        assert!(c.run_command(ids::DELETE, cx), "a point is taken back");
        assert!(c.run_command(ids::EDIT_TEXT, cx), "the path ends");
        assert!(!c.tool_key("enter", none, cx), "no path is left to end");
    });
    let Some(CanvasEvent::Drawn(drawn)) = events.borrow().last().cloned() else {
        panic!("no path drawn");
    };
    assert_eq!(drawn.points, corners[..2]);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(canvas.read_with(cx, |c, _| c.stats().items_bridged), 1);
    settle(cx);
    assert_eq!(canvas.read_with(cx, |c, _| c.stats().items_bridged), 0);

    // A removed item leaves in the frame of its removal: where it was
    // is drawn from the layers until its tiles are drawn without it.
    let (layer, id) = drawn.item.expect("the path is in its layer");
    canvas.update(cx, |c, cx| {
        c.apply_transaction(layer, &[ItemOp::remove(id)], cx)
            .expect("the layer takes edits");
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(canvas.read_with(cx, |c, _| c.stats().areas_patched), 1);
    settle(cx);
    assert_eq!(canvas.read_with(cx, |c, _| c.stats().areas_patched), 0);

    let half = Calibration::uniform(0.5);
    let measure =
        |kind| Some(Box::new(MeasureTool::new(kind).scale(half)) as Box<dyn Tool<Space2d>>);
    let ring = |x: f64, y: f64, side: f64, close: graphite_ui_view::Modifiers| {
        vec![
            (p(x, y), none, 1),
            (p(x + side, y), none, 1),
            (p(x + side, y + side), none, 1),
            (p(x, y + side), none, 1),
            (p(x, y + side), close, 0),
        ]
    };
    // (kind, steps, points measured, holes, value)
    let measured: Vec<(MeasureKind, Vec<Step>, usize, usize, f64)> = vec![
        (
            MeasureKind::Length,
            vec![(p(1., 59.), none, 1), (p(80.6, 60.7), none, 1)],
            2,
            0,
            40.,
        ),
        (
            MeasureKind::Area,
            [ring(200., 200., 40., alt), ring(210., 210., 20., none)].concat(),
            4,
            1,
            300.,
        ),
        (
            MeasureKind::Count,
            vec![
                (p(200., 300.), none, 1),
                (p(210., 300.), none, 1),
                (p(210., 300.), none, 0),
            ],
            2,
            0,
            2.,
        ),
    ];
    for (kind, steps, points, holes, value) in measured {
        let Some(CanvasEvent::Measured { measurement: m, .. }) = play(measure(kind), &steps, cx)
        else {
            panic!("{kind:?}: nothing measured");
        };
        assert_eq!(
            (m.kind, m.points.len(), m.holes.len()),
            (kind, points, holes)
        );
        let got = m.value(&half).unwrap_or(f64::NAN);
        assert!((got - value).abs() < 1e-9, "{kind:?}: {got}");
    }
    canvas.update(cx, |c, _| assert!(c.state().overlay.is_none()));
}

#[gpui::test]
fn area_takes_the_loop_under_the_cursor(cx: &mut TestAppContext) {
    use crate::measure::{Calibration, MeasureKind, MeasureTool};
    let (canvas, cx) = scene(cx);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
            if matches!(event, CanvasEvent::Measured { .. }) {
                seen.borrow_mut().push(event.clone());
            }
        })
        .detach()
    });
    let p = DVec2::new;
    let square = [p(0., 0.), p(40., 0.), p(40., 40.), p(0., 40.)];
    canvas.update(cx, |c, cx| {
        let index = Arc::new(SegmentIndex::from_polylines([(&square[..], true)]));
        c.set_segments(7, index, DAffine2::IDENTITY);
        c.set_tool(
            Box::new(MeasureTool::new(MeasureKind::Area)) as Box<dyn Tool<Space2d>>,
            cx,
        );
    });
    settle(cx);
    canvas.update(cx, |c, cx| {
        let position = c.world_to_screen(p(20., 20.));
        let modifiers = graphite_ui_view::Modifiers::NONE;
        let button = graphite_ui_view::Button::Left;
        c.input(
            ViewInput::Move {
                position,
                modifiers,
            },
            cx,
        );
        c.input(
            ViewInput::Down {
                button,
                position,
                modifiers,
                clicks: 1,
            },
            cx,
        );
        c.input(
            ViewInput::Up {
                button,
                position,
                modifiers,
            },
            cx,
        );
    });
    settle(cx);
    let events = events.borrow();
    assert_eq!(events.len(), 1, "{events:?}");
    let Some(CanvasEvent::Measured { measurement: m, .. }) = events.first() else {
        panic!("nothing measured");
    };
    assert_eq!((m.kind, m.points.len()), (MeasureKind::Area, 4));
    assert_eq!(
        m.value(&Calibration::default()),
        Some(1600.),
        "the loop's area"
    );
}

#[gpui::test]
fn moves_snap_and_cancel_walks_back(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    canvas.update(cx, |c, cx| {
        c.add_layer(
            LayerProps::new("grid"),
            crate::grid::GridLayer::default(),
            cx,
        );
    });
    settle(cx);
    let step = canvas
        .read_with(cx, |c, _| c.state.grid_step())
        .expect("a grid");
    let none = Modifiers::default();
    let (a, b) = (
        at(&canvas, DVec2::splat(20.), cx),
        at(&canvas, DVec2::new(20. + step + 2., 20.), cx),
    );
    cx.simulate_mouse_down(a, MouseButton::Left, none);
    cx.simulate_mouse_move(b, MouseButton::Left, none);
    cx.simulate_mouse_up(b, MouseButton::Left, none);
    settle(cx);
    assert_eq!(
        bounds(&canvas, 1, cx).min,
        DVec2::new(step, 0.),
        "snapped to the grid"
    );

    // (setup, expected step, then selected, then tools pushed)
    let middle = at(&canvas, DVec2::new(300., 300.), cx);
    let start = canvas.read_with(cx, |c, _| c.state.view);
    cx.simulate_mouse_down(middle, MouseButton::Middle, none);
    cx.simulate_mouse_move(
        point(middle.x + px(40.), middle.y),
        MouseButton::Middle,
        none,
    );
    assert_ne!(
        canvas.read_with(cx, |c, _| c.state.view),
        start,
        "a middle drag pans"
    );
    canvas.update(cx, |c, cx| {
        c.select(SelectOp::Replace, &[(LayerId(0), ItemId(1))], cx);
        c.run_command(ids::TOOL_ZOOM, cx);
    });
    for (step, view_back, tool, selected) in [
        (CancelStep::Gesture, true, "canvas.zoom", true),
        (CancelStep::Tool, true, "canvas.select", true),
        (CancelStep::Selection, true, "canvas.select", false),
    ] {
        let done = canvas.update(cx, |c, cx| c.cancel(cx));
        let (view, active, any) = canvas.read_with(cx, |c, _| {
            (
                c.state.view,
                c.tools.active().id().to_owned(),
                !c.state.selection.is_empty(),
            )
        });
        assert_eq!(done, step);
        assert_eq!(view == start, view_back, "{step:?}");
        assert_eq!((active.as_str(), any), (tool, selected), "{step:?}");
    }
    cx.simulate_mouse_up(middle, MouseButton::Middle, none);
}

#[gpui::test]
fn text_edits_in_place_and_reports_commits(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let label = DVec2::new(20., 80.);
    let mut labels = ItemLayer::new();
    labels.insert(
        ItemId(7),
        crate::item::Label::new("Valve", label, Default::default()),
    );
    let key = canvas.update(cx, |c, cx| {
        (
            c.add_layer(LayerProps::new("labels"), labels, cx),
            ItemId(7),
        )
    });
    settle(cx);
    let edits = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = edits.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
            if let CanvasEvent::TextEdited { item, text, .. } = event {
                seen.borrow_mut().push((*item, text.to_string()));
            }
        })
        .detach()
    });
    let none = Modifiers::default();
    let double_click = |cx: &mut VisualTestContext| {
        let position = at(&canvas, label, cx);
        for click_count in [1, 2] {
            let (button, modifiers) = (MouseButton::Left, none);
            cx.simulate_event(MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            });
        }
    };
    let f2 = |cx: &mut VisualTestContext| {
        canvas.update(cx, |c, cx| {
            c.select(SelectOp::Replace, &[key], cx);
            c.run_command(ids::EDIT_TEXT, cx);
        });
    };
    let elsewhere = |cx: &mut VisualTestContext| {
        let position = at(&canvas, DVec2::new(160., 120.), cx);
        cx.simulate_click(position, none);
    };
    // (name, how it opens, what is typed, how it closes, the text reported)
    type Case = (
        &'static str,
        bool,
        Option<&'static str>,
        &'static str,
        Option<&'static str>,
    );
    let cases: [Case; 4] = [
        (
            "double click, type, Enter",
            true,
            Some("Gate valve"),
            "enter",
            Some("Gate valve"),
        ),
        ("F2 then Escape", false, Some("Check valve"), "escape", None),
        ("Enter on the same text", false, None, "enter", None),
        (
            "a click away commits",
            true,
            Some("Relief valve"),
            "click",
            Some("Relief valve"),
        ),
    ];
    for (name, by_mouse, typed, close, reported) in cases {
        edits.borrow_mut().clear();
        if by_mouse {
            double_click(cx);
        } else {
            f2(cx);
        }
        settle(cx);
        let (open, hidden) = canvas.read_with(cx, |c, _| {
            (
                c.text_editing().map(|(k, _)| k),
                c.state.hidden.contains_key(&key.0),
            )
        });
        assert_eq!(open, Some(key), "{name}: the editor opens");
        assert!(hidden, "{name}: the label leaves the plan");
        let changed =
            |cx: &mut VisualTestContext| canvas.read_with(cx, |c, cx| c.text_edit_changed(cx));
        assert!(!changed(cx), "{name}: untouched as it opens");
        if let Some(text) = typed {
            cx.simulate_input(text);
        }
        assert_eq!(
            changed(cx),
            typed.is_some(),
            "{name}: changed once typed in"
        );
        match close {
            "click" => elsewhere(cx),
            keys => cx.simulate_keystrokes(keys),
        }
        settle(cx);
        let (open, hidden) = canvas.read_with(cx, |c, _| {
            (c.text_editing(), c.state.hidden.contains_key(&key.0))
        });
        assert!(open.is_none() && !hidden, "{name}: closed and back");
        let expected: Vec<_> = reported.map(|t| (key, t.to_owned())).into_iter().collect();
        assert_eq!(*edits.borrow(), expected, "{name}");
        assert_eq!(
            canvas.read_with(cx, |c, _| c
                .state
                .item(key)
                .map(|(i, _)| { i.editable_text(Part::BODY).map(|t| t.text) })),
            Some(Some("Valve".into())),
            "{name}: the canvas leaves the item to the application"
        );
    }
    // Until it has rendered, the editor holds the last edit's text: a
    // commit that early reports nothing.
    edits.borrow_mut().clear();
    let changed = canvas.update(cx, |c, cx| {
        c.edit_text(key, Part::BODY, cx);
        let changed = c.text_edit_changed(cx);
        c.commit_text_edit(cx);
        changed
    });
    settle(cx);
    assert!(!changed, "untouched before its first render");
    assert_eq!(*edits.borrow(), [], "committed before its first render");
    f2(cx);
    let step = canvas.update(cx, |c, cx| c.cancel(cx));
    assert_eq!(
        step,
        CancelStep::Gesture,
        "view.cancel closes the editor first"
    );
    assert!(canvas.read_with(cx, |c, _| c.text_editing().is_none()));
}

/// What the focused canvas tells menus and toolbars of each command, as
/// the selection, the history, snapping and the tool change.
#[gpui::test]
fn command_state_follows_the_canvas(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
    cx.update(|window, cx| {
        Commands::register(crate::commands(&presets::default()), cx).detach();
        let focus = canvas.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    let one = [(LayerId(0), ItemId(1))];
    type Step = fn(&mut CanvasView, &[ItemKey], &mut Context<CanvasView>);
    let nothing: Step = |_, _, _| {};
    let select: Step = |c, keys, cx| c.select(SelectOp::Replace, keys, cx);
    let nudge: Step = |c, _, cx| _ = c.run_command(ids::NUDGE_RIGHT, cx);
    let snap_off: Step = |c, _, cx| _ = c.run_command(actions::TOGGLE_SNAP, cx);
    let pan: Step = |c, _, cx| _ = c.run_command(ids::TOOL_PAN, cx);
    // (after, command, enabled, checked)
    let rows: [(Step, &str, bool, Option<bool>); 12] = [
        (nothing, ids::DELETE, false, None),
        (nothing, ids::EDIT_TEXT, false, None),
        (nothing, ids::UNDO, false, None),
        (nothing, actions::TOGGLE_SNAP, true, Some(true)),
        (nothing, ids::TOOL_SELECT, true, Some(true)),
        (select, ids::DELETE, true, None),
        (select, ids::NUDGE_LEFT, true, None),
        (nudge, ids::UNDO, true, None),
        (nudge, ids::REDO, false, None),
        (snap_off, actions::TOGGLE_SNAP, true, Some(false)),
        (pan, ids::TOOL_PAN, true, Some(true)),
        (pan, ids::TOOL_SELECT, true, Some(false)),
    ];
    canvas.update(cx, |c, _| c.set_history(Some(history.clone())));
    for (step, id, enabled, checked) in rows {
        canvas.update(cx, |c, cx| step(c, &one, cx));
        let state = cx.update(|window, cx| {
            let focus = canvas.read(cx).focus.clone();
            Commands::state(id, Some(&focus), window, cx)
        });
        assert_eq!(
            state.map(|s| (s.enabled, s.checked)),
            Some((enabled, checked)),
            "{id}"
        );
    }
}

#[gpui::test]
fn issue_118_hidden_items_leave_the_selection_and_cannot_join_it(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let keys = [1, 2].map(|id| (LayerId(0), ItemId(id)));
    let selected = |canvas: &Entity<CanvasView>, cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| {
            c.state
                .selection
                .rows()
                .iter()
                .map(|k| k.1.0)
                .collect::<Vec<_>>()
        })
    };
    let hide = |hidden: bool| {
        move |c: &mut CanvasView, cx: &mut Context<CanvasView>| {
            c.update_layer::<ItemLayer, _>(LayerId(0), cx, |l| l.set_hidden([ItemId(1)], hidden));
        }
    };
    canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &keys, cx));
    let events = events_of(&canvas, cx, hide(true));
    assert!(events.contains(&CanvasEvent::SelectionChanged));
    assert_eq!(selected(&canvas, cx), [2]);
    canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &keys, cx));
    assert_eq!(
        selected(&canvas, cx),
        [2],
        "a hidden item cannot be selected"
    );
    events_of(&canvas, cx, hide(false));
    canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &keys, cx));
    assert_eq!(selected(&canvas, cx), [1, 2]);
}

#[gpui::test]
fn traversal_and_glide_under_reduced_motion(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    for (command, expected) in [(ids::NEXT, 1), (ids::NEXT, 2), (ids::PREVIOUS, 1)] {
        canvas.update(cx, |c, cx| c.run_command(command, cx));
        let rows = canvas.read_with(cx, |c, _| c.selection().rows().clone());
        assert_eq!(
            rows.into_iter().collect::<Vec<_>>(),
            vec![(LayerId(0), ItemId(expected))],
            "{command}"
        );
    }
    canvas.update(cx, |c, _| c.set_preset(presets::map()));
    let none = Modifiers::default();
    for reduced in [false, true] {
        cx.update(|_, cx| cx.set_reduce_motion(reduced));
        let from = point(px(300.), px(300.));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        for i in 1..=5 {
            cx.simulate_mouse_move(
                point(px(300. + 30. * i as f32), px(300.)),
                MouseButton::Left,
                none,
            );
        }
        cx.simulate_mouse_up(point(px(450.), px(300.)), MouseButton::Left, none);
        let gliding = canvas.read_with(cx, |c, _| c.glide.is_some());
        assert_eq!(
            gliding, !reduced,
            "a map pan glides unless motion is reduced"
        );
        canvas.update(cx, |c, cx| {
            c.cancel(cx);
            let target = View2d {
                center: DVec2::new(500., 0.),
                ..c.state.view
            };
            c.zoom_to(target, cx);
            assert_eq!(c.transition.is_some(), !reduced, "eases unless reduced");
            assert_eq!(c.state.view == target, reduced, "jumps when reduced");
        });
    }
}

#[gpui::test]
fn ui_sh_102_103_104_middle_and_space_drags_pan_over_every_tool(cx: &mut TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use crate::measure::{MeasureKind, MeasureTool};
    use crate::tools::{PanTool, PointTool, SelectTool, ZoomTool};
    use graphite_ui_view::{Button, Modifiers as Mods};
    let (canvas, cx) = scene(cx);
    let none = Mods::NONE;
    type Make = fn() -> Box<dyn Tool<Space2d>>;
    // (tool, a click that starts a shape first)
    let tools: [(&str, Make, bool); 7] = [
        ("select", || Box::new(SelectTool::new()), false),
        ("pan", || Box::new(PanTool::new()), false),
        ("zoom", || Box::new(ZoomTool::default()), false),
        ("point", || Box::new(PointTool::default()), false),
        (
            "measure",
            || Box::new(MeasureTool::new(MeasureKind::Length)),
            false,
        ),
        (
            "polyline",
            || Box::new(DrawTool::new(DrawKind::Polyline)),
            false,
        ),
        (
            "polyline drawing",
            || Box::new(DrawTool::new(DrawKind::Polyline)),
            true,
        ),
    ];
    let drag =
        |c: &mut CanvasView, button, from: DVec2, by: DVec2, cx: &mut Context<CanvasView>| {
            let down = ViewInput::Down {
                button,
                position: from,
                modifiers: none,
                clicks: 1,
            };
            c.input(down, cx);
            for step in 1..=4 {
                let position = from + by * step as f64 / 4.;
                c.input(
                    ViewInput::Move {
                        position,
                        modifiers: none,
                    },
                    cx,
                );
            }
            let up = ViewInput::Up {
                button,
                position: from + by,
                modifiers: none,
            };
            c.input(up, cx);
        };
    let by = DVec2::new(30., -10.);
    for (name, make, drawing) in tools {
        for held in [false, true] {
            let moved = canvas.update(cx, |c, cx| {
                c.set_tool(make(), cx);
                let from = c.world_to_screen(DVec2::new(70., 100.));
                if drawing {
                    let at = c.world_to_screen(DVec2::new(0., 100.));
                    drag(c, Button::Left, at, DVec2::ZERO, cx);
                }
                let before = c.state.view.center;
                if held {
                    let key = "space".into();
                    c.input(
                        ViewInput::KeyDown {
                            key,
                            modifiers: none,
                        },
                        cx,
                    );
                    drag(c, Button::Left, from, by, cx);
                    c.input(
                        ViewInput::KeyUp {
                            key: "space".into(),
                        },
                        cx,
                    );
                } else {
                    drag(c, Button::Middle, from, by, cx);
                }
                (before - c.state.view.center) * c.state.view.scale
            });
            assert!(
                moved.distance(by) < 1e-6,
                "{name}, space {held}: panned {moved}"
            );
        }
    }
    // In Select a left drag never pans, from empty space or from an item.
    for start in [DVec2::new(70., 100.), DVec2::new(20., 20.)] {
        let moved = canvas.update(cx, |c, cx| {
            c.set_tool(Box::new(SelectTool::new()), cx);
            let before = c.state.view.center;
            drag(c, Button::Left, c.world_to_screen(start), by, cx);
            before != c.state.view.center
        });
        assert!(!moved, "a left drag from {start} panned");
    }
}

#[gpui::test]
fn ui_sh_103_117_a_pan_mid_drag_keeps_the_box_and_esc_ends_a_pan(cx: &mut TestAppContext) {
    use crate::tools::SelectTool;
    use graphite_ui_view::{Button, Modifiers as Mods};
    let (canvas, cx) = scene(cx);
    let none = Mods::NONE;
    let press = |c: &mut CanvasView, button, world: DVec2, cx: &mut Context<CanvasView>| {
        let position = c.world_to_screen(world);
        let down = ViewInput::Down {
            button,
            position,
            modifiers: none,
            clicks: 1,
        };
        c.input(down, cx);
    };
    let to = |c: &mut CanvasView, world: DVec2, cx: &mut Context<CanvasView>| {
        let position = c.world_to_screen(world);
        c.input(
            ViewInput::Move {
                position,
                modifiers: none,
            },
            cx,
        );
        position
    };
    let up = |c: &mut CanvasView, button, position, cx: &mut Context<CanvasView>| {
        let up = ViewInput::Up {
            button,
            position,
            modifiers: none,
        };
        c.input(up, cx);
    };
    // (a middle pan during the box, Esc after a middle press whose release was lost, selected)
    for (pan, lost, selected) in [(true, false, 1), (false, true, 2)] {
        let ids = canvas.update(cx, |c, cx| {
            c.set_tool(Box::new(SelectTool::new()), cx);
            let target = if selected == 1 { 0. } else { 100. };
            if lost {
                press(c, Button::Middle, DVec2::new(70., 60.), cx);
                c.cancel(cx);
            }
            press(c, Button::Left, DVec2::new(target - 10., -10.), cx);
            to(c, DVec2::new(target + 45., 50.), cx);
            if pan {
                // Drag the content 30 pixels left under the middle button.
                press(c, Button::Middle, DVec2::new(70., 60.), cx);
                let at = to(c, DVec2::new(40., 60.), cx);
                up(c, Button::Middle, at, cx);
            }
            let at = to(c, DVec2::new(target + 45., 50.), cx);
            up(c, Button::Left, at, cx);
            let rows = c.state.selection().rows().iter();
            rows.map(|k| k.1.0).collect::<Vec<_>>()
        });
        assert_eq!(ids, vec![selected], "pan {pan}, lost release {lost}");
    }
}

/// Presses `button` at the first world point, moves through the rest and
/// releases at the last.
fn drag_through(
    c: &mut CanvasView,
    button: graphite_ui_view::Button,
    path: &[DVec2],
    modifiers: graphite_ui_view::Modifiers,
    cx: &mut Context<CanvasView>,
) {
    let at: Vec<DVec2> = path.iter().map(|w| c.world_to_screen(*w)).collect();
    let (first, last) = (at[0], at[at.len() - 1]);
    c.input(
        ViewInput::Down {
            button,
            position: first,
            modifiers,
            clicks: 1,
        },
        cx,
    );
    for position in &at[1..] {
        c.input(
            ViewInput::Move {
                position: *position,
                modifiers,
            },
            cx,
        );
    }
    c.input(
        ViewInput::Up {
            button,
            position: last,
            modifiers,
        },
        cx,
    );
}

fn key(c: &mut CanvasView, name: &'static str, down: bool, cx: &mut Context<CanvasView>) {
    let input = match down {
        true => ViewInput::KeyDown {
            key: name.into(),
            modifiers: graphite_ui_view::Modifiers::NONE,
        },
        false => ViewInput::KeyUp { key: name.into() },
    };
    c.input(input, cx);
}

/// The canvas events `run` leads to.
fn events_of(
    canvas: &Entity<CanvasView>,
    cx: &mut VisualTestContext,
    run: impl FnOnce(&mut CanvasView, &mut Context<CanvasView>),
) -> Vec<CanvasEvent> {
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let into = seen.clone();
    let subscription = cx.update(|_, cx| {
        cx.subscribe(canvas, move |_, event: &CanvasEvent, _| {
            into.borrow_mut().push(event.clone())
        })
    });
    canvas.update(cx, run);
    cx.run_until_parked();
    drop(subscription);
    seen.take()
}

#[gpui::test]
fn ui_mk_201_202_205_once_and_sticky_tools_and_arming_again(cx: &mut TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use crate::tools::{PanTool, ToolMode};
    use graphite_ui_view::{Button, Modifiers as Mods};
    let (canvas, cx) = scene(cx);
    let box_path = [DVec2::new(200., 0.), DVec2::new(240., 40.)];
    // (mode, the tool active after a shape, the shape selected)
    for (mode, active, selected) in [
        (ToolMode::Once, "canvas.select", true),
        (ToolMode::Sticky, "canvas.draw", false),
    ] {
        let events = events_of(&canvas, cx, |c, cx| {
            c.select(SelectOp::Replace, &[], cx);
            let tool = DrawTool::new(DrawKind::Rectangle).layer(LayerId(0));
            c.set_tool(Box::new(tool), cx);
            c.set_tool_mode(mode);
            drag_through(c, Button::Left, &box_path, Mods::NONE, cx);
        });
        let finished: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                CanvasEvent::ToolFinished { item } => Some(*item),
                _ => None,
            })
            .collect();
        let [Some(item)] = finished[..] else {
            panic!("{mode:?}: finished {finished:?}");
        };
        canvas.read_with(cx, |c, _| {
            assert_eq!(c.tools.active().id(), active, "{mode:?}");
            assert_eq!(c.selection().contains(item), selected, "{mode:?}");
        });
    }
    canvas.update(cx, |c, cx| {
        // Esc puts the sticky tool away; a pointer mode does not replace it.
        assert_eq!(c.cancel(cx), CancelStep::Tool);
        c.set_tool(Box::new(PanTool::new()), cx);
        assert!(c.rearm_last_tool(cx), "arms the rectangle again");
        assert_eq!(
            (c.tools.active().id(), c.tool_mode()),
            ("canvas.draw", ToolMode::Sticky)
        );
        assert!(!c.rearm_last_tool(cx), "not while a tool is armed");
    });
}

#[gpui::test]
fn ui_mk_305_110_strokes_within_the_join_time_are_one_markup_and_one_step(cx: &mut TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use graphite_ui_view::{Button, Modifiers as Mods};
    let (canvas, cx) = scene(cx);
    let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
    canvas.update(cx, |c, _| c.set_history(Some(history.clone())));
    let strokes = [
        [
            DVec2::new(200., 0.),
            DVec2::new(220., 10.),
            DVec2::new(240., 0.),
        ],
        [
            DVec2::new(200., 30.),
            DVec2::new(220., 40.),
            DVec2::new(240., 30.),
        ],
    ];
    // (join time, items and history steps the two strokes leave)
    for (within, made) in [(Duration::from_secs(60), 1), (Duration::ZERO, 2)] {
        let (items, steps) = canvas.update(cx, |c, cx| {
            let items = |c: &CanvasView| c.layer::<ItemLayer>(LayerId(0)).map_or(0, |l| l.len());
            let (items_before, steps_before) = (items(c), history.read(cx).position());
            let tool = DrawTool::new(DrawKind::Freehand)
                .layer(LayerId(0))
                .join_within(within);
            c.set_tool(Box::new(tool), cx);
            for stroke in &strokes {
                drag_through(c, Button::Left, stroke, Mods::NONE, cx);
            }
            (
                items(c) - items_before,
                history.read(cx).position() - steps_before,
            )
        });
        assert_eq!((items, steps), (made, made), "join within {within:?}");
    }
}

#[gpui::test]
fn issue_67_lost_releases_abandon_gestures(cx: &mut TestAppContext) {
    use crate::tools::SelectTool;
    let (canvas, cx) = scene(cx);
    let none = Modifiers::default();
    let screen = |cx: &mut VisualTestContext, x: f64, y: f64| {
        let at = canvas.read_with(cx, |c, _| c.world_to_screen(DVec2::new(x, y)));
        point(px(at.x as f32), px(at.y as f32))
    };
    // (how the release is lost, Space held through it)
    for (lost, space) in [("capture", false), ("window", false), ("window", true)] {
        canvas.update(cx, |c, cx| {
            c.set_tool(Box::new(SelectTool::new()), cx);
            c.select(SelectOp::Replace, &[], cx);
            if space {
                key(c, "space", true, cx);
            }
        });
        let (from, to) = (screen(cx, -10., -10.), screen(cx, 60., 60.));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        match lost {
            // A move with no button down: the release went elsewhere.
            "capture" => cx.simulate_mouse_move(to, None, none),
            _ => cx.deactivate_window(),
        }
        cx.run_until_parked();
        canvas.read_with(cx, |c, _| {
            let held = c.router.held().len();
            let state = (
                c.pressed,
                c.navigating.is_some(),
                held,
                c.state.overlay.is_some(),
            );
            assert_eq!(state, (0, false, 0, false), "{lost}, space {space}");
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        // The next drag is a box from scratch: Space is no longer held.
        let view = canvas.read_with(cx, |c, _| c.state.view);
        let (from, to) = (screen(cx, -10., -10.), screen(cx, 45., 45.));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        let selected = canvas.read_with(cx, |c, _| {
            assert_eq!(c.state.view, view, "{lost}, space {space}: panned");
            c.selection().rows().len()
        });
        assert_eq!(selected, 1, "{lost}, space {space}");
    }
}

#[gpui::test]
fn ui_sh_103_a_box_follows_the_pointer_as_the_view_moves_under_it(cx: &mut TestAppContext) {
    use crate::tools::SelectTool;
    use graphite_ui_view::{Button, Modifiers as Mods, ScrollDelta as Delta, ScrollSample};
    let (canvas, cx) = scene(cx);
    canvas.update(cx, |c, cx| {
        c.set_tool(Box::new(SelectTool::new().preview(true)), cx);
        let (from, pointer) = (
            c.world_to_screen(DVec2::new(-10., -10.)),
            c.world_to_screen(DVec2::new(60., 50.)),
        );
        c.input(
            ViewInput::Down {
                button: Button::Left,
                position: from,
                modifiers: Mods::NONE,
                clicks: 1,
            },
            cx,
        );
        c.input(
            ViewInput::Move {
                position: pointer,
                modifiers: Mods::NONE,
            },
            cx,
        );
        // Shift and the wheel pan the content 100 pixels left under the still pointer.
        c.input(
            ViewInput::Scroll(ScrollSample {
                position: pointer,
                delta: Delta::Lines(DVec2::new(0., -2.5)),
                touch_phase: None,
                modifiers: Mods::SHIFT,
            }),
            cx,
        );
        let under = c.screen_to_world(pointer);
        assert!(under.x > 100., "the view panned: {under}");
        let reach = c.state.overlay.as_ref().map(|o| o.bounds().max.x);
        assert!(
            reach.is_some_and(|x| (x - under.x).abs() < 2.),
            "the box reaches {reach:?}, the pointer is over {under}"
        );
        // The preview now takes the second item, under the box's new reach.
        let previewed = c.state.preview().map(|p| p.len());
        assert_eq!(previewed, Some(2));
    });
}

#[gpui::test]
fn ui_sh_102_104_mk_206_space_up_ends_the_pan_and_a_pan_is_never_a_tap(cx: &mut TestAppContext) {
    use crate::tools::SelectTool;
    use graphite_ui_view::{Button, Modifiers as Mods};
    let (canvas, cx) = scene(cx);
    let tapped = |events: &[CanvasEvent]| {
        events
            .iter()
            .any(|e| matches!(e, CanvasEvent::KeyTapped { key, .. } if key == "space"))
    };
    // (seconds Space is held, tapped)
    for (held, tap) in [(0.1, true), (0.6, false)] {
        let events = events_of(&canvas, cx, |c, cx| {
            c.frozen = Some(10.);
            key(c, "space", true, cx);
            c.frozen = Some(10. + held);
            key(c, "space", false, cx);
            c.frozen = None;
        });
        assert_eq!(tapped(&events), tap, "held {held} s");
    }
    let mut moved = (DVec2::ZERO, DVec2::ZERO);
    let events = events_of(&canvas, cx, |c, cx| {
        c.set_tool(Box::new(SelectTool::new()), cx);
        let start = c.state.view.center;
        let at = |c: &CanvasView, x: f64| c.world_to_screen(DVec2::new(x, 100.));
        let (from, mid) = (at(c, 70.), at(c, 100.));
        key(c, "space", true, cx);
        c.input(
            ViewInput::Down {
                button: Button::Left,
                position: from,
                modifiers: Mods::NONE,
                clicks: 1,
            },
            cx,
        );
        c.input(
            ViewInput::Move {
                position: mid,
                modifiers: Mods::NONE,
            },
            cx,
        );
        let panned = c.state.view.center;
        key(c, "space", false, cx);
        // The rest of the press neither pans nor selects.
        let end = mid + DVec2::new(40., 40.);
        for position in [mid + DVec2::new(20., 20.), end] {
            c.input(
                ViewInput::Move {
                    position,
                    modifiers: Mods::NONE,
                },
                cx,
            );
        }
        c.input(
            ViewInput::Up {
                button: Button::Left,
                position: end,
                modifiers: Mods::NONE,
            },
            cx,
        );
        moved = (start - panned, panned - c.state.view.center);
        assert!(c.state.overlay.is_none() && c.selection().rows().is_empty());
    });
    assert!(moved.0.length() > 1., "Space and the left button pan");
    assert_eq!(moved.1, DVec2::ZERO, "no pan once Space is up");
    assert!(!tapped(&events), "a pan is never a tap");
}

#[gpui::test]
fn issue_67_focus_loss_keeps_placed_points_and_drops_a_held_drag(cx: &mut TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use graphite_ui_view::{Button, Modifiers as Mods};
    let (canvas, cx) = scene(cx);
    let press = |c: &mut CanvasView, at: DVec2, down: bool, cx: &mut Context<CanvasView>| {
        let (position, modifiers) = (c.world_to_screen(at), Mods::NONE);
        c.input(
            match down {
                true => ViewInput::Down {
                    button: Button::Left,
                    position,
                    modifiers,
                    clicks: 1,
                },
                false => ViewInput::Up {
                    button: Button::Left,
                    position,
                    modifiers,
                },
            },
            cx,
        );
    };
    let p = DVec2::new;
    // (kind, presses (point, down) before and after the window loses focus, points drawn)
    type Row = (
        DrawKind,
        Vec<(DVec2, bool)>,
        Vec<(DVec2, bool)>,
        Option<usize>,
    );
    let rows: Vec<Row> = vec![
        (
            DrawKind::Polyline,
            vec![
                (p(200., 0.), true),
                (p(200., 0.), false),
                (p(220., 20.), true),
                (p(220., 20.), false),
            ],
            vec![(p(240., 0.), true), (p(240., 0.), false)],
            Some(3),
        ),
        (
            DrawKind::Rectangle,
            vec![(p(200., 0.), true)],
            vec![(p(240., 40.), false)],
            None,
        ),
    ];
    for (kind, before, after, made) in rows {
        canvas.update(cx, |c, cx| {
            c.set_tool(Box::new(DrawTool::new(kind)), cx);
            for (at, down) in before {
                press(c, at, down, cx);
            }
        });
        cx.deactivate_window();
        cx.run_until_parked();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let events = events_of(&canvas, cx, |c, cx| {
            for (at, down) in after {
                press(c, at, down, cx);
            }
            key(c, "enter", true, cx);
        });
        let drawn = events.iter().find_map(|e| match e {
            CanvasEvent::Drawn(d) => Some(d.points.len()),
            _ => None,
        });
        assert_eq!(drawn, made, "{kind:?}");
    }
}

/// A note's tail: a small box with a line to its parent's bottom right.
struct Tail {
    at: DVec2,
    tip: DVec2,
}

impl crate::item::Item for Tail {
    fn bounds(&self) -> WorldRect {
        WorldRect::new(self.at, self.at + DVec2::splat(10.))
    }
    fn paint(&self, painter: &mut Painter, _: &crate::item::PaintCx) {
        painter.line(self.at, self.tip, &Stroke::hairline(Token::Text));
    }
    fn snap_points(&self) -> Vec<DVec2> {
        vec![self.tip]
    }
    fn on_linked_change(
        &self,
        parent: &dyn crate::item::Item,
        to_item: DAffine2,
    ) -> Option<Arc<dyn crate::item::Item>> {
        let tip = to_item.transform_point2(parent.bounds().max);
        let at = self.at;
        (tip != self.tip).then(|| Arc::new(Tail { at, tip }) as Arc<dyn crate::item::Item>)
    }
}

/// UI-MK-414: a linked note selects, moves and deletes with its shape,
/// moves alone when dragged alone, and hears of every change; what a
/// `transact` does is one undo step.
#[gpui::test]
fn ui_mk_414_links_follow_their_parent_and_transact_is_one_step(cx: &mut TestAppContext) {
    let (canvas, cx) = scene(cx);
    let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
    let layer = LayerId(0);
    let (shape, note) = ((layer, ItemId(1)), (layer, ItemId(3)));
    canvas.update(cx, |c, cx| {
        c.set_history(Some(history.clone()));
        c.state.snap_enabled = false;
        let added = c.transact("Add note", cx, |c, cx| {
            let tail = Tail {
                at: DVec2::new(60., 60.),
                tip: DVec2::ZERO,
            };
            let id = c.insert_item(layer, Arc::new(tail), Default::default(), "note", cx);
            let id = id.unwrap();
            assert!(c.link(shape, (layer, id), Link::Group));
            assert!(!c.link(shape, (LayerId(9), id), Link::Group), "one layer");
            let (item, mut placement) = c.state.item(shape).unwrap();
            placement.transform = DAffine2::from_translation(DVec2::new(0., 5.));
            c.apply_transaction(layer, &[ItemOp::set(shape.1, item, placement)], cx);
            id
        });
        assert_eq!(added, note.1);
    });
    settle(cx);
    let steps = |cx: &mut VisualTestContext| history.read_with(cx, |h, _| h.position());
    assert_eq!(steps(cx), 1, "one step");
    // Where the tail points and the shape's bottom right, in the world.
    let pointing = |cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| {
            let (tail, at) = c.state.item(note).unwrap();
            let (shape, from) = c.state.item(shape).unwrap();
            let tip = at.transform.transform_point2(tail.snap_points()[0]);
            (tip, from.transform.transform_point2(shape.bounds().max))
        })
    };
    let none = Modifiers::default();
    let p = DVec2::new;
    // (name, press, release, the shape's corner after, the note's after)
    let cases = [
        (
            "a click selects both",
            p(20., 20.),
            p(20., 20.),
            p(0., 5.),
            p(60., 60.),
        ),
        (
            "dragging the shape moves both",
            p(20., 20.),
            p(30., 20.),
            p(10., 5.),
            p(70., 60.),
        ),
        (
            "the note dragged alone moves alone",
            p(72., 62.),
            p(72., 82.),
            p(10., 5.),
            p(70., 80.),
        ),
    ];
    for (name, from, to, shape_at, note_at) in cases {
        let (a, b) = (at(&canvas, from, cx), at(&canvas, to, cx));
        cx.simulate_mouse_down(a, MouseButton::Left, none);
        cx.simulate_mouse_move(b, MouseButton::Left, none);
        cx.simulate_mouse_up(b, MouseButton::Left, none);
        settle(cx);
        assert_eq!(bounds(&canvas, 1, cx).min, shape_at, "{name}");
        assert_eq!(bounds(&canvas, 3, cx).min, note_at, "{name}");
        let rows = canvas.read_with(cx, |c, _| c.state.selection.rows().len());
        assert_eq!(rows, 2, "{name}: selected as one");
        let (tip, corner) = pointing(cx);
        assert_eq!(tip, corner, "{name}: the note points at the shape");
    }
    assert_eq!(steps(cx), 3, "two moves");
    // Deleting the shape deletes the note; one undo brings both back.
    canvas.update(cx, |c, cx| {
        c.transact("Delete", cx, |c, cx| {
            c.apply_transaction(layer, &[ItemOp::remove(shape.1)], cx)
        });
    });
    let exists =
        |key, cx: &mut VisualTestContext| canvas.read_with(cx, |c, _| c.state.item(key).is_some());
    assert!(!exists(note, cx), "deleted together");
    cx.update(|window, cx| UndoStack::undo(&history, window, cx));
    assert!(exists(shape, cx) && exists(note, cx), "back together");
    assert_eq!(bounds(&canvas, 3, cx).min, p(70., 80.));
    cx.update(|window, cx| {
        for _ in 0..3 {
            UndoStack::undo(&history, window, cx);
        }
    });
    assert!(!exists(note, cx), "the first transaction undone whole");
    assert_eq!(bounds(&canvas, 1, cx).min, DVec2::ZERO);
}

/// UI-MK-404, 405, 521: text in a box is edited on several lines: Enter is
/// a new line, Ctrl+Enter and Esc commit, and so does a loss of focus,
/// with any text still being composed; opening another edit keeps what
/// was typed; every close says whether the text is left empty.
#[gpui::test]
fn ui_mk_404_405_text_boxes_edit_on_lines_and_never_lose_typing(cx: &mut TestAppContext) {
    use graphite_ui::gpui_kit::EntityInputHandler;
    let (canvas, cx) = scene(cx);
    let style = crate::paint::TextStyle::default().size(crate::paint::Length::World(12.));
    let mut boxes = ItemLayer::new();
    for (id, y) in [(1, 80.), (2, 140.)] {
        boxes.insert(
            ItemId(id),
            crate::text::TextItem::new("", DVec2::new(0., y), style.clone()),
        );
    }
    let layer = canvas.update(cx, |c, cx| c.add_layer(LayerProps::new("text"), boxes, cx));
    let (first, second) = ((layer, ItemId(1)), (layer, ItemId(2)));
    // Focus changes are only reported in an active window.
    cx.update(|window, _| window.activate_window());
    settle(cx);
    let reported = |run: &dyn Fn(&mut VisualTestContext), cx: &mut VisualTestContext| {
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let into = seen.clone();
        let subscription = cx.update(|_, cx| {
            cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| match event {
                CanvasEvent::TextEdited { item, text, .. } => {
                    into.borrow_mut().push(format!("{} {text}", item.1.0))
                }
                CanvasEvent::TextEditEnded { item, empty, .. } => into
                    .borrow_mut()
                    .push(format!("{} ended empty {empty}", item.1.0)),
                _ => {}
            })
        });
        run(cx);
        settle(cx);
        drop(subscription);
        seen.take()
    };
    let open = |key: ItemKey, cx: &mut VisualTestContext| {
        canvas.update(cx, |c, cx| assert!(c.edit_text(key, Part::BODY, cx)));
        settle(cx);
    };
    let compose = |text: &'static str, cx: &mut VisualTestContext| {
        let area = canvas.read_with(cx, |c, _| match &c.editor {
            Some((Editor::Lines(area), _)) => area.clone(),
            _ => panic!("a box edits on several lines"),
        });
        cx.update(|window, cx| {
            area.update(cx, |area, cx| {
                area.replace_and_mark_text_in_range(None, text, None, window, cx)
            })
        });
    };
    // Focus moves elsewhere, as to a side panel.
    let blur = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let elsewhere = cx.focus_handle();
            window.focus(&elsewhere, cx);
        })
    };
    // (name, what happens, what is reported)
    type Run<'a> = Box<dyn Fn(&mut VisualTestContext) + 'a>;
    let cases: Vec<(&str, Run<'_>, Vec<&str>)> = vec![
        (
            "Enter is a new line, Ctrl+Enter commits",
            Box::new(move |cx| {
                open(first, cx);
                cx.simulate_input("Pump");
                cx.simulate_keystrokes("enter");
                cx.simulate_input("P-101");
                cx.simulate_keystrokes("ctrl-enter");
            }),
            vec!["1 Pump\nP-101", "1 ended empty false"],
        ),
        (
            "Esc commits",
            Box::new(move |cx| {
                open(second, cx);
                cx.simulate_input("Inlet");
                cx.simulate_keystrokes("escape");
            }),
            vec!["2 Inlet", "2 ended empty false"],
        ),
        (
            "nothing typed is empty",
            Box::new(move |cx| {
                open(second, cx);
                cx.simulate_keystrokes("backspace ctrl-enter");
            }),
            vec!["2 ended empty true"],
        ),
        (
            "focus loss keeps text being composed",
            Box::new(move |cx| {
                open(first, cx);
                cx.simulate_input("Valve ");
                compose("弁", cx);
                blur(cx);
            }),
            vec!["1 Valve 弁", "1 ended empty false"],
        ),
        (
            "opening another edit keeps what was typed",
            Box::new(move |cx| {
                open(first, cx);
                cx.simulate_input("Tank");
                open(second, cx);
                cx.simulate_keystrokes("escape");
            }),
            vec!["1 Tank", "1 ended empty false", "2 ended empty true"],
        ),
    ];
    for (name, run, expected) in cases {
        assert_eq!(reported(&*run, cx), expected, "{name}");
        assert!(
            canvas.read_with(cx, |c, _| c.text_editing().is_none()),
            "{name}: closed"
        );
    }
    // UI-MK-501: the box refits at every keystroke and its editor with it.
    let typed = "Pump P-101 on the north wall of the plant room";
    let fitted = crate::text::TextItem::new(typed, DVec2::new(0., 80.), style);
    open(first, cx);
    cx.simulate_input(typed);
    settle(cx);
    let editing = canvas.read_with(cx, |c, _| {
        let editing = c.state.editing.as_ref().unwrap();
        (editing.text.wrap, editing.text.text.clone())
    });
    let fitted = crate::item::Item::editable_text(&fitted, Part::BODY).unwrap();
    assert_eq!(editing, (fitted.wrap, "".into()), "refitted while typed");
    assert!(fitted.wrap.unwrap().width > 100., "grown from 3 em");
    canvas.update(cx, |c, cx| c.cancel_text_edit(cx));
}

/// Typed input mid-shape (UI-ME-301 to 304, 507, UI-MK-109): every move of
/// the entry, through the canvas's own key routing, on both tools.
#[gpui::test]
fn ui_me_301_304_typed_entries_fix_the_next_point(cx: &mut TestAppContext) {
    use crate::draw::{DrawKind, DrawTool};
    use crate::measure::{Calibration, MeasureKind, MeasureTool, Readout};
    let (canvas, cx) = scene(cx);
    let p = DVec2::new;
    // A wall whose end, S, snaps.
    let s = p(240., 240.);
    canvas.update(cx, |c, _| {
        let index = Arc::new(SegmentIndex::new([[s, p(240., 180.)]]));
        c.set_segments(7, index, DAffine2::IDENTITY);
    });
    settle(cx);
    let made = Rc::new(std::cell::RefCell::new(Vec::<(Vec<DVec2>, DVec2)>::new()));
    let into = made.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| match event {
            CanvasEvent::Measured { measurement, last } => {
                into.borrow_mut().push((measurement.points.clone(), *last))
            }
            CanvasEvent::Drawn(drawn) => {
                let last = drawn.points.last().copied().unwrap_or_default();
                into.borrow_mut().push((drawn.points.clone(), last));
            }
            _ => {}
        })
        .detach()
    });
    let (a, end) = (p(200., 300.), p(260., 320.));
    // Half a canvas unit to a real one: a typed 5 is 10 canvas units.
    let half = Calibration::uniform(0.5);
    let up = |length: f64| a + p(0., -length);
    let towards_s = a + (s - a).normalize() * 10.;
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Measure,
        Draw,
        StartFrom,
    }
    // Steps: `c` click and `m` move at a world point, `t` typed text,
    // then `enter`, `tab`, `esc`, `bs` (Backspace) and `blur` (focus loss).
    // Each row but the last two starts with a click at `a` and a move to
    // (260, 300); when its steps are done, any entry left open is closed,
    // and a click at `end` and Enter finish the shape.
    // `sc` and `sm` click and move with Shift held.
    #[derive(Clone, Copy)]
    enum S {
        C(DVec2),
        M(DVec2),
        Sc(DVec2),
        Sm(DVec2),
        T(&'static str),
        K(&'static str),
    }
    use S::{C, K, M, Sc, Sm, T};
    // (name, tool, ortho, steps, the entry left open (`!` when in error),
    // points made)
    type Row = (
        &'static str,
        Kind,
        bool,
        Vec<S>,
        Option<&'static str>,
        Option<Vec<DVec2>>,
    );
    let rows: Vec<Row> = vec![
        (
            "301 a digit opens the entry",
            Kind::Measure,
            false,
            vec![T("5")],
            Some("5"),
            Some(vec![a, end]),
        ),
        (
            "302 Enter places 5 along the preview",
            Kind::Measure,
            false,
            vec![T("5"), K("enter")],
            None,
            Some(vec![a, a + p(10., 0.), end]),
        ),
        (
            "302 5<90 fixes length and angle",
            Kind::Measure,
            false,
            vec![T("5"), T("<"), T("90"), K("enter")],
            None,
            Some(vec![a, up(10.), end]),
        ),
        (
            "303 Tab moves to the angle and back",
            Kind::Measure,
            false,
            vec![T("5"), K("tab"), T("90"), K("tab"), T("0")],
            Some("50<90"),
            Some(vec![a, end]),
        ),
        (
            "302 <90 holds the angle and follows the pointer",
            Kind::Measure,
            false,
            vec![T("<90"), M(p(230., 250.)), K("enter")],
            None,
            Some(vec![a, up(50.), end]),
        ),
        (
            "302 Esc closes the entry and keeps the shape",
            Kind::Measure,
            false,
            vec![T("5"), K("esc")],
            None,
            Some(vec![a, end]),
        ),
        (
            "a second Esc drops the shape",
            Kind::Measure,
            false,
            vec![T("5"), K("esc"), K("esc")],
            None,
            None,
        ),
        (
            "Backspace edits, then closes the empty entry",
            Kind::Measure,
            false,
            vec![T("56"), K("bs"), K("bs"), K("bs")],
            None,
            Some(vec![a, end]),
        ),
        (
            "Backspace on an empty angle steps back to the length",
            Kind::Measure,
            false,
            vec![T("5<"), K("bs"), T("7")],
            Some("57"),
            Some(vec![a, end]),
        ),
        (
            "Backspace with no entry takes the last point back",
            Kind::Measure,
            false,
            vec![C(p(230., 330.)), K("bs")],
            None,
            Some(vec![a, end]),
        ),
        (
            "what does not parse rings in error and places nothing",
            Kind::Measure,
            false,
            vec![T("5x"), K("enter")],
            Some("5x!"),
            Some(vec![a, end]),
        ),
        (
            "an edit clears the error and Enter then places",
            Kind::Measure,
            false,
            vec![T("5x"), K("enter"), K("bs"), K("enter")],
            None,
            Some(vec![a, a + p(10., 0.), end]),
        ),
        (
            "focus loss closes the entry and keeps the shape",
            Kind::Measure,
            false,
            vec![T("5"), K("blur")],
            None,
            Some(vec![a, end]),
        ),
        (
            "a click places the typed point",
            Kind::Measure,
            false,
            vec![T("5"), C(p(260., 300.))],
            None,
            Some(vec![a, a + p(10., 0.), end]),
        ),
        (
            "504 a typed length on the ortho direction",
            Kind::Measure,
            true,
            vec![M(p(260., 310.)), T("5"), K("enter")],
            None,
            Some(vec![a, a + p(10., 0.), end]),
        ),
        (
            "a snap beats ortho",
            Kind::Measure,
            true,
            vec![C(s + p(3., 3.))],
            None,
            Some(vec![a, s, end]),
        ),
        (
            "a typed length beats the snap it points at",
            Kind::Measure,
            true,
            vec![M(s + p(3., 3.)), T("5"), K("enter")],
            None,
            Some(vec![a, towards_s, end]),
        ),
        (
            "Shift beats the snap: 45 degrees through S's projection",
            Kind::Measure,
            false,
            vec![Sc(s + p(3., 3.))],
            None,
            Some(vec![a, a + p(50., -50.), end]),
        ),
        (
            "Shift beats ortho",
            Kind::Measure,
            true,
            vec![Sc(p(260., 330.))],
            None,
            Some(vec![a, a + p(45., 45.), end]),
        ),
        (
            "a typed length beats Shift and keeps its direction",
            Kind::Measure,
            false,
            vec![Sm(p(260., 330.)), T("5"), K("enter")],
            None,
            Some(vec![a, a + p(1., 1.) * (50f64).sqrt(), end]),
        ),
        (
            "304 the draw tool types in canvas units",
            Kind::Draw,
            false,
            vec![T("5<90"), K("enter")],
            None,
            Some(vec![a, up(5.), end]),
        ),
        (
            "307 start_from begins at the point given",
            Kind::StartFrom,
            false,
            vec![M(p(260., 300.)), T("5"), K("enter")],
            None,
            Some(vec![a, a + p(10., 0.), end]),
        ),
        (
            "MK-109 digits with nothing in progress are not taken",
            Kind::StartFrom,
            false,
            vec![K("esc"), T("5")],
            None,
            None,
        ),
    ];
    let screen = |world: DVec2, cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| c.world_to_screen(world))
    };
    let step = |s: S, cx: &mut VisualTestContext| {
        let position = match s {
            C(w) | M(w) | Sc(w) | Sm(w) => Some(screen(w, cx)),
            _ => None,
        };
        let none = match s {
            Sc(_) | Sm(_) => graphite_ui_view::Modifiers::SHIFT,
            _ => graphite_ui_view::Modifiers::NONE,
        };
        canvas.update(cx, |c, cx| match s {
            C(_) | Sc(_) => {
                let position = position.unwrap_or_default();
                let button = graphite_ui_view::Button::Left;
                c.input(
                    ViewInput::Move {
                        position,
                        modifiers: none,
                    },
                    cx,
                );
                c.input(
                    ViewInput::Down {
                        button,
                        position,
                        modifiers: none,
                        clicks: 1,
                    },
                    cx,
                );
                c.input(
                    ViewInput::Up {
                        button,
                        position,
                        modifiers: none,
                    },
                    cx,
                );
            }
            M(_) | Sm(_) => c.input(
                ViewInput::Move {
                    position: position.unwrap_or_default(),
                    modifiers: none,
                },
                cx,
            ),
            T(text) => _ = c.type_text(text, cx),
            K("blur") => c.lose_input(cx),
            K(key) => {
                let id = match key {
                    "enter" => ids::ACTIVATE,
                    "tab" => ids::NEXT,
                    "esc" => actions::CANCEL,
                    _ => ids::DELETE,
                };
                assert!(c.run_command(id, cx), "{key} runs");
            }
        });
    };
    let shown = |cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| {
            let entry = c.state.pill.as_ref()?.entry.as_ref()?;
            let angle = entry.angle.as_ref().map(|a| format!("<{a}"));
            let error = if entry.error { "!" } else { "" };
            Some(format!(
                "{}{}{error}",
                entry.length,
                angle.unwrap_or_default()
            ))
        })
    };
    for (name, kind, ortho, steps, open, points) in rows {
        made.borrow_mut().clear();
        canvas.update(cx, |c, cx| {
            c.set_ortho_lock(ortho, cx);
            let tool: Box<dyn Tool<Space2d>> = match kind {
                Kind::Measure => Box::new(
                    MeasureTool::new(MeasureKind::Polyline)
                        .scale(half)
                        .typed_input(true),
                ),
                Kind::StartFrom => Box::new(
                    MeasureTool::new(MeasureKind::Polyline)
                        .scale(half)
                        .typed_input(true)
                        .start_from(a),
                ),
                Kind::Draw => Box::new(DrawTool::new(DrawKind::Polyline).typed_input(true)),
            };
            c.set_tool(tool, cx);
        });
        if kind != Kind::StartFrom {
            step(C(a), cx);
            step(M(p(260., 300.)), cx);
        }
        for s in steps {
            step(s, cx);
        }
        assert_eq!(shown(cx).as_deref(), open, "{name}: the entry left open");
        if open.is_some() {
            step(K("esc"), cx);
        }
        canvas.update(cx, |c, cx| c.set_ortho_lock(false, cx));
        if !name.starts_with("MK-109") {
            step(C(end), cx);
            step(K("enter"), cx);
        }
        let got = made.borrow().first().cloned();
        match (got, &points) {
            (Some((got, last)), Some(points)) => {
                let near = got.len() == points.len()
                    && got.iter().zip(points).all(|(g, w)| g.distance(*w) < 1e-6);
                assert!(near, "{name}: {got:?}");
                assert_eq!(Some(last), got.last().copied(), "{name}: the last point");
            }
            (got, _) => assert_eq!(got.map(|g| g.0), points.clone(), "{name}"),
        }
    }

    // UI-ME-305: the readout follows the live segment, with the angle
    // once a typed angle holds it.
    canvas.update(cx, |c, cx| {
        c.set_ortho_lock(false, cx);
        let tool = MeasureTool::new(MeasureKind::Length)
            .scale(half)
            .typed_input(true)
            .readout(|p| {
                let mut readout = Readout::new().text(format!("{:.1}", p.length));
                if p.held {
                    readout = readout.text(format!("{:.0}°", p.angle));
                }
                readout
            });
        c.set_tool(Box::new(tool), cx);
    });
    step(C(a), cx);
    step(M(p(260., 300.)), cx);
    let lines = |cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| {
            let pill = c.state.pill.as_ref();
            pill.map(|p| {
                p.lines
                    .iter()
                    .map(|l| l.text.to_string())
                    .collect::<Vec<_>>()
            })
        })
    };
    assert_eq!(lines(cx), Some(vec!["30.0".to_owned()]));
    step(T("<90"), cx);
    assert_eq!(lines(cx), Some(vec!["0.0".to_owned(), "90°".to_owned()]));
    step(K("esc"), cx);
    step(K("esc"), cx);
    assert_eq!(lines(cx), None, "the pill goes with the shape");
}

/// An entry the application opens at a point: the value starts selected,
/// what does not parse commits nothing, and Esc or a press cancels.
#[gpui::test]
fn prompts_commit_what_parses_and_cancel_otherwise(cx: &mut TestAppContext) {
    use crate::view::{Anchor, InlineEntry};
    let (canvas, cx) = scene(cx);
    let seen = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let open = |cx: &mut VisualTestContext| {
        let (commits, cancels) = (seen.clone(), seen.clone());
        let entry = InlineEntry::new("2.4")
            .ghost_suffix("m")
            .parse(|t| t.trim_end_matches('m').trim().parse().ok())
            .on_commit(move |v, _| commits.borrow_mut().push(format!("commit {v}")))
            .on_cancel(move |_| cancels.borrow_mut().push("cancel".into()));
        canvas.update(cx, |c, cx| {
            c.prompt_at(Anchor::Centre(DVec2::new(60., 20.)), entry, cx)
        });
    };
    // (name, typed text and keys, what is left in the entry, error, reported)
    type Row = (
        &'static str,
        Vec<&'static str>,
        Option<&'static str>,
        bool,
        &'static str,
    );
    let rows: [Row; 6] = [
        ("typing replaces the value", vec!["3"], Some("3"), false, ""),
        (
            "Enter commits the value",
            vec!["enter"],
            None,
            false,
            "commit 2.4",
        ),
        (
            "a unit typed parses",
            vec!["3", ".", "5", "m", "enter"],
            None,
            false,
            "commit 3.5",
        ),
        (
            "what does not parse stays",
            vec!["x", "enter"],
            Some("x"),
            true,
            "",
        ),
        ("Esc cancels", vec!["9", "escape"], None, false, "cancel"),
        (
            "Backspace on empty cancels",
            vec!["backspace", "backspace"],
            None,
            false,
            "cancel",
        ),
    ];
    for (name, keys, left, error, reported) in rows {
        seen.borrow_mut().clear();
        open(cx);
        for key in keys {
            canvas.update(cx, |c, cx| {
                if !c.prompt_key(key, cx) {
                    assert!(c.type_text(key, cx), "{name}: {key} is taken");
                }
            });
        }
        settle(cx);
        let state = canvas.read_with(cx, |c, _| {
            let prompt = c.prompt.as_ref();
            (
                prompt.map(|p| p.error).unwrap_or(false),
                c.prompting().map(str::to_owned),
            )
        });
        assert_eq!(state, (error, left.map(str::to_owned)), "{name}");
        assert_eq!(seen.borrow().join(","), reported, "{name}");
        canvas.update(cx, |c, cx| _ = c.cancel_prompt(cx));
    }
    // A press on the canvas cancels it.
    seen.borrow_mut().clear();
    open(cx);
    let position = DVec2::new(5., 5.);
    canvas.update(cx, |c, cx| {
        let button = graphite_ui_view::Button::Left;
        let modifiers = graphite_ui_view::Modifiers::NONE;
        c.input(
            ViewInput::Down {
                button,
                position,
                modifiers,
                clicks: 1,
            },
            cx,
        );
        c.input(
            ViewInput::Up {
                button,
                position,
                modifiers,
            },
            cx,
        );
    });
    settle(cx);
    assert_eq!(
        (
            canvas.read_with(cx, |c, _| c.prompting().is_none()),
            seen.borrow().join(",")
        ),
        (true, "cancel".to_owned())
    );
    // UI-ME-306: the pill keeps off the last segment and inside the view;
    // a free end past an edge holds it at the edge.
    let p = DVec2::new;
    let (small, drafting) = (p(400., 300.), p(960., 600.));
    // (view size, free end, last point, where the pill hangs, right, down)
    let rows = [
        (small, p(100., 100.), p(50., 50.), p(100., 100.), true, true),
        (
            small,
            p(300., 200.),
            p(350., 250.),
            p(300., 200.),
            false,
            false,
        ),
        (
            small,
            p(380., 100.),
            p(300., 50.),
            p(380., 100.),
            false,
            true,
        ),
        (small, p(20., 290.), p(60., 200.), p(20., 290.), true, false),
        (
            drafting,
            p(950., 590.),
            p(900., 560.),
            p(950., 590.),
            false,
            false,
        ),
        (
            drafting,
            p(1200., 700.),
            p(900., 500.),
            p(960., 600.),
            false,
            false,
        ),
        (
            drafting,
            p(-40., 20.),
            p(100., 100.),
            p(0., 20.),
            true,
            true,
        ),
    ];
    for (size, at, from, hang, right, down) in rows {
        assert_eq!(
            super::prompt::pill_side(at, Some(from), size),
            (hang, right, down),
            "{at} from {from} in {size}"
        );
    }
}

/// Real key presses through the window's key dispatch (UI-ME-301 to 303):
/// while an entry is open, a shortcut that types a character (`-` and `+`
/// zoom in the CAD preset) types it instead, and Enter, Backspace, Tab and
/// Esc edit the entry rather than run their commands; a typed measurement
/// the application inserts is one undo step; focus loss cancels a prompt.
#[gpui::test]
fn ui_me_301_keys_typed_into_an_entry_beat_shortcuts(cx: &mut TestAppContext) {
    use crate::item::Polyline;
    use crate::layer::Placement;
    use crate::measure::{Calibration, MeasureKind, MeasureTool};
    use crate::view::{Anchor, InlineEntry};
    use graphite_ui::gpui_kit::{IntoElement, ParentElement, Render, Styled, Window, div};
    struct Host(Entity<CanvasView>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            graphite_ui::command_scope(div().size_full()).child(self.0.clone())
        }
    }
    cx.update(graphite_ui::init);
    let history = cx.update(|cx| cx.new(|_| UndoStack::new()));
    let mut layer = ItemLayer::new();
    let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(40.));
    layer.insert(
        ItemId(1),
        Rect::new(rect, ShapeStyle::filled(Token::Accent)),
    );
    let (host, cx) = cx.add_window_view(move |_, cx| {
        Host(cx.new(|cx| {
            CanvasView::new(cx)
                .with_preset(presets::cad())
                .with_history(history)
                .with_layer(LayerProps::new("items"), layer)
        }))
    });
    let canvas = host.read_with(cx, |h, _| h.0.clone());
    // Focus listeners hear only an active window; a zoom jumps at once.
    cx.update(|window, cx| {
        window.activate_window();
        cx.set_reduce_motion(true);
    });
    let focus = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let focus = canvas.read(cx).focus.clone();
            window.focus(&focus, cx);
        })
    };
    cx.update(|_, cx| Commands::register(crate::commands(&presets::cad()), cx).detach());
    focus(cx);
    settle(cx);
    let log = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = log.clone();
    cx.update(|_, cx| {
        cx.subscribe(&canvas, move |canvas, event: &CanvasEvent, cx| {
            if let CanvasEvent::Measured { measurement, .. } = event {
                seen.borrow_mut().push(format!("{:?}", measurement.points));
                let stroke = Stroke::new(Token::Text, crate::paint::Length::World(1.));
                let item = Arc::new(Polyline::new(measurement.points.clone(), stroke));
                canvas.update(cx, |c, cx| {
                    c.insert_item(LayerId(0), item, Placement::default(), "Measure", cx);
                });
            }
        })
        .detach()
    });
    let keys = |keys: &str, cx: &mut VisualTestContext| {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            settle(cx);
        }
    };
    let one = (LayerId(0), ItemId(1));
    let read = |cx: &mut VisualTestContext| {
        canvas.read_with(cx, |c, _| {
            let items = [1, 2]
                .into_iter()
                .filter(|id| c.state.item((LayerId(0), ItemId(*id))).is_some())
                .count();
            (c.state.view.scale, items, c.prompting().map(str::to_owned))
        })
    };
    canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &[one], cx));
    let (zoom, _, _) = read(cx);

    // (keys, reported, the prompt left open)
    let rows = [
        ("- 1 . 5 backspace 2 enter", "commit -1.2", None),
        ("+ 3 = escape", "cancel", None),
        ("tab 7", "", Some("7")),
    ];
    for (typed, reported, left) in rows {
        log.borrow_mut().clear();
        let (commits, cancels) = (log.clone(), log.clone());
        let entry = InlineEntry::new("2.4")
            .on_commit(move |v, _| commits.borrow_mut().push(format!("commit {v}")))
            .on_cancel(move |_| cancels.borrow_mut().push("cancel".into()));
        canvas.update(cx, |c, cx| {
            c.prompt_at(Anchor::Centre(DVec2::splat(20.)), entry, cx)
        });
        settle(cx);
        keys(typed, cx);
        let left = left.map(str::to_owned);
        assert_eq!(read(cx), (zoom, 1, left), "{typed}: view, items, prompt");
        assert_eq!(log.borrow().join(","), reported, "{typed}");
    }
    // Focus moving away cancels the prompt left open.
    log.borrow_mut().clear();
    cx.update(|window, cx| {
        let elsewhere = cx.focus_handle();
        window.focus(&elsewhere, cx);
    });
    settle(cx);
    assert_eq!(
        read(cx),
        (zoom, 1, None),
        "focus moving away cancels the prompt"
    );
    assert_eq!(log.borrow().join(","), "cancel");
    focus(cx);
    // With nothing open, `-` is the shortcut again.
    keys("-", cx);
    let (zoomed, _, _) = read(cx);
    assert!(zoomed < zoom, "- zooms out: {zoomed} from {zoom}");

    // A measure tool's entry takes the same keys: 5 real units (10 canvas
    // units) at -90 degrees, straight down the page.
    log.borrow_mut().clear();
    let p = DVec2::new;
    let (a, end) = (p(100., 100.), p(160., 120.));
    canvas.update(cx, |c, cx| {
        let tool = MeasureTool::new(MeasureKind::Polyline)
            .scale(Calibration::uniform(0.5))
            .typed_input(true);
        c.set_tool(Box::new(tool), cx);
    });
    let click = |at: DVec2, cx: &mut VisualTestContext| {
        canvas.update(cx, |c, cx| {
            let (position, modifiers) = (c.world_to_screen(at), graphite_ui_view::Modifiers::NONE);
            let button = graphite_ui_view::Button::Left;
            let down = ViewInput::Down {
                button,
                position,
                modifiers,
                clicks: 1,
            };
            c.input(down, cx);
            c.input(
                ViewInput::Up {
                    button,
                    position,
                    modifiers,
                },
                cx,
            );
        });
        settle(cx);
    };
    click(a, cx);
    keys("5 tab - 9 0 enter", cx);
    click(end, cx);
    keys("enter", cx);
    let made = format!("{:?}", vec![a, a + p(0., 10.), end]);
    assert_eq!(log.borrow().join(","), made);
    assert_eq!(read(cx), (zoomed, 2, None), "measured and inserted");
    keys("secondary-z", cx);
    assert_eq!(read(cx), (zoomed, 1, None), "one undo takes it out");
}

#[gpui::test]
fn kept_snap_targets_match_a_fresh_gather_after_any_change(cx: &mut TestAppContext) {
    use crate::layer::{ImmediateLayer, Placement};
    use crate::snapping::MAX_TARGETS;
    let (canvas, cx) = scene(cx);
    let overlay = canvas.update(cx, |c, cx| {
        c.add_layer(
            LayerProps::new("overlay"),
            ImmediateLayer::new(|_, _| {}),
            cx,
        )
    });
    let more = canvas.update(cx, |c, cx| {
        c.add_layer(LayerProps::new("more"), ItemLayer::new(), cx)
    });
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let coord = |v: u64| v as f64 - 600.;
    for step in 0..400 {
        let layer = [LayerId(0), more][next(2) as usize];
        let id = ItemId(1 + next(24));
        let op = next(8);
        let (x, y) = (coord(next(1200)), coord(next(1200)));
        let (w, turn) = (1. + next(80) as f64, next(4) as f64);
        let pick = next(3);
        canvas.update(cx, |c, cx| match op {
            0 => {
                let rect = WorldRect::new(DVec2::ZERO, DVec2::new(w, w / 2.));
                let item = Rect::new(rect, ShapeStyle::filled(Token::Accent));
                let placement = Placement {
                    transform: DAffine2::from_translation(DVec2::new(x, y)),
                    ..Placement::default()
                };
                c.update_layer::<ItemLayer, _>(layer, cx, |l| {
                    l.insert_placed(id, Arc::new(item), placement)
                });
            }
            1 => {
                c.apply_transaction(layer, &[ItemOp::remove(id)], cx);
            }
            2 => {
                c.update_layer::<ItemLayer, _>(layer, cx, |l| l.set_hidden([id], pick == 0));
            }
            3 => {
                let props = c.layer_props(layer).unwrap().clone();
                let visible = !props.visible;
                c.set_layer_props(layer, props.visible(visible), cx);
            }
            4 => {
                let view = View2d {
                    center: DVec2::new(x, y),
                    scale: 0.25 * (1 + pick) as f64,
                    rotation: turn * 0.4,
                    ..View2d::default()
                };
                c.set_view(view, cx);
            }
            5 if pick == 0 => c.tools_mut().1.drop_lift(),
            5 => c.tools_mut().1.lift(&[(layer, id)]),
            6 => {
                c.update_layer::<ImmediateLayer, _>(overlay, cx, |_| ());
            }
            _ => {}
        });
        if next(3) == 0 {
            settle(cx);
        }
        canvas.read_with(cx, |c, _| {
            let s = &c.state;
            let fresh = s.nearest_targets(MAX_TARGETS);
            assert_eq!(s.snap_targets(MAX_TARGETS), fresh, "step {step}, op {op}");
            assert_eq!(
                s.snap_target_points(),
                s.snap_points_of(&fresh),
                "step {step}, op {op}"
            );
        });
    }
    // An overlay that reports a change every frame keeps the targets.
    let kept = canvas.read_with(cx, |c, _| c.state.snap_cache().targets);
    canvas.update(cx, |c, cx| {
        c.update_layer::<ImmediateLayer, _>(overlay, cx, |_| ());
    });
    settle(cx);
    let after = canvas.read_with(cx, |c, _| c.state.snap_cache().targets);
    assert!(
        Arc::ptr_eq(&kept, &after),
        "an overlay frame dropped the kept targets"
    );
}

/// Holds the canvas under test so the window outlives it, and paints the
/// test's images into the atlas while `paint_seeds` stands.
struct ReleaseProbe {
    canvas: Option<Entity<CanvasView>>,
    seeds: Vec<Arc<RenderImage>>,
    paint_seeds: bool,
}

impl Render for ReleaseProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let seeds = self.paint_seeds.then(|| self.seeds.clone());
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, _, window, _| {
                if let Some(seeds) = &seeds {
                    for image in seeds {
                        window
                            .paint_image(
                                bounds,
                                bounds,
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            )
                            .ok();
                    }
                }
            },
        )
        .absolute()
        .size_full();
        let mut root = div().size_full().child(surface);
        if let Some(canvas) = &self.canvas {
            root = root.child(canvas.clone());
        }
        root
    }
}

#[gpui::test]
fn release_drops_preview_and_sprite_images(cx: &mut TestAppContext) {
    cx.update(graphite_ui::init);
    let blank = || {
        image_of(TilePixels {
            width: 2,
            height: 2,
            bgra: vec![255; 16],
        })
        .expect("a blank image")
    };
    let (preview_image, sprite_image) = (blank(), blank());
    let (root, cx) = cx.add_window_view(|_, cx| ReleaseProbe {
        canvas: Some(cx.new(CanvasView::new)),
        seeds: vec![preview_image.clone(), sprite_image.clone()],
        paint_seeds: true,
    });
    settle(cx);
    let canvas = root.read_with(cx, |probe, _| probe.canvas.clone().expect("the canvas"));
    let weak = canvas.downgrade();
    canvas.update(cx, |c, _| {
        c.previews.insert(
            0,
            Preview {
                view: c.state.view,
                size: c.state.size,
                revision: 0,
                fresh: None,
                image: Some(preview_image.clone()),
                counts: Counts::default(),
            },
        );
        let mut painter = Painter::new();
        painter.rect(
            WorldRect::new(DVec2::ZERO, DVec2::splat(10.)),
            &ShapeStyle::filled(Token::Accent),
        );
        c.sprites.insert(
            (0, [0; 6], 0),
            Sprite {
                _drawing: Arc::new(painter.finish()),
                rect: WorldRect::EMPTY,
                image: sprite_image.clone(),
                used: true,
            },
        );
    });
    let in_atlas = |image: &Arc<RenderImage>, cx: &mut VisualTestContext| {
        cx.update(|window, _| window.has_image_atlas_entry(image))
    };
    assert!(
        in_atlas(&preview_image, cx) && in_atlas(&sprite_image, cx),
        "both images are in the atlas before release"
    );
    root.update(cx, |probe, cx| {
        probe.paint_seeds = false;
        probe.canvas = None;
        cx.notify();
    });
    drop(canvas);
    settle(cx);
    cx.run_until_parked();
    let released = weak.upgrade().is_none();
    assert!(released, "the canvas was released");
    assert!(
        !in_atlas(&preview_image, cx),
        "the preview image left the atlas on release"
    );
    assert!(
        !in_atlas(&sprite_image, cx),
        "the sprite image left the atlas on release"
    );
}
