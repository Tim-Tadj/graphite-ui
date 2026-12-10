//! A STEP or BREP file in a 3D viewport: faces and edges streamed by level,
//! cut through the middle with the kernel's exact cap. `cargo run --example
//! viewer -- model.step`; with no file it shows a block with a hole.
//! `GRAPHITE_OCCT_SHOT=shot.png` saves a snapshot after a few seconds and quits.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::{Assets, theme};
use graphite_ui_3d::glam::DVec3;
use graphite_ui_3d::{
    CapStyle, ColorBy, Hatch, Layer, LineStyle, MeshStyle, Scene, Section, Shading,
    SnapshotContent, SourceStyle, StandardView, Viewport3d, ViewportPane,
};
use graphite_ui_occt::{Body, BodySource, Levels, OcctError, Part};
use graphite_ui_view::SnapshotOptions;
use std::sync::Arc;
use std::time::Duration;

fn body() -> Result<Body, OcctError> {
    match std::env::args().nth(1) {
        Some(path) if path.to_lowercase().ends_with(".brep") => Body::read_brep(path),
        Some(path) => Body::read_step(path),
        None => {
            let hole = Body::cylinder(DVec3::new(5., 4., -1.), 2., 8.)?;
            Body::cuboid(DVec3::ZERO, DVec3::new(10., 8., 6.))?.subtract(&hole)
        }
    }
}

fn scene(body: &Body) -> Scene {
    let style = SourceStyle {
        mesh: MeshStyle::new(ColorBy::Uniform([176, 180, 190]), Shading::Flat),
        lines: LineStyle::new([40, 44, 54], 1.5),
        cap: CapStyle::new([206, 96, 72]).hatch(Hatch {
            color: [120, 50, 40],
            spacing: body.bounds().radius() / 25.,
            angle: 0.8,
            width: 1.,
        }),
        ..SourceStyle::default()
    };
    let part = |part| Arc::new(BodySource::new(body.clone(), part, Levels::default()));
    let mut scene = Scene::new()
        .with(Layer::source("Faces", part(Part::Faces), style.clone()))
        .with(Layer::source("Edges", part(Part::Edges), style));
    scene.set_sections([Section::plane(body.bounds().center(), DVec3::Y)]);
    scene
}

struct Viewer {
    viewport: Entity<Viewport3d>,
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(ViewportPane::new(&self.viewport))
    }
}

fn snapshot_later(viewport: Entity<Viewport3d>, path: String, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(4)).await;
        let job = cx.update(|cx| {
            let options = SnapshotOptions::default();
            viewport
                .read(cx)
                .snapshot(&options, SnapshotContent::Composited, cx)
        });
        if let Some(shot) = job.await {
            shot.image.save(&path).expect("saved the snapshot");
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

fn main() {
    let body = body().expect("read the model");
    application()
        .with_assets(Assets::default())
        .run(move |cx: &mut App| {
            graphite_ui::init(cx);
            let dark = std::env::var_os("GRAPHITE_UI_DARK").is_some();
            theme::set_appearance(theme::Appearance::from_dark(dark), cx);
            let bounds = Bounds::centered(None, size(px(960.), px(720.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..WindowOptions::default()
            };
            let (_, viewer) = open_window(options, cx, |_, cx| {
                let viewport = cx.new(|cx| {
                    let mut viewport = Viewport3d::new(scene(&body), cx);
                    viewport.look(StandardView::Isometric, cx);
                    viewport.fit(cx);
                    viewport
                });
                cx.new(|_| Viewer { viewport })
            })
            .expect("opened the viewer");
            if let Ok(path) = std::env::var("GRAPHITE_OCCT_SHOT") {
                let viewport = viewer.read(cx).viewport.clone();
                snapshot_later(viewport, path, cx);
            }
        });
}
