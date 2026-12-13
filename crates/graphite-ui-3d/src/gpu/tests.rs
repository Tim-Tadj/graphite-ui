use super::*;
use crate::camera::{Camera, Projection, StandardView, turntable};
use crate::cloud::PointCloud;
use crate::glyph::GlyphSet;
use crate::lines::CHUNK_SEGMENTS;
use crate::lines::{Dashes, LineSet, LineStyle, LineUnit, Polyline};
use crate::plan::DrawList;
use crate::render::{Cancel, RenderRequest, Renderer};
use crate::render::{EyeDome, RenderSettings};
use crate::scene::Shading;
use crate::scene::{Aabb, ColorBy, Layer, LayerId, Mesh, MeshStyle, PointStyle, Ramp, Scene};
use crate::section::{Keep, Section};
use crate::selection::SelectionSet;
use crate::software::SoftwareRenderer;
use crate::solid::{Cap, CapStyle, Hatch, Solid, SolidStyle};
use glam::{DVec2, DVec3, Vec2};
use graphite_ui_view::{Cause, CpuReason, Degraded, RenderBackend};
use std::sync::Arc;

const SIZE: u32 = 200;
/// A channel further off than this counts the pixel as different.
const CHANNEL: u8 = 8;
/// The share of pixels that may differ: edges where the GPU's arithmetic
/// rounds a projected coordinate the other way.
const PIXELS: f32 = 0.005;

/// Terrain points with a raised terrace, for eye-dome shade, beside a
/// lit height-grid surface and a flat-shaded slab, over a grid, with
/// coloured axes and a box that runs behind the eye, all far from the
/// world origin.
fn scene(far: DVec3) -> Scene {
    let terrain: Vec<DVec3> = (0..120)
        .flat_map(|x| (0..120).map(move |y| (x as f64 * 0.05 - 6., y as f64 * 0.1 - 6.)))
        .map(|(x, y)| {
            let z = (x * 0.8).sin() * (y * 0.6).cos() + f64::from(u8::from(x > -3.5));
            far + DVec3::new(x, y, z)
        })
        .collect();
    let heights: Vec<f32> = (0..40 * 40)
        .map(|at| {
            let (x, y) = ((at % 40) as f32 * 0.15, (at / 40) as f32 * 0.3);
            (x * 1.3).sin() * (y * 0.7).cos() * 0.8
        })
        .collect();
    let surface = Mesh::grid(
        far + DVec3::new(0.2, -6., -0.5),
        DVec2::new(0.15, 0.3),
        [40, 40],
        &heights,
    );
    // Over one chunk, so its draws split and its picks map back.
    let sheet: Vec<DVec3> = (0..300 * 240)
        .map(|at| {
            (
                f64::from(at % 300) / 60. - 6.,
                f64::from(at / 300) / 60. + 2.,
            )
        })
        .map(|(x, y)| far + DVec3::new(x, y, (x * 2.).sin() * 0.3 - 0.8))
        .collect();
    let slab = Mesh::from_world(
        &[(-6., -6.), (6., -6.), (6., -5.), (-6., -5.)].map(|(x, y)| far + DVec3::new(x, y, 2.)),
        vec![[0, 1, 2], [0, 2, 3]],
    );
    // Crosses the slab above it, so two see-through layers blend.
    let veil = Mesh::from_world(
        &[(-4., -7.), (-3., -7.), (-3., 3.), (-4., 3.)].map(|(x, y)| far + DVec3::new(x, y, 2.5)),
        vec![[0, 1, 2], [0, 2, 3]],
    );
    let height = ColorBy::Height {
        ramp: Ramp::Viridis,
        range: None,
    };
    let ink = LineStyle::new([40, 40, 40], 1.);
    let axes = LineSet::axes(
        far + DVec3::new(-6., -6., 2.5),
        5.,
        [[200, 40, 40], [40, 160, 40], [40, 40, 200]],
    );
    let reaching = LineSet::bounding_box(Aabb {
        min: far + DVec3::new(-3., -3., -1.),
        max: far + DVec3::new(3., 3., 60.),
    });
    // CAD line work: a dashed spline with an arrow, an arc in world
    // widths and dashes with arrows at both ends, and a ring of two
    // chunks.
    let dashed = LineSet::from_polylines([Polyline::spline(
        &[(-5., 5.), (-2., 3.), (1., 5.5), (5., 3.)].map(|(x, y)| far + DVec3::new(x, y, 2.2)),
        0.01,
    )
    .id(41)]);
    let dashed_style = LineStyle::new([200, 90, 30], 3.)
        .dashes(Dashes::new(&[8., 4., 2., 4.], LineUnit::Pixels))
        .arrows(false, true);
    let world = LineSet::from_polylines([Polyline::arc(
        far + DVec3::new(0., 0., 1.8),
        far + DVec3::new(4., 0., 1.8),
        DVec3::Z,
        2.4,
        0.01,
    )]);
    let mut world_style = LineStyle::new([30, 140, 90], 0.12)
        .unit(LineUnit::World)
        .dashes(Dashes::new(&[0.7, 0.3], LineUnit::World))
        .arrows(true, true);
    world_style.arrows.length = 0.6;
    let ring = Polyline::new(
        (0..CHUNK_SEGMENTS + 500)
            .map(|at| {
                let turn = at as f64 / (CHUNK_SEGMENTS + 500) as f64 * std::f64::consts::TAU;
                far + DVec3::new(turn.cos() * 5.5, turn.sin() * 5.5, 3.)
            })
            .collect::<Vec<_>>(),
    )
    .closed();
    let dense = LineSet::from_polylines([ring.id(9)]);
    let mut scene = Scene::new()
        .with(Layer::points(
            "terrain",
            PointCloud::from_world(&terrain),
            PointStyle {
                color: height.clone(),
                size: 3.,
            },
        ))
        .with(Layer::mesh(
            "surface",
            surface,
            MeshStyle::new(height, Shading::Smooth),
        ))
        .with(Layer::points(
            "sheet",
            PointCloud::from_world(&sheet),
            PointStyle {
                color: ColorBy::Height {
                    ramp: Ramp::custom([(0., [20, 60, 160]), (1., [240, 200, 40])]),
                    range: None,
                },
                size: 2.,
            },
        ))
        .with(
            Layer::mesh(
                "slab",
                slab,
                MeshStyle::new(ColorBy::Uniform([180, 120, 60]), Shading::Flat),
            )
            .opacity(0.6),
        )
        .with(
            Layer::mesh(
                "veil",
                veil,
                MeshStyle::new(ColorBy::Uniform([40, 110, 200]), Shading::Flat),
            )
            .opacity(0.4),
        )
        .with(
            Layer::lines(
                "grid",
                LineSet::grid(far + DVec3::new(0., 0., -1.5), 7., 1.),
                ink,
            )
            .reference(),
        )
        .with(Layer::lines("axes", axes, LineStyle { width: 2., ..ink }))
        .with(Layer::lines("box", reaching, LineStyle::new([90, 30, 120], 3.)).reference())
        .with(Layer::lines("dashed", dashed, dashed_style))
        .with(Layer::lines("world", world, world_style))
        .with(Layer::lines(
            "dense",
            dense,
            LineStyle::new([20, 120, 160], 2.),
        ));
    // A plane through the surface and a box keeping its outside, which
    // opens a hole in the terrain.
    scene.set_sections([
        Section::plane(far + DVec3::new(4.5, 0., 0.), -DVec3::X),
        Section::Box {
            center: far + DVec3::new(-4.5, -4.5, 0.),
            half: DVec3::new(1., 1., 5.),
            rotation: glam::DQuat::from_rotation_z(0.4),
            keep: Keep::Outside,
        },
    ]);
    // A hollow block cut by both sections, its caps holed and hatched.
    let shell = crate::solid::tests::shell(far + DVec3::new(1.5, -5.5, -1.), 4.);
    let style = SolidStyle::new(
        MeshStyle::new(ColorBy::Uniform([150, 150, 160]), Shading::Flat),
        CapStyle::new([200, 70, 60]).hatch(Hatch {
            color: [90, 20, 20],
            spacing: 0.3,
            angle: 0.7,
            width: 1.,
        }),
    );
    scene.push(Layer::solid(
        "shell",
        Solid::new(shell).expect("closed"),
        style,
    ));
    for cap in crate::solid::wanted(&scene, &|_| Vec::new()) {
        for layer in Cap::build(cap).layers {
            scene.push(layer);
        }
    }
    // Selected sheet points, surface triangles, a dashed stretch and the
    // whole axes, tinted and outlined.
    let mut selection = SelectionSet::new();
    selection.insert(LayerId(3), 20_000..40_000);
    selection.insert(LayerId(2), 0..600);
    selection.insert(LayerId(8), 0..40);
    selection.insert_layer(LayerId(6));
    scene.set_selection(selection);
    scene
}

/// Draws `scene` on both renderers and checks that the frames, the ids
/// in a region and the picks at `probes` agree.
fn agree(
    gpu: &mut WgpuRenderer,
    cpu: &mut SoftwareRenderer,
    list: Arc<DrawList>,
    probes: &[Vec2],
    case: &str,
) {
    let centre = SIZE as f32 / 2.;
    let settings = RenderSettings::new([240, 242, 245], Some(EyeDome::default()));
    let request = RenderRequest {
        pointer: Some(Vec2::splat(centre)),
        ..RenderRequest::new(list, settings)
    };
    let reference = cpu.render(&request, &Cancel::default()).expect("cpu frame");
    let drawn = gpu.render(&request, &Cancel::default()).expect("gpu frame");
    on_gpu(gpu, case);
    let pixels = reference.bgra.chunks(4).zip(drawn.bgra.chunks(4));
    let differ = |(a, b): (&[u8], &[u8])| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > CHANNEL);
    let share = pixels.filter(|pair| differ(*pair)).count() as f32 / (SIZE * SIZE) as f32;
    assert!(
        share < PIXELS,
        "{case}: {:.2}% of pixels differ",
        share * 100.
    );
    assert_eq!(drawn.stats.drawn, reference.stats.drawn, "{case}");
    let ids = [&reference, &drawn].map(|f| f.picks.ids([50, 60], [40, 30]));
    let same = ids[0].iter().flatten().zip(ids[1].iter().flatten());
    let differ = same.filter(|(a, b)| a != b).count();
    assert!(differ < 12, "{case}: {differ} region ids differ");
    let inside =
        |at: &&Vec2| at.cmpge(Vec2::ZERO).all() && at.cmplt(Vec2::splat(SIZE as f32)).all();
    for at in probes.iter().filter(inside) {
        let (x, y) = (at.x as i32, at.y as i32);
        let hits = [&reference, &drawn].map(|frame| frame.picks.pick(x, y, 2));
        let [Some(expected), Some(hit)] = hits else {
            panic!("{case} at {at}: {hits:?}");
        };
        assert_eq!(
            (hit.item, hit.index),
            (expected.item, expected.index),
            "{case} at {at}"
        );
        let off = (hit.depth - expected.depth).abs() / expected.depth.max(1.);
        assert!(off < 1e-3, "{case} at {at}: {hits:?}");
    }
}

/// Both projections, from two sides, fitted to `scene`.
fn cameras(scene: &Scene) -> Vec<(String, Camera)> {
    let size = DVec2::splat(f64::from(SIZE));
    let bounds = scene.bounds();
    let views = [StandardView::Isometric.angles(), (0.6, 0.5)];
    [Projection::Perspective, Projection::Orthographic]
        .into_iter()
        .flat_map(|projection| views.map(move |view| (projection, view)))
        .map(|(projection, (heading, elevation))| {
            let mut camera = Camera {
                projection,
                ..Camera::default()
            };
            camera.set_axes(turntable(heading, elevation));
            camera.fit(bounds.center(), bounds.radius() * 0.6, size);
            (format!("{projection:?} {heading}"), camera)
        })
        .collect()
}

fn renderers() -> Option<(WgpuRenderer, SoftwareRenderer)> {
    // SAFETY: nextest runs each test alone in its process, on one thread so far.
    match unsafe { graphite_ui_view::vulkan_first(WgpuRenderer::new, Result::is_ok) } {
        Ok(gpu) => {
            on_gpu(&gpu, "opened");
            Some((gpu, SoftwareRenderer::with_threads(2)))
        }
        // A GPU that is there but cannot build the viewport is a failure,
        // not a reason to skip.
        Err(reason @ (CpuReason::DeviceFailed | CpuReason::OutOfMemory)) => {
            panic!("{}", reason.describe())
        }
        Err(reason) => {
            let required = std::env::var_os("GRAPHITE_REQUIRE_GPU").is_some_and(|v| v == "1");
            assert!(!required, "GRAPHITE_REQUIRE_GPU=1: {}", reason.describe());
            println!("GPU skipped: {}", reason.describe());
            None
        }
    }
}

/// A device lost mid-test hands frames to the CPU, which would then be
/// compared with itself.
fn on_gpu(gpu: &WgpuRenderer, case: &str) {
    let backend = gpu.backend();
    assert!(
        matches!(backend, RenderBackend::Gpu { .. }),
        "{case}: drawn by {backend:?}, not the GPU"
    );
}

/// Runs in every suite, in the `gpu` test group; it skips without an adapter.
#[test]
fn the_gpu_draws_what_the_cpu_draws() {
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    let size = DVec2::splat(f64::from(SIZE));
    for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
        let scene = Arc::new(scene(far));
        for (view, camera) in cameras(&scene) {
            let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
            // The axis, the surface and the sheet are read on demand.
            let on_sheet = DVec3::new(-3.5, 4., (-7_f64).sin() * 0.3 - 0.8);
            let probes: Vec<Vec2> = [
                DVec3::new(-3.5, -6., 2.5),
                DVec3::new(-3.5, -5.5, 2.),
                DVec3::new(3., -3., 0.),
                on_sheet,
            ]
            .into_iter()
            .filter_map(|offset| camera.project(far + offset, size))
            .map(|at| Vec2::new(at.x as f32, at.y as f32))
            .chain([Vec2::splat(SIZE as f32 / 2.)])
            .collect();
            agree(
                &mut gpu,
                &mut cpu,
                list,
                &probes,
                &format!("{view} far {far}"),
            );
        }
    }
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn both_renderers_antialias_and_light_as_asked() {
    use crate::render::{Antialias, CpuAntialias, Lighting, Supersample};
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    let corners = [[-1., -1.], [1., -0.6], [-0.3, 1.]].map(|[x, y]| glam::Vec3::new(x, y, 0.));
    let mesh = Mesh::new(corners.to_vec(), vec![[0, 1, 2]]);
    let style = MeshStyle::new(ColorBy::Uniform([200; 3]), Shading::Flat);
    let scene = Scene::new().with(Layer::mesh("triangle", mesh, style));
    let mut camera = Camera::default();
    camera.set_axes(turntable(0., std::f64::consts::FRAC_PI_2));
    camera.fit(DVec3::ZERO, 1.5, DVec2::splat(f64::from(SIZE)));
    let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
    // Facing the eye, the triangle keeps half its ambient and all its
    // headlight: 200 * 0.6.
    let lighting = Lighting {
        ambient: 0.2,
        headlight: 0.5,
    };
    for samples in [
        Supersample::Off,
        Supersample::X2,
        Supersample::X3,
        Supersample::X4,
    ] {
        let settings = RenderSettings {
            antialias: Antialias {
                samples,
                cpu: CpuAntialias::Always,
            },
            lighting,
            ..RenderSettings::new([255; 3], None)
        };
        let request = RenderRequest::new(list.clone(), settings);
        let frames = [&mut gpu as &mut dyn Renderer, &mut cpu].map(|renderer| {
            let frame = renderer.render(&request, &Cancel::default());
            (renderer.backend(), frame.expect("a frame"))
        });
        for (backend, frame) in &frames {
            let shades: std::collections::HashSet<u8> =
                frame.bgra.chunks(4).map(|pixel| pixel[0]).collect();
            let case = format!("{backend:?}, {samples:?}");
            assert!(shades.contains(&120), "{case}: {shades:?}");
            assert_eq!(shades.len() > 2, samples != Supersample::Off, "{case}");
            assert_eq!(frame.stats.samples, samples.side(), "{case}");
        }
        let [(_, drawn), (_, reference)] = &frames;
        let pixels = reference.bgra.chunks(4).zip(drawn.bgra.chunks(4));
        let differ =
            pixels.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > CHANNEL));
        let share = differ.count() as f32 / (SIZE * SIZE) as f32;
        assert!(
            share < PIXELS,
            "{samples:?}: {:.2}% of pixels differ",
            share * 100.
        );
    }
    on_gpu(&gpu, "antialiased");
}

/// A swirl of glyphs on a tilted lattice, with a value for a ramp.
fn swirl(far: DVec3) -> GlyphSet {
    let (mut at, mut vectors, mut values) = (Vec::new(), Vec::new(), Vec::new());
    for x in -6..=6 {
        for y in -6..=6 {
            let (fx, fy) = (f64::from(x), f64::from(y));
            at.push(far + DVec3::new(fx, fy, fx * 0.2 + fy * 0.1));
            let turn = glam::Vec3::new(-fy as f32, fx as f32, 0.6) * 0.15;
            vectors.push(turn);
            values.push((x * y) as f32);
        }
    }
    GlyphSet::from_world(&at, vectors).with_scalar("value", values)
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn glyphs_draw_alike_on_both_renderers() {
    use crate::glyph::{GlyphShape, GlyphStyle};
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    let size = DVec2::splat(f64::from(SIZE));
    let field = ColorBy::Attribute {
        name: "value".into(),
        ramp: Ramp::Turbo,
        range: None,
    };
    let magnitude = ColorBy::Magnitude {
        ramp: Ramp::Viridis,
        range: None,
    };
    let height = ColorBy::Height {
        ramp: Ramp::Terrain,
        range: None,
    };
    // Shape, colour, size and unit, spacing: thinned when non-zero.
    let rows = [
        (
            GlyphShape::Arrow,
            magnitude.clone(),
            (12., LineUnit::Pixels),
            0.,
        ),
        (
            GlyphShape::Arrow,
            field.clone(),
            (0.35, LineUnit::World),
            30.,
        ),
        (GlyphShape::Cone, height.clone(), (0.4, LineUnit::World), 0.),
        (
            GlyphShape::Cone,
            magnitude.clone(),
            (14., LineUnit::Pixels),
            30.,
        ),
        (
            GlyphShape::LineArrow,
            ColorBy::Uniform([30, 60, 200]),
            (10., LineUnit::Pixels),
            0.,
        ),
        (GlyphShape::LineArrow, field, (0.3, LineUnit::World), 30.),
        (GlyphShape::Sphere, magnitude, (0.5, LineUnit::World), 0.),
        (GlyphShape::Sphere, height, (12., LineUnit::Pixels), 30.),
    ];
    for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
        let glyphs = swirl(far);
        for (shape, color, (width, unit), spacing) in rows.clone() {
            let length = if unit == LineUnit::World { 1. } else { 20. };
            let style = GlyphStyle::new(shape, color)
                .size(width, unit)
                .length(length * 1.2, 0., length)
                .spacing(spacing);
            let mut scene = Scene::new().with(Layer::glyphs("swirl", glyphs.clone(), style));
            scene.set_sections([Section::plane(far + DVec3::new(4.5, 0., 0.), -DVec3::X)]);
            for (view, camera) in cameras(&scene) {
                let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                let planned = list.stats.glyphs.planned;
                let case = format!("{shape:?} {unit:?} {spacing} {view} far {far}");
                assert_eq!(planned < glyphs.len(), spacing > 0., "{case}: {planned}");
                let probes: Vec<Vec2> = [DVec3::new(-2., 1., -0.3), DVec3::new(1., -3., -0.1)]
                    .into_iter()
                    .filter_map(|offset| camera.project(far + offset, size))
                    .map(|at| Vec2::new(at.x as f32, at.y as f32))
                    .collect();
                let probes = if spacing > 0. { Vec::new() } else { probes };
                agree(&mut gpu, &mut cpu, list, &probes, &case);
            }
        }
    }
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn surfaces_draw_alike_on_both_renderers() {
    use crate::scene::{CHUNK_TRIANGLES, Edges, Instance, Shading};
    use glam::DAffine3;
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    let size = DVec2::splat(f64::from(SIZE));
    let side = 200;
    let heights: Vec<f32> = (0..side * side)
        .map(|at| ((at % side) as f32 * 0.11).sin() * ((at / side) as f32 * 0.07).cos())
        .collect();
    let height = ColorBy::Height {
        ramp: Ramp::Terrain,
        range: None,
    };
    let gray = ColorBy::Uniform([170, 170, 180]);
    // Shading, edges, instances and whether the block is split at its
    // creases.
    let rows = [
        (Shading::Flat, Edges::None, 0, false),
        (Shading::Smooth, Edges::Feature, 0, true),
        (Shading::Smooth, Edges::Boundary, 3, false),
        (Shading::Unlit, Edges::All, 0, false),
        (Shading::Flat, Edges::Feature, 3, true),
    ];
    for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
        let terrain = Mesh::grid(far, DVec2::splat(0.05), [side, side], &heights);
        assert!(terrain.len() > CHUNK_TRIANGLES && terrain.chunk_count() == 2);
        for (shading, edges, copies, creased) in rows {
            let block = crate::scene::tests::block().with_origin(far + DVec3::new(4., 4., 1.));
            let block = if creased {
                block.with_crease(0.5)
            } else {
                block
            };
            let style = MeshStyle::new(gray.clone(), shading).edges(edges, [30, 30, 90], 1.5);
            let mut solid = Layer::mesh("block", block, style);
            if copies > 0 {
                // Turned about the block's own axis, and spread along X.
                let centre = far + DVec3::new(4.5, 4.5, 1.5);
                let copy = |at: usize| {
                    let shift = DVec3::new(at as f64 * 1.6 - 2., 0., 0.);
                    let place = DAffine3::from_translation(centre + shift)
                        * DAffine3::from_rotation_z(at as f64 * 0.4)
                        * DAffine3::from_translation(-centre);
                    Instance::new(place, at as u64)
                };
                solid = solid.instances((0..copies).map(copy).collect::<Vec<_>>());
            }
            // A wireframe of the terrain would be all lines at this size.
            let ground = if edges == Edges::All {
                Edges::Boundary
            } else {
                edges
            };
            let mesh = MeshStyle::new(height.clone(), shading).edges(ground, [20, 20, 20], 1.);
            let scene = Scene::new()
                .with(Layer::mesh("terrain", terrain.clone(), mesh))
                .with(solid);
            for (view, camera) in cameras(&scene) {
                let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                let case = format!("{shading:?} {edges:?} {copies} {creased} {view} far {far}");
                let on_ground = f64::from(heights[60 + 120 * side]);
                let probes: Vec<Vec2> = [DVec3::new(3., 6., on_ground), DVec3::new(4.1, 4.5, 2.)]
                    .into_iter()
                    .filter_map(|offset| camera.project(far + offset, size))
                    .map(|at| Vec2::new(at.x as f32, at.y as f32))
                    .collect();
                agree(&mut gpu, &mut cpu, list, &probes, &case);
            }
        }
    }
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn dynamic_layers_rewrite_their_buffers_in_place() {
    let Some((mut gpu, _)) = renderers() else {
        return;
    };
    let settings = RenderSettings::new([255; 3], None);
    let mut kept = Vec::new();
    // Points a side each frame, and whether the slots' buffers are the
    // last frame's.
    for (frame, (points, same)) in [(70, false), (70, true), (70, true), (80, false)]
        .into_iter()
        .enumerate()
    {
        let cloud = crate::plan::tests::lattice(points, DVec3::splat(frame as f64));
        let layer = Layer::points("live", cloud, PointStyle::default()).dynamic(true);
        let scene = Scene::new().with(layer);
        let camera = cameras(&scene).remove(0).1;
        let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
        let request = RenderRequest::new(list, settings);
        gpu.render(&request, &Cancel::default()).expect("gpu frame");
        on_gpu(&gpu, &format!("frame {frame}"));
        let buffers = slot_buffers();
        assert!(!buffers.is_empty(), "frame {frame}");
        assert_eq!(buffers == kept, same, "frame {frame}");
        kept = buffers;
    }
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn textures_terrain_and_levels_draw_alike_on_both_renderers() {
    use crate::scene::Shading;
    use crate::terrain::{HeightGrid, HeightStyle};
    use crate::texture::{Drape, Texture, TextureSlot};
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    let side = 300;
    let heights: Vec<f32> = (0..side * side)
        .map(|at| ((at % side) as f32 * 0.05).sin() * ((at / side) as f32 * 0.04).cos() * 2.)
        .collect();
    let checker: Vec<[u8; 4]> = (0..64 * 64)
        .map(|i| match (i % 64 / 8 + i / 64 / 8) % 2 {
            0 => [230, 80, 40, 255],
            _ => [40, 90, 200, 160],
        })
        .collect();
    let tiles = TextureSlot::new(Texture::rgba(64, 64, checker))
        .place(glam::Vec2::splat(3.), glam::Vec2::ZERO);
    let field: Vec<f32> = (0..32 * 32).map(|i| ((i % 32) * (i / 32)) as f32).collect();
    let values = TextureSlot::new(Texture::float(32, 32, field))
        .ramp(Ramp::Viridis, None)
        .opacity(0.7);
    let height = ColorBy::Height {
        ramp: Ramp::Terrain,
        range: None,
    };
    // Colour, a drape of values over the terrain, exaggeration, and a
    // block drawn at its coarser level.
    let rows = [
        (ColorBy::Texture([tiles.clone()].into()), false, 1., false),
        (height.clone(), true, 2., true),
        (
            ColorBy::Texture([tiles, values.clone()].into()),
            true,
            1.,
            true,
        ),
    ];
    for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
        let grid = HeightGrid::new(far, DVec2::splat(0.05), [side, side], heights.clone());
        grid.prepare();
        for (color, draped, lift, coarse) in rows.clone() {
            let style = HeightStyle::new(color.clone()).exaggeration(lift);
            let block = crate::scene::tests::block().with_origin(far + DVec3::new(6., 6., 3.));
            let block = if coarse {
                let fine = Mesh::grid(far, DVec2::splat(1.), [3, 3], &[0.; 9]);
                block.clone().with_lods([(fine, 1e-6)])
            } else {
                block
            };
            let mut scene = Scene::new()
                .with(Layer::height_grid("terrain", grid.clone(), style))
                .with(Layer::mesh(
                    "block",
                    block,
                    MeshStyle::new(color, Shading::Flat),
                ));
            if draped {
                let ids = [LayerId(0), LayerId(1)];
                let span = DVec2::splat(15.);
                scene.set_drapes([Drape::over(
                    values.clone(),
                    far.truncate(),
                    far.truncate() + span,
                    ids,
                )]);
            }
            let mut coarsest = 0;
            for (view, camera) in cameras(&scene) {
                let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                let levels = list.items.iter().filter_map(|i| i.node).map(|n| n.0 >> 32);
                coarsest = coarsest.max(levels.max().unwrap_or(0));
                let block = list.items.iter().filter(|item| item.layer == 1);
                assert!(
                    block.clone().all(|item| (item.lod > 0) == coarse),
                    "the block's level"
                );
                let case = format!("{draped} {lift} {coarse} {view} far {far}");
                // Exaggerated about world zero, not the grid's origin.
                let ground = (far.z + f64::from(heights[150 + 150 * side])) * lift;
                let size = DVec2::splat(f64::from(SIZE));
                let probes: Vec<Vec2> = camera
                    .project(DVec3::new(far.x + 7.5, far.y + 7.5, ground), size)
                    .map(|at| Vec2::new(at.x as f32, at.y as f32))
                    .into_iter()
                    .collect();
                agree(&mut gpu, &mut cpu, list, &probes, &case);
            }
            assert!(coarsest > 0, "terrain tiles coarsen");
        }
    }
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn streamed_nodes_draw_alike_on_both_renderers() {
    use crate::plan::{NodeKey, NodeLookup, Planner};
    use crate::source::{GeometrySource, MemorySource, NodeId, Refine, SourceNode};
    use graphite_ui_view::{Budgets, Capabilities, PlanMode};
    /// Every node of `source` loaded and listed, as a cache would hold them.
    struct Loaded(MemorySource, Vec<(NodeId, Vec<SourceNode>)>);
    impl NodeLookup for Loaded {
        fn node(&self, key: &NodeKey) -> Option<crate::source::Geometry> {
            self.0.geometry(key.node)
        }
        fn children(&self, key: &NodeKey) -> Option<Arc<[SourceNode]>> {
            let (_, children) = self.1.iter().find(|(id, _)| *id == key.node)?;
            Some(children.as_slice().into())
        }
    }
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
        let base = scene(far);
        let geometry = |name: &str| {
            let at = base.find(name).expect(name);
            base.layers()[at].geometry().expect("in memory")
        };
        // A surface at the root, refined by adding points and lines.
        let mut source = MemorySource::new(geometry("surface"));
        let mut root = source.root();
        (root.error, root.refine) = (1e3, Refine::Add);
        source.set_root(root);
        let children: Vec<SourceNode> = ["terrain", "axes"]
            .map(|at| source.add(NodeId(0), 0., Refine::Add, geometry(at)))
            .map(|id| SourceNode { id, ..root })
            .to_vec();
        let scene = Scene::new().with(Layer::source(
            "tree",
            Arc::new(source.clone()),
            Default::default(),
        ));
        let tree = Loaded(source, vec![(NodeId(0), children)]);
        for (view, camera) in cameras(&scene) {
            let budgets = Budgets {
                draw_units: f64::INFINITY,
                upload_bytes: usize::MAX,
                loads: 8,
            };
            let plan = crate::plan::PlanView::new(camera, SIZE, SIZE, 1.);
            let caps = Capabilities::default();
            let list =
                Planner::default().plan(&scene, plan, &budgets, &caps, PlanMode::Rested, &tree);
            let nodes: std::collections::BTreeSet<_> =
                list.items.iter().filter_map(|i| i.node).collect();
            assert_eq!(nodes.len(), 3, "{view}: every node is drawn");
            let centre = [Vec2::splat(SIZE as f32 / 2.)];
            agree(
                &mut gpu,
                &mut cpu,
                Arc::new(list),
                &centre,
                &format!("{view} far {far}"),
            );
        }
    }
}

/// A ball of distances in a 40-point cube with a no-data notch for each
/// of `types`, beside a slab that ends the march.
fn volume_scene(far: DVec3, style: crate::volume::VolumeStyle, types: &[&str]) -> Scene {
    use crate::volume::{Volume, VolumeData};
    let n = 40;
    let values: Vec<Option<f32>> = (0..n * n * n)
        .map(|i| {
            let p = glam::Vec3::new((i % n) as f32, (i / n % n) as f32, (i / n / n) as f32);
            (p.x <= 30. || p.y <= 30.).then(|| p.distance(glam::Vec3::splat(19.5)))
        })
        .collect();
    let slab = Mesh::grid(
        far + DVec3::new(2., -2., 6.),
        DVec2::splat(0.5),
        [12, 12],
        &[0.; 144],
    );
    let mut scene = Scene::new().with(Layer::mesh("slab", slab, MeshStyle::default()));
    // Each in its own type, with its own no-data value, each further one
    // overlapping the one before on screen.
    for (at, kind) in types.iter().enumerate() {
        let (data, no_data) = match *kind {
            "u8" => (
                VolumeData::U8(
                    values
                        .iter()
                        .map(|v| v.map_or(255, |v| (v * 7.) as u8))
                        .collect(),
                ),
                255.,
            ),
            "u16" => (
                VolumeData::U16(
                    values
                        .iter()
                        .map(|v| v.map_or(9, |v| (v * 1e3) as u16 + 10))
                        .collect(),
                ),
                9.,
            ),
            _ => (
                VolumeData::F32(values.iter().map(|v| v.unwrap_or(-1.)).collect()),
                -1.,
            ),
        };
        let shift = DVec3::new(3., 2., -4.) * at as f64;
        let volume = Volume::new([n; 3], glam::Vec3::splat(0.25), data)
            .with_origin(far + shift)
            .with_no_data(no_data);
        scene = scene.with(Layer::volume(kind, volume, style.clone()));
    }
    scene
}

#[test]
#[ignore = "needs a hardware GPU adapter; run with --ignored"]
fn volumes_draw_alike_on_both_renderers() {
    use crate::volume::{Slice, TransferFunction, VolumeStyle};
    let Some((mut gpu, mut cpu)) = renderers() else {
        return;
    };
    let size = DVec2::splat(f64::from(SIZE));
    let marched = TransferFunction::new(Ramp::Turbo, [(0., 0.9), (0.3, 0.4), (0.45, 0.)]);
    for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
        let slices = vec![
            Slice::axis(2, far.z + 4.),
            Slice::new(far + DVec3::splat(5.), DVec3::new(1., 1., 0.3)),
        ];
        let rows = [
            (
                "slices",
                VolumeStyle::Slices {
                    slices,
                    ramp: Ramp::Viridis,
                    range: None,
                },
            ),
            ("march", VolumeStyle::RayMarch(marched.clone())),
        ];
        // A fifth march is past the shading pass's bindings.
        let style = VolumeStyle::RayMarch(marched.clone());
        let five = volume_scene(far, style, &["u8"; 5]);
        let list = crate::plan::rested(&five, cameras(&five)[0].1, (SIZE, SIZE));
        let settings = RenderSettings::new([240, 242, 245], None);
        let frame = gpu.render(&RenderRequest::new(list, settings), &Cancel::default());
        let quality = frame.expect("gpu frame").quality;
        on_gpu(&gpu, "five marches");
        let reduced = (quality.0.iter())
            .filter(|d| d.what == Degraded::Reduced && d.cause == Cause::GpuLimit);
        assert_eq!(reduced.count(), 1, "far {far}");
        // Several volumes are marched together; their slices would meet.
        let types: [&[&str]; 4] = [&["f32"], &["u8"], &["u16"], &["u16", "f32", "u8"]];
        let cases = rows.iter().flat_map(|row| types.map(|t| (row, t)));
        for ((name, style), types) in
            cases.filter(|((name, _), t)| *name == "march" || t.len() == 1)
        {
            let scene = volume_scene(far, style.clone(), types);
            for (view, camera) in cameras(&scene) {
                let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                let probe = camera.project(far + DVec3::new(5., 3., 4.), size);
                let probes: Vec<Vec2> = probe
                    .filter(|_| *name == "slices")
                    .map(|at| Vec2::new(at.x as f32, at.y as f32))
                    .into_iter()
                    .collect();
                agree(
                    &mut gpu,
                    &mut cpu,
                    list,
                    &probes,
                    &format!("{name} {types:?} {view} far {far}"),
                );
            }
        }
    }
}
