//! A point-cloud inspector around a generated scan: terrain, a building and
//! trees, at UTM-sized coordinates inside a surface of the surroundings with
//! a hole where the scan is. `GRAPHITE_3D_POINTS=10000000` sizes the cloud, `GRAPHITE_UI_DARK=1`
//! starts in the dark theme, `GRAPHITE_3D_COLOR=height` in that colour mode,
//! and `GRAPHITE_3D_ORBIT=300` turns the camera that many steps, one per
//! frame, then reports. `GRAPHITE_3D_SECTION=1` starts with the building
//! cut open by a section box and the section tool in charge. `GRAPHITE_3D_GLYPHS=1` adds wind arrows
//! over the site and `GRAPHITE_3D_VOLUME=1` a ray-marched exposure field. `GRAPHITE_3D_STREAM=1`
//! adds a streamed octree of 2.4 million nodes beside it. `GRAPHITE_UI_SIZE=1280x800` sizes the window and
//! `GRAPHITE_UI_BACKGROUND=1` opens it without taking the keyboard focus.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::prelude::*;
use graphite_ui::{Assets, PageBar, StatusBar, panel, switch, tag, workspace};
use graphite_ui_3d::glam::{DVec2, DVec3, Vec2, Vec3};
use graphite_ui_3d::{
    Aabb, Camera, CapStyle, ColorBy, Dashes, Element, EyeDome, GlyphSet, GlyphShape, GlyphStyle,
    Grid, Hatch, Keep, Layer, LayerPanel, LineSet, LineStyle, LineUnit, MeasureKind, MeasureTool,
    Measurement, Mesh, MeshStyle, Orbit, Pick, PointCloud, PointStyle, Polyline, Projection, Ramp,
    Rgb, Scene, Section, SectionTool, SelectTool, Shading, Solid, SolidStyle, SourceStyle,
    StandardView, TransferFunction, Viewport3d, ViewportEvent, ViewportPane, Volume, VolumeData,
    VolumeStyle, axis_colors, presets3d, rgb, turntable,
};
use octree::Octree;
use std::f32::consts::TAU;
use std::sync::Arc;

#[path = "sources/octree.rs"]
mod octree;
use std::f64::consts::FRAC_PI_2;

const DEFAULT_POINTS: usize = 3_000_000;
/// Where the site is: east and north in metres, as a UTM grid gives them.
const ORIGIN: DVec3 = DVec3::new(500_000., 6_400_000., 0.);
/// Grid points along each side of the surroundings surface.
const SURFACE_SIDE: usize = 181;
const SURFACE_COLOR: Rgb = [150, 144, 118];
const SITE: f32 = 60.;
const HOUSE: Vec3 = Vec3::new(13., 8., 6.5);
const RIDGE: f32 = 4.;
/// The half extent of the reference grid under the site.
const FLOOR: f32 = 90.;
const SIDE_PANEL: f32 = 264.;
const CALLOUT_DOT: f32 = 8.;
const ORBIT_STEP: f64 = 0.02;
const PRESETS: [&str; 4] = ["CAD", "Blender", "Map", "Game"];
const TOOLS: [&str; 6] = ["Navigate", "Distance", "Area", "Angle", "Box", "Section"];
/// [`TOOLS`] split over two rows, so each fits the side panel.
const TOOL_ROWS: [(&str, [usize; 3]); 2] = [("Tool", [0, 4, 5]), ("Measure", [1, 2, 3])];
/// The building as a closed model, hidden until the section tool cuts it.
const MODEL: &str = "Building model";
const LAYER_COLORS: [Rgb; 3] = [[150, 132, 96], [206, 96, 72], [72, 150, 88]];
const RAMPS: [(Ramp, &str); 4] = [
    (Ramp::Viridis, "Viridis"),
    (Ramp::Turbo, "Turbo"),
    (Ramp::Terrain, "Terrain"),
    (Ramp::Gray, "Gray"),
];
const VIEWS: [(StandardView, &str); 4] = [
    (StandardView::Top, "Top"),
    (StandardView::Front, "Front"),
    (StandardView::Right, "Right"),
    (StandardView::Isometric, "Iso"),
];

fn labels<T>(choices: &[(T, &'static str)]) -> Vec<&'static str> {
    choices.iter().map(|(_, label)| *label).collect()
}

fn segmented(id: &'static str, selected: Option<usize>, labels: &[&'static str]) -> Segmented {
    labels
        .iter()
        .fold(Segmented::new(id, id, selected), |control, label| {
            control.option(*label)
        })
}

struct Random(u64);

impl Random {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1_u64 << 24) as f32
    }
    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

fn lattice(x: i32, y: i32) -> f32 {
    let hash = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)) as u32;
    let hash = (hash ^ hash >> 13).wrapping_mul(1_274_126_177);
    (hash ^ hash >> 16) as f32 / u32::MAX as f32
}

/// Smooth value noise in `0..1`, summed over four octaves.
fn noise(at: Vec2) -> f32 {
    (0..4)
        .map(|octave| {
            let at = at * 2_f32.powi(octave);
            let (cell, part) = (at.floor(), at.fract_gl());
            let part = part * part * (Vec2::splat(3.) - 2. * part);
            let corner = |dx: i32, dy: i32| lattice(cell.x as i32 + dx, cell.y as i32 + dy);
            let low = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * part.x;
            let high = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * part.x;
            (low + (high - low) * part.y) * 0.5_f32.powi(octave + 1)
        })
        .sum()
}

/// Rolling ground, levelled around the building.
fn ground(at: Vec2) -> f32 {
    let outside = (at.abs() - Vec2::new(HOUSE.x, HOUSE.y))
        .max(Vec2::ZERO)
        .length();
    let blend = (outside / 14.).min(1.);
    (noise(at / 55.) * 22. - 9.) * blend * blend * (3. - 2. * blend)
}

struct Cloud {
    positions: Vec<Vec3>,
    colors: Vec<Rgb>,
    intensity: Vec<f32>,
}

impl Cloud {
    fn with_capacity(points: usize) -> Self {
        Self {
            positions: Vec::with_capacity(points),
            colors: Vec::with_capacity(points),
            intensity: Vec::with_capacity(points),
        }
    }
    fn push(&mut self, position: Vec3, color: Vec3, shade: f32, intensity: f32) {
        self.positions.push(position);
        self.colors.push(
            (color * shade)
                .to_array()
                .map(|channel| (channel.clamp(0., 1.) * 255.) as u8),
        );
        self.intensity.push(intensity);
    }
    fn finish(self) -> PointCloud {
        PointCloud::new(self.positions)
            .with_origin(ORIGIN)
            .with_colors(self.colors)
            .with_scalar("Intensity", self.intensity)
    }
}

/// Scan lines across the site, with a gravel path to the door.
fn terrain(points: usize, random: &mut Random) -> PointCloud {
    let mut cloud = Cloud::with_capacity(points);
    let side = (points as f32).sqrt().ceil() as usize;
    let step = 2. * SITE / side as f32;
    for index in 0..points {
        let jitter = Vec2::new(random.unit(), random.unit()) * step;
        let at = Vec2::new((index % side) as f32, (index / side) as f32) * step + jitter - SITE;
        let patch = noise(at / 9.);
        let on_path = at.x.abs() < 1.6 && at.y < -HOUSE.y;
        let (color, intensity) = if on_path {
            (Vec3::new(0.62, 0.6, 0.56), 0.75)
        } else {
            (
                Vec3::new(0.25, 0.42, 0.2).lerp(Vec3::new(0.5, 0.52, 0.27), patch),
                0.25 + 0.3 * patch,
            )
        };
        let shade = 0.8 + 0.4 * random.unit();
        cloud.push(
            at.extend(ground(at)),
            color,
            shade,
            intensity + 0.1 * random.unit(),
        );
    }
    cloud.finish()
}

/// Walls with rows of windows under a gabled roof.
fn building(points: usize, random: &mut Random) -> PointCloud {
    let mut cloud = Cloud::with_capacity(points);
    let slope = (HOUSE.y * HOUSE.y + RIDGE * RIDGE).sqrt();
    let (long_wall, end_wall, roof) = (HOUSE.x * HOUSE.z, HOUSE.y * HOUSE.z, HOUSE.x * slope);
    let total = 4. * (long_wall + end_wall + roof);
    for _ in 0..points {
        let pick = random.unit() * total;
        let (u, v) = (random.between(-1., 1.), random.unit());
        let sign = if random.unit() < 0.5 { -1. } else { 1. };
        let noise = Vec3::new(random.unit(), random.unit(), random.unit()) * 0.03;
        let window = |along: f32, up: f32| {
            (along * 0.5).rem_euclid(1.) > 0.45 && (up / 3.2).rem_euclid(1.) > 0.35 && up < 6.
        };
        let wall = |along: f32, up: f32| {
            if window(along, up) {
                (Vec3::new(0.2, 0.27, 0.36), 0.1)
            } else {
                (Vec3::new(0.86, 0.82, 0.72), 0.85)
            }
        };
        let (position, (color, intensity)) = if pick < 4. * long_wall {
            let position = Vec3::new(u * HOUSE.x, sign * HOUSE.y, v * HOUSE.z);
            (position, wall(position.x, position.z))
        } else if pick < 4. * (long_wall + end_wall) {
            let gable = v * (HOUSE.z + RIDGE * (1. - u.abs()));
            let position = Vec3::new(sign * HOUSE.x, u * HOUSE.y, gable);
            (position, wall(position.y + 0.5, position.z))
        } else {
            let position = Vec3::new(u * HOUSE.x, sign * v * HOUSE.y, HOUSE.z + RIDGE * (1. - v));
            let tile = 0.85 + 0.15 * (position.y * 6.).sin();
            (position, (Vec3::new(0.62, 0.27, 0.2) * tile, 0.5))
        };
        cloud.push(
            position + noise,
            color,
            0.9 + 0.2 * random.unit(),
            intensity,
        );
    }
    cloud.finish()
}

/// Trunks under ellipsoid crowns, scattered around the building.
fn vegetation(points: usize, random: &mut Random) -> PointCloud {
    let mut cloud = Cloud::with_capacity(points);
    let trees: Vec<(Vec2, f32, f32)> = (0..22)
        .map(|_| {
            let (angle, reach) = (random.unit() * TAU, random.between(24., SITE - 6.));
            let at = Vec2::from_angle(angle) * reach;
            (at, random.between(5., 11.), random.between(2.5, 4.5))
        })
        .collect();
    for index in 0..points {
        let (at, height, crown) = trees[index % trees.len()];
        let base = at.extend(ground(at));
        if random.unit() < 0.06 {
            let around = Vec2::from_angle(random.unit() * TAU) * 0.25;
            let position = base + around.extend(random.unit() * height * 0.6);
            cloud.push(
                position,
                Vec3::new(0.35, 0.26, 0.18),
                0.8 + 0.3 * random.unit(),
                0.4,
            );
            continue;
        }
        let direction = Vec3::new(
            random.between(-1., 1.),
            random.between(-1., 1.),
            random.between(-1., 1.),
        );
        let shell = direction.normalize_or_zero() * random.unit().powf(0.3);
        let position = base + Vec3::Z * height + shell * Vec3::new(crown, crown, crown * 1.3);
        let depth = 0.55 + 0.45 * (shell.z * 0.5 + 0.5);
        cloud.push(
            position,
            Vec3::new(0.16, 0.4, 0.17),
            depth,
            0.15 + 0.2 * random.unit(),
        );
    }
    cloud.finish()
}

/// The line colours of the axes' fallback and the building bounds.
fn reference_colors() -> [Rgb; 2] {
    [rgb(palette().text), rgb(palette().accent)]
}

/// The ground out to the grid's edge, open where the scan covers it.
fn surroundings() -> Mesh {
    let spacing = 2. * FLOOR / (SURFACE_SIDE - 1) as f32;
    let heights: Vec<f32> = (0..SURFACE_SIDE * SURFACE_SIDE)
        .map(|at| {
            let column = (at % SURFACE_SIDE) as f32;
            let row = (at / SURFACE_SIDE) as f32;
            let place = Vec2::new(column, row) * spacing - FLOOR;
            if place.abs().max_element() < SITE - spacing {
                f32::NAN
            } else {
                ground(place) - 0.05
            }
        })
        .collect();
    let corner = ORIGIN - DVec3::new(FLOOR.into(), FLOOR.into(), 0.);
    let spacing = DVec2::splat(spacing.into());
    Mesh::grid(corner, spacing, [SURFACE_SIDE; 2], &heights)
}

fn scan(points: usize) -> Scene {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let ground = terrain(points * 62 / 100, &mut random);
    let house = Aabb {
        min: ORIGIN + DVec3::new((-HOUSE.x).into(), (-HOUSE.y).into(), 0.),
        max: ORIGIN + Vec3::new(HOUSE.x, HOUSE.y, HOUSE.z + RIDGE).as_dvec3(),
    };
    let floor = DVec3::new(ORIGIN.x, ORIGIN.y, ground.bounds().min.z.floor());
    let datum = floor - DVec3::new((SITE + 3.).into(), (SITE + 3.).into(), 0.);
    let surface = MeshStyle::new(ColorBy::Uniform(SURFACE_COLOR), Shading::Smooth);
    let cloud = |name, cloud| Layer::points(name, cloud, PointStyle::default()).group("Scan");
    let lines = |name, lines, color, width| {
        Layer::lines(name, lines, LineStyle::new(color, width))
            .reference()
            .group("Reference")
    };
    let axes = LineSet::axes(datum, 15., axis_colors().map(rgb));
    let [fallback, bounds] = reference_colors();
    Scene::new()
        .with(cloud("Ground", ground))
        .with(cloud("Building", building(points * 24 / 100, &mut random)))
        .with(cloud(
            "Vegetation",
            vegetation(points * 14 / 100, &mut random),
        ))
        .with(Layer::mesh("Surroundings", surroundings(), surface).group("Scan"))
        .with(model().visible(false))
        .with(lines("Axes", axes, fallback, 2.))
        .with(lines(
            "Building bounds",
            LineSet::bounding_box(house),
            bounds,
            1.,
        ))
        .with(Layer::lines("Boundary", boundary(), survey_styles().0).group("Survey"))
        .with(Layer::lines("Set-out", set_out(), survey_styles().1).group("Survey"))
}

/// Wind on a lattice above the site: a breeze from the west that bends
/// round the building, coloured by speed.
fn wind() -> Layer {
    let (mut at, mut vectors) = (Vec::new(), Vec::new());
    for x in -8..=8 {
        for y in -8..=8 {
            let p = Vec3::new(x as f32 * 6., y as f32 * 6., 16.);
            let near = (p.x * p.x / 400. + p.y * p.y / 150.).max(0.3);
            let bend = Vec3::new(-p.y, p.x, 0.) * (0.08 / near);
            vectors.push(Vec3::new(3., 0.5, 0.2) + bend);
            at.push(ORIGIN + p.as_dvec3());
        }
    }
    let speed = ColorBy::Magnitude {
        ramp: Ramp::Turbo,
        range: None,
    };
    let style = GlyphStyle::new(GlyphShape::Arrow, speed)
        .size(1.2, LineUnit::World)
        .length(1.4, 2., 7.);
    Layer::glyphs("Wind", GlyphSet::from_world(&at, vectors), style).group("Analysis")
}

/// A plume of exposure over the building, fading with height and distance.
fn exposure() -> Layer {
    let (dims, spacing) = ([48, 48, 24], 1.5_f32);
    let centre = Vec3::new(30., 14., 0.) * spacing;
    let values: Vec<f32> = (0..dims[0] * dims[1] * dims[2])
        .map(|i| {
            let grid = [i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]];
            let p = Vec3::from(grid.map(|v| v as f32)) * spacing - centre;
            let spread = 40. + p.z * 12.;
            (-(p.x * p.x + p.y * p.y) / spread - p.z / 24.).exp()
        })
        .collect();
    let origin = ORIGIN - DVec3::new(36., 36., 0.);
    let volume =
        Volume::new(dims, Vec3::splat(spacing), VolumeData::F32(values.into())).with_origin(origin);
    let opacity = [(0., 0.), (0.15, 0.), (0.4, 0.3), (1., 0.85)];
    let function = TransferFunction::new(Ramp::Turbo, opacity);
    Layer::volume("Exposure", volume, VolumeStyle::RayMarch(function)).group("Analysis")
}

/// The building's walls and gable roof as a solid, a little inside the scan.
fn model() -> Layer {
    let (x, y, z, ridge) = (HOUSE.x - 0.2, HOUSE.y - 0.2, HOUSE.z, HOUSE.z + RIDGE - 0.2);
    let corners = [[-x, -y], [x, -y], [x, y], [-x, y]];
    let mut positions: Vec<DVec3> = [0., z]
        .iter()
        .flat_map(|&h| corners.map(|[a, b]| DVec3::new(a.into(), b.into(), h.into())))
        .collect();
    positions.extend([-x, x].map(|a| DVec3::new(a.into(), 0., ridge.into())));
    let faces: [&[u32]; 7] = [
        &[0, 3, 2, 1],
        &[0, 1, 5, 4],
        &[2, 3, 7, 6],
        &[1, 2, 6, 9, 5],
        &[3, 0, 4, 8, 7],
        &[4, 5, 9, 8],
        &[6, 7, 8, 9],
    ];
    let triangles: Vec<[u32; 3]> = faces
        .iter()
        .flat_map(|face| (1..face.len() - 1).map(|i| [face[0], face[i], face[i + 1]]))
        .collect();
    let positions: Vec<DVec3> = positions.iter().map(|p| ORIGIN + *p).collect();
    let solid = Solid::new(Mesh::from_world(&positions, triangles)).expect("the model is closed");
    let hatch = Hatch {
        color: [90, 40, 30],
        spacing: 0.5,
        angle: 0.8,
        width: 1.,
    };
    let style = SolidStyle::new(
        MeshStyle::new(ColorBy::Uniform([214, 206, 190]), Shading::Flat),
        CapStyle::new([226, 120, 96]).hatch(hatch),
    );
    Layer::solid(MODEL, solid, style).group("Scan")
}

/// Half the site, cut through the middle of the building.
fn section_box(floor: f64) -> Section {
    let reach = f64::from(SITE) * 0.7;
    let min = ORIGIN + DVec3::new(-reach, -reach, floor - 1.);
    let max = ORIGIN + DVec3::new(0., reach, f64::from(HOUSE.z + RIDGE) + 4.);
    Section::aabb(Aabb { min, max }, Keep::Inside)
}

/// The boundary in world-unit dashes, and the set-out lines with arrows.
fn survey_styles() -> (LineStyle, LineStyle) {
    let p = palette();
    let boundary = LineStyle::new(rgb(p.danger.solid), 0.35)
        .unit(LineUnit::World)
        .dashes(Dashes::new(&[4., 1.5, 0.6, 1.5], LineUnit::World));
    let set_out = LineStyle::new(rgb(p.accent), 2.)
        .dashes(Dashes::new(&[10., 5.], LineUnit::Pixels))
        .arrows(false, true);
    (boundary, set_out)
}

/// `line` resampled a metre apart and laid half a metre above the ground.
fn drape(line: Polyline) -> Polyline {
    let lift = |p: DVec3| {
        let place = Vec2::new((p.x - ORIGIN.x) as f32, (p.y - ORIGIN.y) as f32);
        DVec3::new(p.x, p.y, ORIGIN.z + f64::from(ground(place)) + 0.5)
    };
    let mut points: Vec<DVec3> = line
        .points
        .windows(2)
        .flat_map(|pair| {
            let steps = pair[0].distance(pair[1]).ceil().max(1.) as usize;
            (0..steps).map(move |at| pair[0].lerp(pair[1], at as f64 / steps as f64))
        })
        .map(lift)
        .collect();
    points.extend(line.points.last().copied().map(lift));
    Polyline { points, ..line }
}

/// A site boundary around the scan: straight sides and a rounded corner.
fn boundary() -> LineSet {
    let at = |x: f64, y: f64| ORIGIN + DVec3::new(x, y, 0.);
    let corner = Polyline::arc(at(40., 40.), at(52., 40.), DVec3::Z, FRAC_PI_2, 0.05);
    let sides = Polyline::new(vec![at(-52., 52.), at(-52., -52.), at(52., -52.)]);
    let closing = Polyline::new(vec![at(-52., 52.)]);
    LineSet::from_polylines([drape(sides.then(corner).then(closing)).id(1)])
}

/// A driveway centreline from the road to the building, and a curved path.
fn set_out() -> LineSet {
    let at = |x: f64, y: f64| ORIGIN + DVec3::new(x, y, 0.);
    let drive = [
        at(-48., -30.),
        at(-30., -24.),
        at(-20., -12.),
        at(-14., -9.),
    ];
    let path = [at(30., -45.), at(24., -26.), at(16., -10.)];
    LineSet::from_polylines([
        drape(Polyline::spline(&drive, 0.05)).id(2),
        drape(Polyline::spline(&path, 0.05)).id(3),
    ])
}

/// A label up and right of the point it is anchored to, with a dot on it.
fn callout(label: String) -> impl IntoElement {
    let p = palette();
    let dot = div()
        .absolute()
        .left(px(-CALLOUT_DOT / 2.))
        .top(px(-CALLOUT_DOT / 2.))
        .size(px(CALLOUT_DOT))
        .rounded_full()
        .border_1()
        .border_color(p.surface)
        .bg(p.accent);
    let label = tag(label)
        .absolute()
        .left(px(CALLOUT_DOT))
        .bottom(px(CALLOUT_DOT))
        .bg(p.surface);
    div().relative().child(dot).child(label)
}

#[derive(Clone, Copy, PartialEq)]
enum Coloring {
    Rgb,
    Height,
    Intensity,
    Layer,
}

const COLORINGS: [(Coloring, &str); 4] = [
    (Coloring::Rgb, "RGB"),
    (Coloring::Height, "Height"),
    (Coloring::Intensity, "Intensity"),
    (Coloring::Layer, "Layer"),
];

struct Inspector {
    viewport: Entity<Viewport3d>,
    layers: Entity<LayerPanel>,
    preset: usize,
    coloring: Coloring,
    ramp: Ramp,
    point_size: usize,
    picked: Option<Pick>,
    hover: Option<Pick>,
    orbit: usize,
    tool: usize,
    measurements: Vec<Measurement>,
}

impl Inspector {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse().ok())
        };
        let mut scene = scan(read("GRAPHITE_3D_POINTS").unwrap_or(DEFAULT_POINTS));
        if std::env::var_os("GRAPHITE_3D_GLYPHS").is_some() {
            scene.push(wind());
        }
        if std::env::var_os("GRAPHITE_3D_VOLUME").is_some() {
            scene.push(exposure());
        }
        if std::env::var_os("GRAPHITE_3D_STREAM").is_some() {
            let tree = Octree {
                origin: ORIGIN + DVec3::new(-200., -40., 0.),
                side: 80.,
                depth: 7,
            };
            let style = SourceStyle::default();
            let name = format!("Streamed, {} nodes", short_count(tree.len() as usize));
            scene.push(Layer::source(&name, Arc::new(tree), style).group("Scan"));
        }
        let viewport = cx.new(|cx| {
            let mut viewport = Viewport3d::new(scene, cx);
            let floor = scene_floor(viewport.scene());
            viewport.update_options(cx, |options| {
                options.unit = "m";
                options.grid = Some(Grid::horizontal(floor));
            });
            viewport
        });
        let layers = cx.new(|cx| LayerPanel::new(&viewport, window, cx));
        cx.subscribe(&viewport, Self::viewport_event).detach();
        let coloring = std::env::var("GRAPHITE_3D_COLOR").ok().and_then(|wanted| {
            let named = |(_, label): &&(Coloring, &str)| label.eq_ignore_ascii_case(&wanted);
            COLORINGS.iter().find(named).map(|(coloring, _)| *coloring)
        });
        let mut inspector = Self {
            viewport,
            layers,
            preset: 0,
            coloring: coloring.unwrap_or(Coloring::Rgb),
            ramp: Ramp::Viridis,
            point_size: 2,
            picked: None,
            hover: None,
            orbit: read("GRAPHITE_3D_ORBIT").unwrap_or(0),
            tool: 0,
            measurements: Vec::new(),
        };
        inspector.restyle(cx);
        let analysis = ["GRAPHITE_3D_GLYPHS", "GRAPHITE_3D_VOLUME"];
        let analysis = analysis.iter().any(|name| std::env::var_os(name).is_some());
        let section = std::env::var_os("GRAPHITE_3D_SECTION").is_some();
        let framed = match (section, analysis) {
            (true, _) => Some((DVec3::new(34., -38., 24.), 4.)),
            (_, true) => Some((DVec3::new(62., -70., 48.), 6.)),
            _ => None,
        };
        if section {
            inspector.set_tool(5, cx);
        }
        if let Some((eye, height)) = framed {
            let camera = Camera::look_at(ORIGIN + eye, ORIGIN + DVec3::Z * height, DVec3::Z);
            inspector
                .viewport
                .update(cx, |viewport, cx| viewport.set_camera(camera, cx));
        }
        inspector
    }

    fn viewport_event(
        &mut self,
        viewport: Entity<Viewport3d>,
        event: &ViewportEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ViewportEvent::Picked(pick) => self.picked = Some(*pick),
            ViewportEvent::Hovered(hover) => self.hover = *hover,
            ViewportEvent::CameraChanged(_) => {}
            ViewportEvent::FramePresented(stats) if self.orbit > 0 => {
                self.orbit -= 1;
                if self.orbit == 0 {
                    println!("orbit finished; last frame {stats:?}");
                }
                viewport.update(cx, |viewport, cx| {
                    let mut camera = *viewport.camera();
                    let orbit = Orbit::default();
                    let (heading, elevation) = orbit.angles(&camera);
                    let before = camera.orientation;
                    camera.set_axes(turntable(heading + ORBIT_STEP, elevation));
                    let turn = camera.orientation * before.inverse();
                    camera.eye = ORIGIN + turn * (camera.eye - ORIGIN);
                    viewport.set_camera(camera, cx);
                });
            }
            ViewportEvent::BackendChanged(backend) => println!("renderer: {backend}"),
            ViewportEvent::Measured(measurement) => {
                self.measurements.push(measurement.clone());
                let kept = self.measurements.clone();
                viewport.update(cx, |viewport, cx| viewport.set_measurements(kept, cx));
            }
            _ => {}
        }
        cx.notify();
    }

    /// Puts tool `index` of [`TOOLS`] in charge of the left button.
    fn set_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tool = index;
        let kind = [MeasureKind::Distance, MeasureKind::Area, MeasureKind::Angle];
        self.viewport.update(cx, |viewport, cx| {
            if index == 5 && viewport.scene().sections().is_empty() {
                let floor = scene_floor(viewport.scene()).z;
                viewport.update_scene(cx, |scene| {
                    scene.set_sections([section_box(floor)]);
                    if let Some(model) = scene.find(MODEL) {
                        scene.layers_mut()[model].visible = true;
                    }
                });
            }
            let (tools, tool_cx) = viewport.tools_mut();
            match index {
                1..=3 => tools.set_tool(Box::new(MeasureTool::new(kind[index - 1])), tool_cx),
                4 => tools.set_tool(Box::new(SelectTool::new()), tool_cx),
                5 => tools.set_tool(
                    Box::new(SectionTool::new(0, rgb(palette().accent))),
                    tool_cx,
                ),
                _ => while tools.pop(tool_cx).is_some() {},
            }
        });
        cx.notify();
    }

    fn restyle(&mut self, cx: &mut Context<Self>) {
        let (coloring, ramp, size) = (self.coloring, self.ramp.clone(), self.point_size as f32);
        self.viewport.update(cx, |viewport, cx| {
            viewport.update_scene(cx, |scene| {
                for style in scene
                    .layers_mut()
                    .iter_mut()
                    .filter(|layer| &*layer.name != MODEL)
                    .filter_map(Layer::mesh_style_mut)
                {
                    style.color = match coloring {
                        Coloring::Height => ColorBy::Height {
                            ramp: ramp.clone(),
                            range: None,
                        },
                        _ => ColorBy::Uniform(SURFACE_COLOR),
                    };
                }
                let styles = scene
                    .layers_mut()
                    .iter_mut()
                    .filter_map(Layer::point_style_mut);
                for (style, uniform) in styles.zip(LAYER_COLORS) {
                    style.size = size;
                    style.color = match coloring {
                        Coloring::Rgb => ColorBy::Own,
                        Coloring::Height => ColorBy::Height {
                            ramp: ramp.clone(),
                            range: None,
                        },
                        Coloring::Intensity => ColorBy::Attribute {
                            name: "Intensity".into(),
                            ramp: ramp.clone(),
                            range: Some([0., 1.]),
                        },
                        Coloring::Layer => ColorBy::Uniform(uniform),
                    };
                }
            });
        });
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        theme::set_appearance(theme::Appearance::from_dark(!theme::is_dark()), cx);
        self.viewport.update(cx, |viewport, cx| {
            viewport.update_scene(cx, |scene| {
                let colors = reference_colors();
                let styles = scene
                    .layers_mut()
                    .iter_mut()
                    .filter_map(Layer::line_style_mut);
                for (style, color) in styles.zip(colors) {
                    style.color = color;
                }
            });
        });
        cx.refresh_windows();
    }

    fn layer_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let points = short_count(self.viewport.read(cx).scene().point_count());
        panel()
            .flex_none()
            .w(px(SIDE_PANEL))
            .child(PanelHeader::new("Layers").count(points))
            .child(self.layers.clone())
    }

    fn display_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = *self.viewport.read(cx).options();
        let renderer = (self.viewport.read(cx).backend())
            .map_or_else(|| "Starting".to_string(), ToString::to_string);
        let camera = *self.viewport.read(cx).camera();
        let coloring = COLORINGS
            .iter()
            .position(|(mode, _)| *mode == self.coloring);
        let ramp = RAMPS.iter().position(|(ramp, _)| *ramp == self.ramp);
        let ramped = matches!(self.coloring, Coloring::Height | Coloring::Intensity);
        let row = |label: &'static str| FormRow::new(label).compact(true);
        let viewport = self.viewport.clone();
        let on_view = viewport.clone();
        let on_projection = viewport.clone();
        let on_dome = viewport.clone();
        let on_strength = viewport.clone();
        let on_fit = viewport.clone();
        let tool_row = |(name, tools): (&'static str, [usize; 3])| {
            let shown = tools.iter().position(|tool| *tool == self.tool);
            let labels = tools.map(|tool| TOOLS[tool]);
            row(name).child(segmented(name, shown, &labels).on_change(
                cx.listener(move |this, index: &usize, _, cx| this.set_tool(tools[*index], cx)),
            ))
        };
        let strengths = [0.5, 1., 2.];
        let strength = options.eye_dome.map_or(1., |dome| dome.strength);
        let body = graphite_ui::panel_body()
            .child(row("Colour").child(
                segmented("Colour", coloring, &labels(&COLORINGS)).on_change(cx.listener(
                    |this, index: &usize, _, cx| {
                        this.coloring = COLORINGS[*index].0;
                        this.restyle(cx);
                    },
                )),
            ))
            .child(
                row("Ramp").child(
                    segmented("Ramp", ramp, &labels(&RAMPS))
                        .disabled(!ramped)
                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                            this.ramp = RAMPS[*index].0.clone();
                            this.restyle(cx);
                        })),
                ),
            )
            .child(
                row("Point size").child(
                    segmented(
                        "Point size",
                        Some(self.point_size - 1),
                        &["1", "2", "3", "4"],
                    )
                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                        this.point_size = index + 1;
                        this.restyle(cx);
                    })),
                ),
            )
            .child(
                row("Eye-dome lighting")
                    .child(
                        switch("dome", "Shade depth steps", options.eye_dome.is_some()).on_click(
                            move |on, _, cx| {
                                let dome = on.then(EyeDome::default);
                                on_dome.update(cx, |viewport, cx| {
                                    viewport.update_options(cx, |options| options.eye_dome = dome);
                                });
                            },
                        ),
                    )
                    .below(
                        segmented(
                            "Strength",
                            strengths.iter().position(|value| *value == strength),
                            &["Soft", "Medium", "Strong"],
                        )
                        .disabled(options.eye_dome.is_none())
                        .on_change(move |index, _, cx| {
                            let strength = strengths[*index];
                            on_strength.update(cx, |viewport, cx| {
                                viewport.update_options(cx, |options| {
                                    options.eye_dome = Some(EyeDome {
                                        strength,
                                        ..EyeDome::default()
                                    });
                                });
                            });
                        }),
                    ),
            )
            .child(row("Navigation").child(
                segmented("Navigation", Some(self.preset), &PRESETS).on_change(cx.listener(
                    |this, index: &usize, _, cx| {
                        this.preset = *index;
                        let preset = presets3d::all().swap_remove(*index);
                        this.viewport
                            .update(cx, |viewport, _| viewport.set_preset(preset));
                        cx.notify();
                    },
                )),
            ))
            .child(
                row("Projection").child(
                    segmented(
                        "Projection",
                        Some(usize::from(camera.projection == Projection::Orthographic)),
                        &["Perspective", "Orthographic"],
                    )
                    .on_change(move |index, _, cx| {
                        let projection =
                            [Projection::Perspective, Projection::Orthographic][*index];
                        on_projection
                            .update(cx, |viewport, cx| viewport.set_projection(projection, cx));
                    }),
                ),
            )
            .child(
                row("View")
                    .child(segmented("View", None, &labels(&VIEWS)).on_change(
                        move |index, _, cx| {
                            let view = VIEWS[*index].0;
                            on_view.update(cx, |viewport, cx| viewport.look(view, cx));
                        },
                    ))
                    .below(
                        Button::new("fit", "Fit to data")
                            .small()
                            .on_click(move |_, _, cx| {
                                on_fit.update(cx, |viewport, cx| viewport.fit(cx));
                            }),
                    ),
            )
            .child(tool_row(TOOL_ROWS[0]))
            .child(
                tool_row(TOOL_ROWS[1]).below(
                    Button::new("clear", "Clear measurements")
                        .small()
                        .disabled(self.measurements.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.measurements.clear();
                            this.viewport.update(cx, |viewport, cx| {
                                viewport.set_measurements(Vec::new(), cx)
                            });
                            cx.notify();
                        })),
                ),
            )
            .child(graphite_ui::divider())
            .child(row("Renderer").child(text::small(renderer)))
            .child(
                row("Picked point").child(point_readout(self.picked, viewport.read(cx).scene())),
            );
        panel()
            .flex_none()
            .w(px(SIDE_PANEL))
            .child(PanelHeader::new("Display"))
            .child(graphite_ui::scroll_area("display", body))
    }
}

/// The lowest whole metre under the site, where the grid lies.
fn scene_floor(scene: &Scene) -> DVec3 {
    DVec3::new(ORIGIN.x, ORIGIN.y, scene.bounds().min.z.floor())
}

fn short_count(count: usize) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{:.0}k", count as f32 / 1e3),
        _ => format!("{:.2}M", count as f32 / 1e6),
    }
}

fn element(pick: Pick) -> String {
    match pick.element {
        Element::Point(index) => format!("point {index}"),
        Element::Segment { index, polyline } => match pick.id {
            Some(id) => format!("segment {index} of line {id}"),
            None => format!("segment {index} of polyline {polyline}"),
        },
        Element::Triangle(index) => format!("triangle {index}"),
        _ => String::new(),
    }
}

fn point_line(pick: Pick, scene: &Scene) -> String {
    let [x, y, z] = pick.position.to_array();
    let layer = scene.get(pick.layer).map_or("", |layer| &*layer.name);
    format!("{layer} {} · {x:.2} E, {y:.2} N, {z:.2}", element(pick))
}

fn point_readout(pick: Option<Pick>, scene: &Scene) -> impl IntoElement {
    match pick {
        Some(pick) => text::mono(point_line(pick, scene)),
        None => text::small("Click a point; double-click to centre on it"),
    }
}

impl Render for Inspector {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = self.viewport.read(cx);
        let hover: Option<SharedString> = self
            .hover
            .map(|pick| point_line(pick, viewport.scene()).into());
        let ridge = ORIGIN + DVec3::new(0., 0., (HOUSE.z + RIDGE).into());
        let mut pane = ViewportPane::new(&self.viewport)
            .anchor(ridge, callout(format!("Ridge {:.1} m", ridge.z)));
        if let Some(pick) = self.picked {
            pane = pane.anchor(pick.position, callout(element(pick)));
        }
        let (toggle, label) = if theme::is_dark() {
            (Glyph::Sun, "Light theme")
        } else {
            (Glyph::Moon, "Dark theme")
        };
        let status = StatusBar::new(
            Tone::Info,
            "Drag orbits · middle or right drag pans · wheel zooms · double-click centres · F fits · 1 3 7 0 views · 5 projection",
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette().surface)
            .child(
                PageBar::new("Site scan").child(
                    IconButton::new("theme", toggle, label)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx))),
                ),
            )
            .child(
                workspace()
                    .flex()
                    .gap(px(theme::metrics().s8))
                    .child(self.layer_panel(cx))
                    .child(panel().flex_1().child(pane))
                    .child(self.display_panel(cx)),
            )
            .child(match hover {
                Some(hover) => status.note(hover),
                None => status,
            })
    }
}

fn window_options(cx: &App) -> WindowOptions {
    let wanted = std::env::var("GRAPHITE_UI_SIZE").ok();
    let parsed = wanted.as_deref().and_then(|wanted| {
        let (width, height) = wanted.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    let (width, height) = parsed.unwrap_or((1280., 800.));
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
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
                window.set_window_title("3D viewport");
                cx.new(|cx| Inspector::new(window, cx))
            })
            .expect("failed to open the viewport window");
        });
}
