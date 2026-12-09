//! Golden drawings rendered through `VelloCpu` and compared with stored
//! images. `GRAPHITE_GOLDEN_UPDATE=1` rewrites them; a missing one is written.
use graphite_ui_canvas::glam::{DAffine2, DVec2};
use graphite_ui_canvas::{
    Align, Length, Paint, Painter, Path, RasterJob, RasterLayer, Rasterizer, ShapeStyle, Stroke,
    SystemText, TextStyle, Token, VelloCpu, WorldRect,
};
use graphite_ui_view::Cancel;
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: u32 = 96;
/// Text rows need this font, so that every machine draws the same glyphs.
const FONT: &str = "Arial";

fn shapes(p: &mut Painter) {
    let style = ShapeStyle::filled(Paint::Faded(Token::Accent, 0.3))
        .stroke(Stroke::new(Token::Accent, Length::Pixels(2.)));
    p.rounded_rect(
        WorldRect::new(DVec2::splat(8.), DVec2::new(56., 40.)),
        6.,
        &style,
    );
    p.ellipse(DVec2::new(64., 64.), DVec2::new(20., 12.), &style);
    let path = Path::new().move_to(DVec2::new(8., 88.)).cubic_to(
        DVec2::new(30., 50.),
        DVec2::new(50., 110.),
        DVec2::new(88., 70.),
    );
    p.path(
        &path,
        &ShapeStyle::stroked(Stroke::new(Token::Danger, Length::World(3.))),
    );
}

fn clipped(p: &mut Painter) {
    p.push_clip(WorldRect::new(DVec2::splat(20.), DVec2::splat(76.)));
    p.ellipse(
        DVec2::splat(48.),
        DVec2::splat(40.),
        &ShapeStyle::filled(Token::Success),
    );
    p.pop_clip();
}

fn markers(p: &mut Painter) {
    for at in [DVec2::splat(-100.), DVec2::ZERO, DVec2::splat(100.)] {
        p.push_pixels(at);
        p.rect(
            WorldRect::new(DVec2::splat(-4.), DVec2::splat(4.)),
            &ShapeStyle::filled(Token::Warning),
        );
        p.pop_transform();
    }
}

fn text(angle: f64, turns: bool) -> impl Fn(&mut Painter) {
    move |p| {
        let style = TextStyle::default()
            .size(Length::World(16.))
            .align(Align::Center)
            .family(FONT)
            .angle(angle)
            .turns_with_view(turns);
        p.text("Ag 42", DVec2::splat(48.), &style);
    }
}

fn about_center(scale: f64, angle: f64) -> DAffine2 {
    let c = DVec2::splat(f64::from(SIZE) / 2.);
    DAffine2::from_translation(c)
        * DAffine2::from_angle(angle)
        * DAffine2::from_scale(DVec2::splat(scale))
        * DAffine2::from_translation(-c)
}

fn rgba(pixels: &[u8]) -> Vec<u8> {
    let mut out = pixels.to_vec();
    for p in out.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    out
}

#[test]
fn golden_drawings_match() {
    let fonts = SystemText::new();
    let has_font = fonts.has_family(FONT);
    let rasterizer = VelloCpu::new(Arc::new(fonts));
    let turn = 0.5;
    type Row<'a> = (&'a str, Box<dyn Fn(&mut Painter)>, DAffine2, f64, bool);
    let rows: Vec<Row> = vec![
        ("shapes", Box::new(shapes), DAffine2::IDENTITY, 0., false),
        (
            "shapes-rotated-view",
            Box::new(shapes),
            about_center(1., turn),
            turn,
            false,
        ),
        (
            "clip-rotated-view",
            Box::new(clipped),
            about_center(1., turn),
            turn,
            false,
        ),
        (
            "markers-zoomed-out",
            Box::new(markers),
            about_center(0.25, 0.),
            0.,
            false,
        ),
        (
            "text-angled",
            Box::new(text(0.6, false)),
            DAffine2::IDENTITY,
            0.,
            true,
        ),
        (
            "text-rotated-view-upright",
            Box::new(text(0., false)),
            about_center(1., turn),
            turn,
            true,
        ),
        (
            "text-turns-with-view",
            Box::new(text(0., true)),
            about_center(1., turn),
            turn,
            true,
        ),
    ];
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let update = std::env::var_os("GRAPHITE_GOLDEN_UPDATE").is_some();
    let mut failures = Vec::new();
    for (name, draw, to_pixels, turn, needs_font) in rows {
        if needs_font && !has_font {
            eprintln!("{name}: skipped, {FONT} is not installed");
            continue;
        }
        let mut painter = Painter::new();
        draw(&mut painter);
        let job = RasterJob {
            width: SIZE,
            height: SIZE,
            to_pixels,
            pixel: 1.,
            turn,
            layers: vec![RasterLayer {
                opacity: 1.,
                drawings: vec![Arc::new(painter.finish())],
            }],
            palette: graphite_ui::theme::palette(),
            family: FONT.into(),
            native_text: false,
            legibility: 4.,
        };
        let pixels = rasterizer
            .rasterize(&job, &Cancel::default())
            .expect("not cancelled");
        let actual = rgba(&pixels.bgra);
        let file = dir.join(format!("{name}.png"));
        if update || !file.exists() {
            image::save_buffer(&file, &actual, SIZE, SIZE, image::ColorType::Rgba8)
                .expect("golden written");
            eprintln!("{name}: written");
            continue;
        }
        let expected = image::open(&file).expect("golden read").to_rgba8();
        let off = actual
            .iter()
            .zip(expected.as_raw())
            .filter(|(a, b)| a.abs_diff(**b) > 24)
            .count();
        // Within a tolerance: a few edge pixels may differ between CPUs.
        if off * 200 > actual.len() {
            failures.push(format!("{name}: {off} channels differ"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
