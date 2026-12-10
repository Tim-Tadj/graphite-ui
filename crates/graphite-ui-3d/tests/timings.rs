//! Prints planning, frame and readback times for large clouds, meshes and glyph sets on each
//! backend, and the time to cap a large solid; the GPU is skipped without a
//! hardware adapter. Run it optimised:
//! `cargo test --release -p graphite-ui-3d --test timings -- --ignored --nocapture`
use graphite_ui_3d::glam::{DAffine3, DVec2, DVec3, Vec3};
use graphite_ui_3d::{
    Camera, Cancel, CapStyle, ColorBy, Edges, EyeDome, FrameStats, GlyphSet, GlyphStyle, Instance,
    Layer, Mesh, MeshStyle, Orbit, PlanView, Planner, PointCloud, PointStyle, Ramp, RenderRequest,
    RenderSettings, Renderer, Scene, Section, Shading, Slice, SoftwareRenderer, Solid,
    TransferFunction, Volume, VolumeData, VolumeStyle, WgpuRenderer, turntable,
};
use graphite_ui_view::{BudgetPolicy, PacedBudget, Pacer, PlanMode};
use std::f64::consts::TAU;
use std::sync::Arc;
use std::time::Instant;

const SIZE: (u32, u32) = (1280, 800);
const BUDGET_MS: f64 = 25.;
const FRAMES: usize = 30;

/// Rolling terrain sampled on a square lattice, as an aerial scan would be.
fn terrain(points: usize) -> PointCloud {
    let side = (points as f32).sqrt().ceil() as usize;
    let step = 200. / side as f32;
    let positions: Vec<Vec3> = (0..points)
        .map(|index| {
            let (x, y) = ((index % side) as f32 * step, (index / side) as f32 * step);
            let z = 6. * (x * 0.05).sin() * (y * 0.04).cos() + 1.5 * (x * 0.31 + y * 0.17).sin();
            Vec3::new(x, y, z)
        })
        .collect();
    PointCloud::new(positions)
}

/// A closed torus of `triangles` about +Z: no poles, so every edge joins
/// two faces.
fn torus(triangles: usize) -> Mesh {
    let around = ((triangles / 4) as f64).sqrt() as u32 * 2;
    let tube = (triangles as u32 / 2 / around).max(3);
    let positions: Vec<DVec3> = (0..around)
        .flat_map(|i| (0..tube).map(move |j| (i, j)))
        .map(|(i, j)| {
            let (a, b) = (
                f64::from(i) / f64::from(around) * TAU,
                f64::from(j) / f64::from(tube) * TAU,
            );
            let r = 10. + 3. * b.cos();
            DVec3::new(r * a.cos(), r * a.sin(), 3. * b.sin())
        })
        .collect();
    let at = |i: u32, j: u32| (i % around) * tube + j % tube;
    let triangles: Vec<[u32; 3]> = (0..around)
        .flat_map(|i| (0..tube).map(move |j| (i, j)))
        .flat_map(|(i, j)| {
            let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            [[a, b, c], [a, c, d]]
        })
        .collect();
    Mesh::from_world(&positions, triangles)
}

#[test]
#[ignore = "a measurement, not a check"]
fn cap_times() {
    let torus = torus(1_000_000);
    let solid = Solid::new(torus).expect("a torus is closed");
    let style = CapStyle::default();
    let times = (0..5).map(|step| {
        let section = Section::plane(DVec3::new(0., 0., f64::from(step) * 0.3), DVec3::Y);
        let started = Instant::now();
        let layers = solid.cap(&section, DAffine3::IDENTITY, &style);
        assert!(!layers.is_empty(), "the plane cuts the torus");
        started.elapsed().as_secs_f32() * 1000.
    });
    println!(
        "cap of {} triangles: {}",
        solid.mesh().len(),
        summary(times)
    );
}

/// The fastest time is the one other work on the machine disturbed least.
fn summary(times: impl Iterator<Item = f32>) -> String {
    let mut times: Vec<f32> = times.collect();
    times.sort_by(f32::total_cmp);
    format!("{:.2} ms (median {:.2})", times[0], times[times.len() / 2])
}

#[test]
#[ignore = "a measurement, not a check"]
fn frame_times() {
    let gpu = WgpuRenderer::new()
        .inspect_err(|reason| println!("GPU skipped: {}", reason.describe()))
        .ok();
    let renderers: Vec<(&str, Box<dyn Renderer>)> = [
        Some((
            "cpu",
            Box::new(SoftwareRenderer::default()) as Box<dyn Renderer>,
        )),
        gpu.map(|gpu| ("gpu", Box::new(gpu) as Box<dyn Renderer>)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let ball = Arc::new(ball());
    for (name, mut renderer) in renderers {
        for points in [1_000_000, 10_000_000] {
            let color = ColorBy::Height {
                ramp: Ramp::Viridis,
                range: None,
            };
            let style = PointStyle { color, size: 2. };
            let scene = Scene::new().with(Layer::points("scan", terrain(points), style));
            measure(
                name,
                &mut *renderer,
                &format!("{points:>10} points"),
                &scene,
            );
        }
        // A million triangles in sixteen chunks, edged, then as nine instances.
        let torus = Arc::new(torus(1_000_000));
        let edged = MeshStyle::new(ColorBy::Uniform([170, 170, 180]), Shading::Smooth).edges(
            Edges::Feature,
            [40, 40, 40],
            1.,
        );
        let copies: Vec<Instance> = (0..9)
            .map(|at: u32| {
                let shift = DVec3::new(f64::from(at % 3), f64::from(at / 3), 0.) * 3.;
                Instance::new(DAffine3::from_translation(shift), at.into())
            })
            .collect();
        for (what, layer) in [
            (
                "1000000 triangles",
                Layer::mesh("torus", torus.clone(), edged.clone()),
            ),
            (
                "9 x 1000000 instanced",
                Layer::mesh("torus", torus.clone(), edged).instances(copies),
            ),
        ] {
            measure(name, &mut *renderer, what, &Scene::new().with(layer));
        }
        for glyphs in [100_000, 1_000_000] {
            let scene =
                Scene::new().with(Layer::glyphs("field", field(glyphs), GlyphStyle::default()));
            measure(
                name,
                &mut *renderer,
                &format!("{glyphs:>10} glyphs"),
                &scene,
            );
        }
        for (what, style) in [
            (
                "slices",
                VolumeStyle::Slices {
                    slices: (0..3).map(|axis| Slice::axis(axis, 100.)).collect(),
                    ramp: Ramp::Viridis,
                    range: None,
                },
            ),
            (
                "ray-march",
                VolumeStyle::RayMarch(TransferFunction::new(
                    Ramp::Turbo,
                    [(0., 0.6), (0.3, 0.2), (0.35, 0.)],
                )),
            ),
        ] {
            let scene = Scene::new().with(Layer::volume("ball", ball.clone(), style));
            measure(name, &mut *renderer, &format!("512³ {what}"), &scene);
        }
    }
}

/// Distances from the middle of a 512-point cube, in bytes.
fn ball() -> Volume {
    let n = 512;
    let values: Vec<u8> = (0..n * n * n)
        .map(|i| {
            let p = Vec3::new((i % n) as f32, (i / n % n) as f32, (i / n / n) as f32);
            (p.distance(Vec3::splat(255.5)) * 0.5) as u8
        })
        .collect();
    Volume::new(
        [n; 3],
        Vec3::splat(200. / 511.),
        VolumeData::U8(values.into()),
    )
}

/// A swirling field over the terrain, one arrow per lattice point.
fn field(glyphs: usize) -> GlyphSet {
    let cloud = terrain(glyphs);
    let positions: Vec<Vec3> = (0..glyphs)
        .map(|index| cloud.position(index).unwrap().as_vec3())
        .collect();
    let vectors: Vec<Vec3> = positions
        .iter()
        .map(|p| Vec3::new(100. - p.y, p.x - 100., 5.) * 0.02)
        .collect();
    GlyphSet::new(positions, vectors)
}

/// Rested and interactive frames of `scene` turning, with their plans.
fn measure(name: &str, renderer: &mut dyn Renderer, what: &str, scene: &Scene) {
    let (planner, policy) = (Planner::default(), PacedBudget::default());
    let (bounds, size) = (scene.bounds(), DVec2::new(SIZE.0.into(), SIZE.1.into()));
    let mut camera = Camera::default();
    camera.fit(bounds.center(), bounds.radius(), size);
    let (heading, elevation) = Orbit::default().angles(&camera);
    let mut pacer = Pacer::default();
    // A frame and the time its budgets took.
    let mut frame = |mode: PlanMode, pacer: &Pacer, heading: f64| {
        let mut turned = camera;
        turned.set_axes(turntable(heading, elevation));
        turned.fit(bounds.center(), bounds.radius(), size);
        let budgeting = Instant::now();
        let budgets = policy.budgets(pacer, mode, BUDGET_MS);
        let budget_ms = budgeting.elapsed().as_secs_f32() * 1e3;
        let view = PlanView::new(turned, SIZE.0, SIZE.1, 1.);
        let planning = Instant::now();
        let capabilities = renderer.capabilities();
        let mut list = planner.plan(scene, view, &budgets, &capabilities, mode, &());
        list.stats.plan_ms = planning.elapsed().as_secs_f32() * 1e3;
        let settings = RenderSettings {
            upload_bytes: budgets.upload_bytes,
            ..RenderSettings::new([247, 248, 250], Some(EyeDome::default()))
        };
        let request = RenderRequest::new(Arc::new(list), settings);
        let frame = renderer.render(&request, &Cancel::default()).unwrap();
        renderer.recycle(frame.picks);
        (frame.stats, budget_ms)
    };
    let turn = |step: usize| heading + step as f64 * 0.02;
    // The first frame uploads the data.
    frame(PlanMode::Rested, &pacer, turn(0));
    let full: Vec<(FrameStats, f32)> = (0..FRAMES)
        .map(|step| frame(PlanMode::Rested, &pacer, turn(step)))
        .collect();
    let moving: Vec<(FrameStats, f32)> = (0..FRAMES * 2)
        .map(|step| {
            let (stats, budget_ms) = frame(PlanMode::Interactive, &pacer, turn(step));
            let (draw, total) = (stats.draw_ms.into(), stats.total_ms.into());
            pacer.record(stats.plan.cost, draw, total);
            (stats, budget_ms)
        })
        .collect();
    let settled = &moving[FRAMES..];
    println!(
        "{name} {what} at {}x{}: plan {} interactive, {} rested; budget {}; \
         full frame {}, readback {}; interactive frame {} drawing {:.0}%{}",
        SIZE.0,
        SIZE.1,
        summary(settled.iter().map(|(stats, _)| stats.plan.plan_ms)),
        summary(full.iter().map(|(stats, _)| stats.plan.plan_ms)),
        summary(settled.iter().map(|(_, budget_ms)| *budget_ms)),
        summary(full.iter().map(|(stats, _)| stats.total_ms)),
        summary(full.iter().map(|(stats, _)| stats.readback_ms)),
        summary(settled.iter().map(|(stats, _)| stats.total_ms)),
        settled.last().map_or(1., |(stats, _)| stats.plan.share) * 100.,
        full.last()
            .map_or(String::new(), |(stats, _)| match stats.march_share {
                0. => String::new(),
                share => format!(", marching {:.0}% of pixels", share * 100.),
            }),
    );
}
