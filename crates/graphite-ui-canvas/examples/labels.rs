//! Captions placed by `place_labels`: lengths above their lines, areas at
//! their deepest point, a short segment and a tiny area on leaders, ten
//! stacked lengths sliding clear of each other and a caption sliding off an
//! obstacle. `GRAPHITE_UI_DARK=1` starts dark, `GRAPHITE_UI_SIZE=1280x800`
//! sizes the window and `GRAPHITE_UI_BACKGROUND=1` opens it without the focus.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, Focusable, IntoElement, Render, Window, WindowBounds,
    WindowOptions, application, open_window, px, size,
};
use graphite_ui::prelude::*;
use graphite_ui::{Assets, Commands};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    Align, Baseline, CanvasPane, CanvasView, ItemId, ItemLayer, Label, LabelRequest, LayerProps,
    Length, Paint, Polyline, Rect, ShapeStyle, Stroke, TextStyle, Token, WorldRect, commands,
    place_labels,
};

const TEXT: f64 = 8.;

fn v(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

/// The lines and areas to caption, with their captions, and an obstacle.
fn sheet() -> (Vec<(bool, Vec<DVec2>, String)>, WorldRect) {
    let mut shapes = vec![
        (false, vec![v(0., 0.), v(160., 0.)], "4.00 m".into()),
        (false, vec![v(200., 120.), v(200., 0.)], "3.00 m".into()),
        (false, vec![v(380., 120.), v(260., 20.)], "3.91 m".into()),
        (false, vec![v(440., 60.), v(452., 60.)], "0.30 m".into()),
        (false, vec![v(0., 80.), v(160., 80.)], "4.00 m".into()),
        (
            true,
            vec![
                v(0., 180.),
                v(240., 180.),
                v(240., 380.),
                v(160., 380.),
                v(160., 240.),
                v(80., 240.),
                v(80., 380.),
                v(0., 380.),
            ],
            "31.2 m²".into(),
        ),
        (
            true,
            vec![v(300., 180.), v(312., 180.), v(312., 380.), v(300., 380.)],
            "0.6 m²".into(),
        ),
        (
            true,
            vec![v(400., 200.), v(406., 200.), v(406., 206.), v(400., 206.)],
            "0.01 m²".into(),
        ),
    ];
    shapes.extend((0..10).map(|i| {
        let y = 440. + 6. * i as f64;
        (
            false,
            vec![v(0., y), v(400., y)],
            format!("{}.00 m", 10 - i),
        )
    }));
    (shapes, WorldRect::new(v(60., 64.), v(100., 78.)))
}

struct Demo {
    canvas: Entity<CanvasView>,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (shapes, obstacle) = sheet();
        let box_of = |text: &str| v(0.56 * TEXT * text.chars().count() as f64, 1.25 * TEXT);
        let requests: Vec<LabelRequest> = shapes
            .iter()
            .map(|(area, points, text)| match area {
                true => LabelRequest::inside(points, box_of(text)),
                false => LabelRequest::along(points, box_of(text)),
            })
            .collect();
        let placed = place_labels(&requests, &[obstacle]);
        let line = Stroke::new(Token::Accent, Length::Pixels(1.5));
        let mut layer = ItemLayer::new();
        let mut id = 0;
        let mut next = || {
            id += 1;
            ItemId(id)
        };
        layer.insert(
            next(),
            Rect::new(
                obstacle,
                ShapeStyle::filled(Paint::Faded(Token::Danger, 0.2)),
            ),
        );
        for ((area, points, text), placement) in shapes.iter().zip(&placed) {
            if *area {
                let style =
                    ShapeStyle::filled(Paint::Faded(Token::Accent, 0.12)).stroke(line.clone());
                layer.insert(next(), Polyline::polygon(points.clone(), style));
            } else {
                layer.insert(next(), Polyline::new(points.clone(), line.clone()));
            }
            if let Some([from, to]) = placement.leader {
                layer.insert(
                    next(),
                    Polyline::new(vec![from, to], Stroke::hairline(Token::Muted)),
                );
            }
            let style = TextStyle::default()
                .size(Length::World(TEXT))
                .align(Align::Center)
                .baseline(Baseline::Middle)
                .angle(placement.rotation);
            layer.insert(next(), Label::new(text.clone(), placement.center, style));
        }
        let canvas = cx.new(|cx| CanvasView::new(cx).with_layer(LayerProps::new("Sheet"), layer));
        Commands::register(commands(canvas.read(cx).preset()), cx).detach();
        let focus = canvas.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        Self { canvas }
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        CanvasPane::new(&self.canvas)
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
                window.set_window_title("Labels");
                cx.new(|cx| Demo::new(window, cx))
            })
            .expect("failed to open the labels window");
        });
}
