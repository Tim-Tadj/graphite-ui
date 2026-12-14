//! The native batch (#138): `cargo bench -p graphite-ui-canvas --bench
//! native`. Prints a frame of a native layer of 1,000 mixed items, with and
//! without a halo round their labels, and one after 32 items of a raster
//! layer change, drawn as bridges until their tiles come (the most a layer
//! bridges), as p50, p99 and max in a full-HD test window (CPU time; no GPU).
use graphite_ui::gpui_kit::{TestAppContext, VisualTestContext, px, size};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    CanvasView, Halo, Item, ItemId, ItemLayer, Label, LayerCache, LayerId, LayerProps, Length,
    Placement, Polyline, Rect, ShapeStyle, Stroke, TextStyle, Token, VelloCpu, WorldRect,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ITEMS: usize = 1000;
const BRIDGED: usize = 32;
const ROUNDS: usize = 60;

fn item(i: usize, shift: f64, halo_on: bool) -> (ItemId, Arc<dyn Item>, Placement) {
    let at = DVec2::new((i % 40) as f64, (i / 40) as f64) * 10. + 1. + shift;
    let stroke = Stroke::new(Token::Accent, Length::World(0.5));
    let item: Arc<dyn Item> = match i % 3 {
        0 => Arc::new(Rect::new(
            WorldRect::new(at, at + DVec2::splat(7.)),
            ShapeStyle::filled(Token::Surface).stroke(stroke),
        )),
        1 => Arc::new(Polyline::new(
            [(0., 0.), (3., 7.), (5., 1.), (7., 6.)]
                .map(|(x, y)| at + DVec2::new(x, y))
                .to_vec(),
            stroke,
        )),
        _ => {
            let style = TextStyle::default().size(Length::World(3.));
            let halo = Halo::new(Token::Background, Length::Pixels(3.));
            let style = if halo_on { style.halo(halo) } else { style };
            Arc::new(Label::new(format!("T{i}"), at, style))
        }
    };
    (ItemId(i as u64), item, Placement::default())
}

fn report(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
    println!(
        "{name}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms over {}",
        at(0.5),
        at(0.99),
        at(1.),
        times.len()
    );
}

fn draw(cx: &mut VisualTestContext) -> Duration {
    let start = Instant::now();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    start.elapsed()
}

fn main() {
    for (cache, halo) in [
        (LayerCache::Native, false),
        (LayerCache::Native, true),
        (LayerCache::Raster, false),
    ] {
        let mut app = TestAppContext::single();
        app.update(graphite_ui::init);
        let (canvas, cx) = app.add_window_view(|_, cx| {
            CanvasView::new(cx)
                .with_rasterizer(Arc::new(VelloCpu::default()))
                .with_layer(
                    LayerProps::new("items").cache(cache),
                    ItemLayer::from_items((0..ITEMS).map(|i| item(i, 0., halo))),
                )
        });
        cx.simulate_resize(size(px(1920.), px(1080.)));
        canvas.update(cx, |c, cx| c.fit(cx));
        for _ in 0..10 {
            draw(cx);
            cx.run_until_parked();
        }
        let times: Vec<Duration> = (0..ROUNDS)
            .map(|round| {
                if cache == LayerCache::Native {
                    return draw(cx);
                }
                let shift = (round % 2) as f64 * 0.5;
                canvas.update(cx, |c, cx| {
                    c.update_layer::<ItemLayer, _>(LayerId(0), cx, |layer| {
                        for i in (0..ITEMS).step_by(ITEMS / BRIDGED + 1) {
                            let (id, item, placement) = item(i, shift, false);
                            layer.insert_placed(id, item, placement);
                        }
                    })
                });
                draw(cx);
                let spent = draw(cx);
                let bridged = canvas.read_with(cx, |c, _| c.stats().items_bridged);
                assert_eq!(bridged, BRIDGED);
                cx.run_until_parked();
                draw(cx);
                spent
            })
            .collect();
        let name = match (cache, halo) {
            (LayerCache::Native, false) => "native layer of 1,000 items: frame",
            (LayerCache::Native, true) => "native layer of 1,000 items, labels haloed: frame",
            _ => "32 items bridged: frame after the edit",
        };
        report(name, times);
    }
}
