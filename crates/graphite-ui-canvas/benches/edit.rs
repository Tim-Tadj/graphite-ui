//! Edits to one layer of 10,000 mixed items and the frames after them (#118,
//! #120): `cargo bench -p graphite-ui-canvas --bench edit`. Each case prints
//! the layer edit alone, the edit with the frame that shows it, and the next
//! frame, beside a quiet frame, as p50, p99 and max; a group of 1,000 selected
//! is edited, and duplicated, too. Drawn in a full-HD test window (CPU time; no
//! GPU). Judged against T.
use graphite_ui::gpui_kit::{TestAppContext, VisualTestContext, px, size};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    CanvasView, Item, ItemFilter, ItemId, ItemKey, ItemLayer, Label, LayerId, LayerProps, Length,
    Placement, Polyline, Rect, ShapeStyle, Stroke, TextStyle, Token, VelloCpu, WorldRect,
};
use graphite_ui_view::SelectOp;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDE: usize = 100;
const ITEMS: u64 = (SIDE * SIDE) as u64;
const ROUNDS: usize = 30;
const GROUP: u64 = 1000;

/// The first 1,000 items go together as one unit, and so do their copies.
struct Grouped;

impl ItemFilter for Grouped {
    fn unit(&self, key: ItemKey, out: &mut Vec<ItemKey>) {
        let first = key.1.0 / ITEMS * ITEMS;
        if key.1.0 - first < GROUP {
            out.extend((first..first + GROUP).map(|i| (key.0, ItemId(i))));
        }
    }
}

fn mixed(i: usize, at: DVec2) -> Arc<dyn Item> {
    painted(i, at, Token::Accent)
}

/// Item `i` at `at`, its shapes in `paint`.
fn painted(i: usize, at: DVec2, paint: Token) -> Arc<dyn Item> {
    let stroke = Stroke::new(paint, Length::World(0.5));
    match i % 3 {
        0 => Arc::new(Rect::new(
            WorldRect::new(at, at + DVec2::splat(7.)),
            ShapeStyle::filled(paint).stroke(stroke),
        )),
        1 => Arc::new(Polyline::new(
            [(0., 0.), (3., 7.), (5., 1.), (7., 6.)]
                .map(|(x, y)| at + DVec2::new(x, y))
                .to_vec(),
            stroke,
        )),
        _ => Arc::new(Label::new(
            format!("T{i}"),
            at,
            TextStyle::default().size(Length::World(4.)),
        )),
    }
}

fn at(i: usize) -> DVec2 {
    DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) * 10. + 1.
}

/// Item `i`, nudged by `shift` so that a replacement differs.
fn grid_item(i: usize, shift: f64) -> (ItemId, Arc<dyn Item>, Placement) {
    let item = mixed(i, at(i) + DVec2::splat(shift));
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

type Edit = Box<dyn Fn(&mut ItemLayer, usize)>;

fn replace(count: usize) -> Edit {
    Box::new(move |layer, round| {
        let shift = (round % 2) as f64 * 0.5;
        // Spread over the page, as markups edited together are.
        for k in 0..count {
            let i = (k * 7919 + round) % ITEMS as usize;
            let (id, item, placement) = grid_item(i, shift);
            layer.insert_placed(id, item, placement);
        }
    })
}

/// `count` items in place, in another colour each round: their bounds stay.
fn restyle(count: usize) -> Edit {
    Box::new(move |layer, round| {
        let paint = [Token::Accent, Token::Text][round % 2];
        for k in 0..count {
            let i = (k * 7919 + round) % ITEMS as usize;
            layer.insert_placed(
                ItemId(i as u64),
                painted(i, at(i), paint),
                Placement::default(),
            );
        }
    })
}

fn main() {
    let mut app = TestAppContext::single();
    app.update(graphite_ui::init);
    let (canvas, cx) = app.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(VelloCpu::default()))
            .with_layer(
                LayerProps::new("items"),
                ItemLayer::from_items((0..ITEMS as usize).map(|i| grid_item(i, 0.))),
            )
    });
    let draw = |cx: &mut VisualTestContext| {
        let start = Instant::now();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let spent = start.elapsed();
        cx.run_until_parked();
        spent
    };
    cx.simulate_resize(size(px(1920.), px(1080.)));
    canvas.update(cx, |c, cx| c.fit(cx));
    for _ in 0..10 {
        draw(cx);
    }
    let quiet: Vec<Duration> = (0..ROUNDS).map(|_| draw(cx)).collect();
    report("frame, nothing changed", quiet);

    let ids = || (0..ITEMS).map(ItemId);
    let remove: Edit = Box::new(move |layer, _| ids().for_each(|id| _ = layer.remove(id)));
    let insert: Edit = Box::new(|layer, _| {
        for i in 0..ITEMS as usize {
            let (id, item, placement) = grid_item(i, 0.);
            layer.insert_placed(id, item, placement);
        }
    });
    let hide: Edit = Box::new(move |layer, _| _ = layer.set_hidden(ids(), true));
    let show: Edit = Box::new(move |layer, _| _ = layer.set_hidden(ids(), false));
    // (name, edits in turn, items selected meanwhile, whether they are one group)
    let cases: Vec<(&str, Vec<Edit>, u64, bool)> = vec![
        ("replace 1", vec![replace(1)], 0, false),
        ("replace 1 of 1,000 selected", vec![replace(1)], 1000, false),
        (
            "replace 1 of a group of 1,000 selected",
            vec![replace(1)],
            GROUP,
            true,
        ),
        (
            "restyle 1 of a group of 1,000 selected",
            vec![restyle(1)],
            GROUP,
            true,
        ),
        ("replace 1,000", vec![replace(1000)], 0, false),
        ("restyle 1,000", vec![restyle(1000)], 0, false),
        (
            "10,000 removed, then inserted",
            vec![remove, insert],
            0,
            false,
        ),
        ("10,000 hidden, then shown", vec![hide, show], 0, false),
    ];
    for (name, edits, selected, grouped) in cases {
        let keys: Vec<ItemKey> = (0..selected).map(|i| (LayerId(0), ItemId(i))).collect();
        canvas.update(cx, |c, cx| {
            match grouped {
                true => c.set_item_filter(Box::new(Grouped)),
                false => c.set_item_filter(Box::new(|_: ItemKey| true)),
            }
            c.select(SelectOp::Replace, &keys, cx)
        });
        for _ in 0..3 {
            draw(cx);
        }
        let mut times = vec![[const { Vec::new() }; 3]; edits.len()];
        for round in 0..ROUNDS {
            for (edit, times) in edits.iter().zip(&mut times) {
                // A test window draws when the update that dirtied it ends.
                let start = Instant::now();
                let edited = canvas.update(cx, |c, cx| {
                    let start = Instant::now();
                    c.update_layer::<ItemLayer, _>(LayerId(0), cx, |l| edit(l, round));
                    start.elapsed()
                });
                times[0].push(edited);
                times[1].push(start.elapsed() + draw(cx));
                times[2].push(draw(cx));
                for _ in 0..3 {
                    draw(cx);
                }
            }
        }
        for (k, [edit, framed, next]) in times.into_iter().enumerate() {
            let step = match edits.len() {
                1 => name.to_string(),
                _ => format!("{name} [{}]", ["first", "then"][k]),
            };
            report(&format!("{step}: layer edit"), edit);
            report(&format!("{step}: edit and its frame"), framed);
            report(&format!("{step}: next frame"), next);
        }
    }

    // A selected group of 1,000 duplicated: its copies land beside it and are selected instead.
    let originals: Vec<ItemKey> = (0..GROUP).map(|i| (LayerId(0), ItemId(i))).collect();
    let copies: Vec<ItemKey> = (ITEMS..ITEMS + GROUP)
        .map(|i| (LayerId(0), ItemId(i)))
        .collect();
    canvas.update(cx, |c, _| c.set_item_filter(Box::new(Grouped)));
    let mut framed = Vec::new();
    for _ in 0..ROUNDS {
        canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &originals, cx));
        for _ in 0..3 {
            draw(cx);
        }
        let start = Instant::now();
        canvas.update(cx, |c, cx| {
            c.update_layer::<ItemLayer, _>(LayerId(0), cx, |l| {
                for (i, copy) in copies.iter().enumerate() {
                    let (_, item, placement) = grid_item(i, 3.);
                    l.insert_placed(copy.1, item, placement);
                }
            });
            c.select(SelectOp::Replace, &copies, cx);
        });
        framed.push(start.elapsed() + draw(cx));
        draw(cx);
        canvas.update(cx, |c, cx| {
            c.select(SelectOp::Replace, &originals, cx);
            c.update_layer::<ItemLayer, _>(LayerId(0), cx, |l| {
                copies.iter().for_each(|copy| _ = l.remove(copy.1))
            });
        });
    }
    report(
        "duplicate a group of 1,000 selected: edit and its frame",
        framed,
    );
}
