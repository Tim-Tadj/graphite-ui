//! Prints frame and readback times for large clouds on each backend; the GPU
//! is skipped without a hardware adapter. Run it optimised:
//! `cargo test --release -p graphite-ui-3d --test timings -- --ignored --nocapture`
use graphite_ui_3d::glam::{DVec2, Vec3};
use graphite_ui_3d::{
    Camera, Cancel, ColorBy, EyeDome, FrameStats, Layer, Orbit, Pacer, PointCloud, PointStyle,
    Ramp, RenderRequest, RenderSettings, Renderer, Scene, SoftwareRenderer, WgpuRenderer,
    turntable,
};
use std::sync::Arc;

const SIZE: (u32, u32) = (1280, 800);
const BUDGET_MS: f32 = 25.;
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

/// The fastest frame is the one other work on the machine disturbed least.
fn summary(stats: &[FrameStats], time: impl Fn(&FrameStats) -> f32) -> String {
    let mut times: Vec<f32> = stats.iter().map(time).collect();
    times.sort_by(f32::total_cmp);
    format!("{:.1} ms (median {:.1})", times[0], times[times.len() / 2])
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
    for (name, mut renderer) in renderers {
        for points in [1_000_000, 10_000_000] {
            let color = ColorBy::Height {
                ramp: Ramp::Viridis,
                range: None,
            };
            let style = PointStyle { color, size: 2. };
            let scene = Arc::new(Scene::new().with(Layer::points("scan", terrain(points), style)));
            let (bounds, size) = (scene.bounds(), DVec2::new(SIZE.0.into(), SIZE.1.into()));
            let mut camera = Camera::default();
            camera.fit(bounds.center(), bounds.radius(), size);
            let (heading, elevation) = Orbit::default().angles(&camera);
            let mut pacer = Pacer::default();
            let mut frame = |stride: usize, heading: f64| {
                let mut turned = camera;
                turned.set_axes(turntable(heading, elevation));
                turned.fit(bounds.center(), bounds.radius(), size);
                let request = RenderRequest {
                    scene: scene.clone(),
                    camera: turned,
                    width: SIZE.0,
                    height: SIZE.1,
                    scale: 1.,
                    stride,
                    settings: RenderSettings {
                        background: [247, 248, 250],
                        eye_dome: Some(EyeDome::default()),
                    },
                    pointer: None,
                };
                let frame = renderer.render(&request, &Cancel::default()).unwrap();
                renderer.recycle(frame.picks);
                frame.stats
            };
            let turn = |step: usize| heading + step as f64 * 0.02;
            // The first frame uploads the cloud.
            frame(1, turn(0));
            let full: Vec<FrameStats> = (0..FRAMES).map(|step| frame(1, turn(step))).collect();
            let mut stride = 1;
            let moving: Vec<FrameStats> = (0..FRAMES * 2)
                .map(|step| {
                    stride = pacer.stride(points, BUDGET_MS);
                    let stats = frame(stride, turn(step));
                    pacer.record(&stats);
                    stats
                })
                .collect();
            println!(
                "{name} {points:>10} points at {}x{}: full frame {}, readback {}; interactive frame {} at stride {stride}",
                SIZE.0,
                SIZE.1,
                summary(&full, |stats| stats.total_ms),
                summary(&full, |stats| stats.readback_ms),
                summary(&moving[FRAMES..], |stats| stats.total_ms),
            );
        }
    }
}
