//! Prints frame times for large clouds. Run it optimised:
//! `cargo test --release -p graphite-ui-3d --test timings -- --ignored --nocapture`
use graphite_ui_3d::glam::{Vec2, Vec3};
use graphite_ui_3d::{
    Camera, Cancel, EyeDome, Layer, Pacer, PointCloud, PointColor, PointStyle, Ramp, RenderRequest,
    RenderSettings, Renderer, Scene, SoftwareRenderer,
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

#[test]
#[ignore = "a measurement, not a check"]
fn frame_times() {
    for points in [1_000_000, 10_000_000] {
        let color = PointColor::Height {
            ramp: Ramp::Viridis,
            range: None,
        };
        let style = PointStyle { color, size: 2. };
        let scene = Arc::new(Scene::new().with(Layer::points("scan", terrain(points), style)));
        let mut camera = Camera::default();
        camera.fit(scene.bounds(), Vec2::new(SIZE.0 as f32, SIZE.1 as f32));
        let mut renderer = SoftwareRenderer::default();
        let mut pacer = Pacer::default();
        let mut frame = |stride: usize, yaw: f32| {
            let request = RenderRequest {
                scene: scene.clone(),
                camera: Camera { yaw, ..camera },
                width: SIZE.0,
                height: SIZE.1,
                scale: 1.,
                stride,
                settings: RenderSettings {
                    background: [247, 248, 250],
                    eye_dome: Some(EyeDome::default()),
                },
            };
            let frame = renderer.render(&request, &Cancel::default()).unwrap();
            renderer.recycle(frame.picks);
            frame.stats
        };
        // The fastest frame is the one other work on the machine disturbed least.
        let summary = |mut times: Vec<f32>| {
            times.sort_by(f32::total_cmp);
            format!("{:.1} ms (median {:.1})", times[0], times[times.len() / 2])
        };
        let turn = |step: usize| camera.yaw + step as f32 * 0.02;
        let full = summary(
            (0..FRAMES)
                .map(|step| frame(1, turn(step)).total_ms)
                .collect(),
        );
        let mut stride = 1;
        let moving: Vec<f32> = (0..FRAMES * 2)
            .map(|step| {
                stride = pacer.stride(points, BUDGET_MS);
                let stats = frame(stride, turn(step));
                pacer.record(&stats);
                stats.total_ms
            })
            .collect();
        let interactive = summary(moving[FRAMES..].to_vec());
        println!(
            "{points:>10} points at {}x{}: full frame {full},              interactive frame {interactive} at stride {stride}",
            SIZE.0, SIZE.1
        );
    }
}
