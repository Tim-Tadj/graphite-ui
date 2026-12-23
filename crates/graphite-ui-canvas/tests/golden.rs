//! Golden drawings rendered through `VelloCpu` and compared with stored
//! images. `GRAPHITE_GOLDEN_UPDATE=1` rewrites them; a missing one is written.
use graphite_ui_canvas::glam::{DAffine2, DVec2};
use graphite_ui_canvas::{
    Align, Blend, CanvasImage, CanvasSvg, Dash, Fill, GlyphRun, ImageSampling, Length, Marker,
    Paint, Painter, Path, RasterJob, RasterLayer, Rasterizer, Shadow, ShapeStyle, Stroke, Symbol,
    SystemText, TextEngine, TextStyle, Token, VelloCpu, WorldRect,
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

fn dashes(p: &mut Painter) {
    let line = |y: f64| {
        [
            DVec2::new(10., y),
            DVec2::new(50., y + 10.),
            DVec2::new(86., y),
        ]
    };
    let stroke = |dash| Stroke::new(Token::Text, Length::Pixels(2.)).dash(dash);
    p.polyline(&line(14.), &stroke(Dash::pixels(&[6., 3.])));
    p.polyline(
        &line(40.),
        &stroke(Dash::world(&[8., 4., 2., 4.]).offset(3.)),
    );
    p.polyline(&line(66.), &stroke(Dash::pixels(&[0.5, 0.5])));
}

fn markers_at_ends(p: &mut Painter) {
    let tick = Path::new()
        .move_to(DVec2::ZERO)
        .line_to(DVec2::new(-3., 2.))
        .line_to(DVec2::new(-3., -2.))
        .close();
    let ends = [
        (Marker::Arrow, Marker::OpenArrow),
        (Marker::Diamond, Marker::Circle),
        (Marker::Bar, Marker::Path(Arc::new(tick))),
    ];
    for (i, (start, end)) in ends.into_iter().enumerate() {
        let y = 18. + 30. * i as f64;
        let stroke = Stroke::new(Token::Accent, Length::Pixels(2.))
            .start(start)
            .end(end);
        p.line(DVec2::new(14., y), DVec2::new(82., y + 6.), &stroke);
    }
}

fn fills(p: &mut Painter) {
    let stops = [
        (0., Token::Accent),
        (0.5, Token::Warning),
        (1., Token::Danger),
    ];
    let shadow = Shadow::new(Paint::Faded(Token::Text, 0.5), DVec2::new(3., 3.), 3.);
    let linear = Fill::linear(DVec2::new(8., 8.), DVec2::new(48., 40.), stops);
    p.rect(
        WorldRect::new(DVec2::splat(8.), DVec2::new(48., 40.)),
        &ShapeStyle::filled(linear).shadow(shadow),
    );
    let radial = Fill::radial(DVec2::new(70., 26.), 18., stops);
    p.ellipse(
        DVec2::new(70., 26.),
        DVec2::splat(18.),
        &ShapeStyle::filled(radial),
    );
    let hatch = Fill::hatch(Token::Success, 0.8, Length::Pixels(5.));
    p.rect(
        WorldRect::new(DVec2::new(8., 52.), DVec2::new(88., 88.)),
        &ShapeStyle::filled(hatch).stroke(Stroke::hairline(Token::Success)),
    );
}

fn clip_path(p: &mut Painter) {
    let star = Path::new()
        .move_to(DVec2::new(48., 6.))
        .line_to(DVec2::new(88., 80.))
        .line_to(DVec2::new(8., 36.))
        .line_to(DVec2::new(88., 36.))
        .line_to(DVec2::new(8., 80.))
        .close();
    p.push_clip_path(&star);
    for i in 0..6 {
        let x = 8. + 14. * f64::from(i);
        let token = if i % 2 == 0 {
            Token::Accent
        } else {
            Token::Info
        };
        p.rect(
            WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 14., 96.)),
            &ShapeStyle::filled(token),
        );
    }
    p.pop_clip();
}

fn blends(p: &mut Painter) {
    let square = |p: &mut Painter, at: DVec2, token| {
        p.rect(WorldRect::new(at, at + 36.), &ShapeStyle::filled(token));
    };
    for (i, blend) in [Blend::Normal, Blend::Multiply].into_iter().enumerate() {
        let y = 8. + 44. * i as f64;
        square(p, DVec2::new(8., y), Token::Warning);
        p.push_group(0.6, blend);
        square(p, DVec2::new(26., y + 4.), Token::Accent);
        square(p, DVec2::new(44., y), Token::Danger);
        p.pop_group();
    }
}

/// Every mode in a cell of a four by four grid: a disc over two tones.
fn blend_modes(p: &mut Painter) {
    for (i, blend) in Blend::ALL.into_iter().enumerate() {
        let at = DVec2::new((i % 4) as f64, (i / 4) as f64) * 24.;
        let half = |x: f64| WorldRect::new(at + DVec2::new(x, 1.), at + DVec2::new(x + 11., 23.));
        p.rect(half(1.), &ShapeStyle::filled(Token::Warning));
        p.rect(half(12.), &ShapeStyle::filled(Token::Info));
        p.push_group(1., blend);
        let disc = ShapeStyle::filled(Token::Danger);
        p.ellipse(at + 12., DVec2::splat(8.), &disc);
        p.pop_group();
    }
}

/// Glyphs by id from the bytes of a font, level and under a transform.
fn glyphs(p: &mut Painter) {
    let Some(shaped) = SystemText::new().shape("Ag 42", Some(FONT), 18.) else {
        return;
    };
    let run = GlyphRun::from_shaped(&shaped, Token::Text);
    p.glyphs(&run, DVec2::new(8., 30.));
    p.push_transform(DAffine2::from_scale_angle_translation(
        DVec2::splat(1.5),
        0.5,
        DVec2::new(14., 48.),
    ));
    p.glyphs(
        &GlyphRun {
            paint: Token::Accent.into(),
            ..run
        },
        DVec2::ZERO,
    );
    p.pop_transform();
}

fn symbols(p: &mut Painter) {
    let pin = Symbol::record(|p| {
        let style = ShapeStyle::filled(Token::Accent).stroke(Stroke::hairline(Token::Text));
        p.polygon(
            &[DVec2::ZERO, DVec2::new(-6., -14.), DVec2::new(6., -14.)],
            &style,
        );
        p.ellipse(DVec2::new(0., -14.), DVec2::splat(6.), &style);
    });
    for (i, paint) in [None, Some(Paint::Token(Token::Danger)), None]
        .into_iter()
        .enumerate()
    {
        let at = DVec2::new(20. + 28. * i as f64, 60.);
        let place = DAffine2::from_translation(at) * DAffine2::from_angle(0.4 * i as f64);
        p.symbol(&pin, place, paint);
    }
}

fn images(p: &mut Painter) {
    let mut rgba = Vec::new();
    for i in 0..16u8 {
        let on = (i % 4 + i / 4) % 2 == 0;
        rgba.extend(if on {
            [30, 90, 200, 255]
        } else {
            [240, 180, 40, 160]
        });
    }
    let checker = CanvasImage::from_rgba(4, 4, rgba).expect("4 by 4");
    let at = |x: f64, y: f64| WorldRect::new(DVec2::new(x, y), DVec2::new(x + 36., y + 36.));
    p.image(at(8., 8.), &checker, 1., ImageSampling::Nearest);
    p.image(at(52., 52.), &checker, 0.7, ImageSampling::Linear);
}

/// An even-odd ring, a stroked check and a faded dot, tinted twice.
fn svg(p: &mut Painter) {
    let icon = CanvasSvg::parse(
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
            <path fill-rule="evenodd" d="M12 2a10 10 0 1 1 0 20a10 10 0 1 1 0-20zm0 4a6 6 0 1 0 0 12a6 6 0 1 0 0-12z"/>
            <path d="M8 12l3 3l5-6" fill="none" stroke="red" stroke-width="2" stroke-linecap="round"/>
            <circle cx="20" cy="4" r="3" fill="blue" opacity="0.5"/>
        </svg>"#,
    )
    .expect("parses");
    let at = |x: f64, y: f64| WorldRect::new(DVec2::new(x, y), DVec2::new(x + 40., y + 40.));
    p.svg(at(6., 6.), &icon, Token::Accent, 1.);
    p.svg(at(50., 50.), &icon, Token::Danger, 0.7);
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

type Draw = Box<dyn Fn(&mut Painter)>;
type Row = fn(&mut Painter);

/// Each row: its name, the drawing, world to pixels, the view's turn and
/// whether it needs [`FONT`].
fn rows() -> Vec<(String, Draw, DAffine2, f64, bool)> {
    let turn = 0.5;
    let fixed: Vec<(&str, Draw, DAffine2, f64, bool)> = vec![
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
        (
            "blend-modes",
            Box::new(blend_modes),
            DAffine2::IDENTITY,
            0.,
            false,
        ),
        ("glyphs", Box::new(glyphs), DAffine2::IDENTITY, 0., true),
    ];
    let mut rows: Vec<_> = fixed
        .into_iter()
        .map(|(name, draw, to, turn, font)| (name.to_string(), draw, to, turn, font))
        .collect();
    let styled: [(&str, Row); 8] = [
        ("images", images),
        ("svg", svg),
        ("dashes", dashes),
        ("ends", markers_at_ends),
        ("fills", fills),
        ("clip-path", clip_path),
        ("blends", blends),
        ("symbols", symbols),
    ];
    for (name, draw) in styled {
        for degrees in [0, 30, 90] {
            let turn = f64::from(degrees).to_radians();
            let to = about_center(1., turn);
            rows.push((format!("{name}-{degrees}"), Box::new(draw), to, turn, false));
        }
    }
    rows
}

fn job(draw: &Draw, to_pixels: DAffine2, turn: f64) -> RasterJob {
    let mut painter = Painter::new();
    draw(&mut painter);
    RasterJob {
        width: SIZE,
        height: SIZE,
        to_pixels,
        pixel: 1.,
        turn,
        layers: vec![RasterLayer::new(vec![Arc::new(painter.finish())])],
        palette: graphite_ui::theme::palette(),
        family: FONT.into(),
        native_text: false,
        legibility: 4.,
        min_dash: 1.,
    }
}

/// Premultiplied, as the pixels show over a background.
fn shown(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for p in out.chunks_exact_mut(4) {
        let alpha = u16::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * alpha + 127) / 255) as u8;
        }
    }
    out
}

/// Renders every row through `rasterizer` and compares it with the stored
/// image; with `write` and `GRAPHITE_GOLDEN_UPDATE` set, the image is
/// written instead.
/// Another rasteriser is compared as shown, since the colour of nearly clear
/// pixels differs between rasterisers and is never seen.
fn compare(rasterizer: &dyn Rasterizer, write: bool) -> Vec<String> {
    let has_font = SystemText::new().has_family(FONT);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let update = write && std::env::var_os("GRAPHITE_GOLDEN_UPDATE").is_some();
    let mut failures = Vec::new();
    for (name, draw, to_pixels, turn, needs_font) in rows() {
        if needs_font && !has_font {
            eprintln!("{name}: skipped, {FONT} is not installed");
            continue;
        }
        let pixels = rasterizer
            .rasterize(&job(&draw, to_pixels, turn), &Cancel::default())
            .expect("not cancelled");
        let actual = rgba(&pixels.bgra);
        let file = dir.join(format!("{name}.png"));
        if update {
            image::save_buffer(&file, &actual, SIZE, SIZE, image::ColorType::Rgba8)
                .expect("golden written");
            eprintln!("{name}: written");
            continue;
        }
        let Ok(expected) = image::open(&file) else {
            failures.push(format!(
                "{name}: no golden; write it with GRAPHITE_GOLDEN_UPDATE=1"
            ));
            continue;
        };
        let mut expected = expected.into_rgba8().into_raw();
        let mut actual = actual;
        if !write {
            (actual, expected) = (shown(&actual), shown(&expected));
        }
        let off = actual
            .iter()
            .zip(&expected)
            .filter(|(a, b)| a.abs_diff(**b) > 24)
            .count();
        // Within a tolerance: a few edge pixels may differ between machines.
        if off * 200 > actual.len() {
            failures.push(format!(
                "{} {name}: {off} channels differ",
                rasterizer.name()
            ));
        }
    }
    failures
}

#[test]
fn golden_drawings_match() {
    let rasterizer = VelloCpu::new(Arc::new(SystemText::new()));
    let failures = compare(&rasterizer, true);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Layers with a tint, a blend mode and a clip, on pixel edges so that only
/// the colours count, which are to agree within one level.
#[cfg(feature = "raster-gpu")]
fn styled_layers_differ(gpu: &dyn Rasterizer) -> Vec<String> {
    use graphite_ui_canvas::LayerBlend;
    let cpu = VelloCpu::default();
    let square = |from: f64, to: f64| WorldRect::new(DVec2::splat(from), DVec2::splat(to));
    let below: Draw = Box::new(move |p| {
        p.rect(square(0., 60.), &ShapeStyle::filled(Token::Warning));
    });
    let above: Draw = Box::new(move |p| {
        p.rect(square(10., 90.), &ShapeStyle::filled(Token::Surface));
        p.rect(square(20., 50.), &ShapeStyle::filled(Token::Text));
        let faint = Paint::Faded(Token::Accent, 0.4);
        p.rect(square(40., 94.), &ShapeStyle::filled(faint));
    });
    let tint = Token::Danger.resolve(&graphite_ui::theme::palette());
    let mut failures = Vec::new();
    for blend in [
        LayerBlend::Normal,
        LayerBlend::Multiply,
        LayerBlend::Difference,
    ] {
        for (tint, clip, opacity, alone) in [
            (None, None, 1., false),
            (Some(tint), None, 1., true),
            (Some(tint.opacity(0.5)), Some(square(16., 70.)), 0.6, false),
            (Some(tint), Some(square(16., 70.)), 0.6, true),
        ] {
            let mut both = job(&below, DAffine2::IDENTITY, 0.);
            let mut styled = job(&above, DAffine2::IDENTITY, 0.).layers.remove(0);
            (styled.tint, styled.clip, styled.blend) = (tint, clip, blend);
            (styled.opacity, styled.alone) = (opacity, alone);
            both.layers.push(styled);
            let [a, b] = [&cpu as &dyn Rasterizer, gpu].map(|rasterizer| {
                let pixels = rasterizer.rasterize(&both, &Cancel::default());
                shown(&rgba(&pixels.expect("not cancelled").bgra))
            });
            let most = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
            if most > Some(1) {
                failures.push(format!("{blend:?} {tint:?} {clip:?} {alone}: {most:?}"));
            }
        }
    }
    failures
}

/// The same table through `VelloGpu`, against the same images. Without a
/// hardware adapter it is reported as skipped, and fails with
/// `GRAPHITE_REQUIRE_GPU=1`; a device that fails part way hands tiles to the
/// CPU, so the backend is checked again at the end.
#[cfg(feature = "raster-gpu")]
#[test]
fn gpu_matches_the_golden_table() {
    use graphite_ui_canvas::VelloGpu;
    use graphite_ui_view::{CpuReason, GpuPreference, RenderBackend};
    let open = || {
        let rasterizer = VelloGpu::new(GpuPreference::Auto, Arc::new(SystemText::new()));
        let backend = rasterizer.open();
        (rasterizer, backend)
    };
    let on_gpu = |(_, backend): &(_, RenderBackend)| matches!(backend, RenderBackend::Gpu { .. });
    // SAFETY: nextest runs each test alone in its process, on one thread so far.
    let (rasterizer, backend) = unsafe { graphite_ui_view::vulkan_first(open, on_gpu) };
    match backend {
        RenderBackend::Gpu { adapter, .. } => eprintln!("parity on {adapter}"),
        RenderBackend::Cpu(reason @ (CpuReason::DeviceFailed | CpuReason::OutOfMemory)) => {
            panic!("{}", reason.describe())
        }
        other => {
            let required = std::env::var_os("GRAPHITE_REQUIRE_GPU").is_some_and(|v| v == "1");
            assert!(!required, "GRAPHITE_REQUIRE_GPU=1: {other}");
            eprintln!("GPU parity SKIPPED: {other}");
            return;
        }
    }
    let mut failures = compare(&rasterizer, false);
    failures.extend(styled_layers_differ(&rasterizer));
    let backend = rasterizer.backend();
    assert!(
        matches!(backend, RenderBackend::Gpu { .. }),
        "drawn by {backend}, not the GPU"
    );
    assert!(failures.is_empty(), "{failures:#?}");
}
