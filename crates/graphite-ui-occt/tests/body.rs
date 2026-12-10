//! Needs Open CASCADE on PATH: run through scripts/occt.ps1.
use glam::{DVec3, DVec4};
use graphite_ui_3d::{Aabb, Element, Geometry, Keep, Mesh, Pick, Section};
use graphite_ui_occt::{Body, BodySource, Change, Levels, Operand, Part, TopoId, TopoKind};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicUsize, Ordering};

fn cuboid(low: [f64; 3], size: [f64; 3]) -> Body {
    Body::cuboid(DVec3::from(low), DVec3::from(size)).expect("a box")
}

/// `body` written to BREP and read back: the same shape, sharing nothing.
fn round_trip(body: &Body) -> Body {
    // Tests run in parallel, so each trip has its own file.
    static TRIPS: AtomicUsize = AtomicUsize::new(0);
    let name = format!(
        "graphite-ui-occt-{}-{}.brep",
        std::process::id(),
        TRIPS.fetch_add(1, Ordering::Relaxed)
    );
    let file = std::env::temp_dir().join(name);
    body.write_brep(&file).expect("written");
    let read = Body::read_brep(&file).expect("read back");
    let _ = std::fs::remove_file(file);
    read
}

/// A box with a round hole through it, written to BREP and read back.
fn holed() -> Body {
    let hole = Body::cylinder(DVec3::new(5., 5., -1.), 2., 12.).expect("a cylinder");
    round_trip(&cuboid([0.; 3], [10.; 3]).subtract(&hole).expect("a hole"))
}

fn pick(element: Element, id: Option<u64>, position: DVec3) -> Pick {
    Pick {
        layer: Default::default(),
        node: None,
        element,
        instance: None,
        id,
        position,
        normal: None,
    }
}

fn within(inner: Aabb, outer: Aabb, slack: f64) -> bool {
    (outer.min - slack).cmple(inner.min).all() && (outer.max + slack).cmpge(inner.max).all()
}

fn mesh_volume(mesh: &Mesh) -> f64 {
    (0..mesh.len())
        .filter_map(|i| mesh.triangle(i))
        .map(|[a, b, c]| a.dot(b.cross(c)) / 6.)
        .sum()
}

#[test]
fn bodies_mesh_into_closed_solids_with_a_group_per_face() {
    let sphere = Body::sphere(DVec3::new(1e5, 2e5, 50.), 3.).expect("a sphere");
    let cylinder = Body::cylinder(DVec3::ZERO, 2., 5.).expect("a cylinder");
    // Body, faces, edges drawn (degenerate ones are not), exact volume.
    for (name, body, faces, edges, volume) in [
        ("box", cuboid([0.; 3], [1., 2., 3.]), 6, 12, 6.),
        ("cylinder", cylinder, 3, 3, PI * 4. * 5.),
        ("sphere far away", sphere, 1, 1, 4. / 3. * PI * 27.),
        ("holed box", holed(), 7, 15, 1000. - PI * 4. * 10.),
    ] {
        assert_eq!(body.count(TopoKind::Face), faces, "{name}");
        assert!((body.volume() - volume).abs() < 1e-6 * volume, "{name}");
        let source = BodySource::new(body.clone(), Part::Faces, Levels::default());
        let mut errors = Vec::new();
        for level in [0, 3] {
            let mesh = body.mesh(source.tolerance(level).0, source.tolerance(level).1);
            let Geometry::Solid(solid) = mesh.expect(name).faces else {
                panic!("{name} level {level} is not closed");
            };
            let mesh = solid.mesh();
            assert_eq!(mesh.groups().len(), faces as usize, "{name}");
            errors.push((mesh_volume(mesh) - volume).abs());
        }
        assert!(errors[1] <= errors[0] + 1e-9, "{name} refines: {errors:?}");
        assert!(errors[1] < volume * 0.02, "{name}: {errors:?}");
        let lines = body.edges(0.01, 0.2).expect(name);
        assert_eq!(lines.polylines(), edges, "{name}");
    }
}

#[test]
fn booleans_keep_volume_validity_and_face_history() {
    let unit = || cuboid([0.; 3], [1.; 3]);
    let ball = |x: f64| Body::sphere(DVec3::new(x, 0.5, 0.5), 0.5).expect("a ball");
    let union = |a: &Body, b: &Body| a.union(b);
    let subtract = |a: &Body, b: &Body| a.subtract(b);
    let intersect = |a: &Body, b: &Body| a.intersect(b);
    type Op = fn(&Body, &Body) -> Result<Body, graphite_ui_occt::OcctError>;
    let sphere = 4. / 3. * PI * 0.125;
    let slab = cuboid([-1., -1., 0.4], [3., 3., 0.2]);
    // Case, other body, operation, expected volume, faces kept unchanged,
    // and the most pieces one input face is split into.
    let cases: [(&str, Body, Op, f64, usize, u32); 7] = [
        ("disjoint", cuboid([3., 0., 0.], [1.; 3]), union, 2., 12, 0),
        ("touching", cuboid([1., 0., 0.], [1.; 3]), union, 2., 2, 1),
        (
            "coplanar",
            cuboid([0.5, 0., 0.], [1.; 3]),
            intersect,
            0.5,
            0,
            1,
        ),
        ("tangent", ball(1.5), subtract, 1., 5, 1),
        (
            "nested",
            cuboid([0.25; 3], [0.5; 3]),
            subtract,
            1. - 0.125,
            12,
            0,
        ),
        ("sphere inside", ball(0.5), intersect, sphere, 0, 1),
        ("split", slab, subtract, 0.8, 2, 2),
    ];
    for (case, other, op, volume, kept, pieces) in cases {
        let this = unit();
        let result = op(&this, &other).expect(case);
        assert!(result.is_valid(), "{case}");
        assert!(
            (result.volume() - volume).abs() < 1e-6,
            "{case}: {}",
            result.volume()
        );
        let (mut unchanged, mut most) = (0, 0);
        for face in (0..result.count(TopoKind::Face)).map(TopoId::face) {
            let origins = result.origins(face);
            assert!(!origins.is_empty(), "{case}: {face:?} has no origin");
            let bounds = result.bounds_of(face).expect(case);
            for origin in origins {
                let input = [&this, &other][(origin.operand == Operand::Other) as usize];
                let from = input.bounds_of(origin.face).expect(case);
                assert!(within(bounds, from, 1e-6), "{case}: {face:?} {origin:?}");
                match origin.change {
                    Change::Kept => unchanged += 1,
                    Change::Modified { part } => most = most.max(part + 1),
                    Change::Generated => {}
                }
            }
        }
        assert_eq!((unchanged, most), (kept, pieces), "{case}");
    }
}

#[test]
fn sections_are_exact_loops_tagged_with_their_faces() {
    let plane = |z: f64| DVec4::new(0., 0., -1., z);
    // Body, plane height, loops, outlines all tagged, cut area.
    for (name, body, z, loops, area) in [
        ("box", cuboid([0.; 3], [10.; 3]), 5., 1, 100.),
        ("holed box", holed(), 5., 2, 100. - PI * 4.),
        ("missed", cuboid([0.; 3], [10.; 3]), 20., 0, 0.),
    ] {
        let outlines = body.section(plane(z), 1e-3).expect(name);
        assert!(outlines.iter().all(|o| o.face.is_some()), "{name}");
        let rings = body.section_loops(plane(z), 1e-3).expect(name);
        assert_eq!(rings.len(), loops, "{name}");
        let shoelace = |ring: &Vec<DVec3>| {
            let n = ring.len();
            (0..n)
                .map(|i| ring[i].x * ring[(i + 1) % n].y - ring[(i + 1) % n].x * ring[i].y)
                .sum::<f64>()
                / 2.
        };
        let mut areas: Vec<f64> = rings.iter().map(|r| shoelace(r).abs()).collect();
        areas.sort_by(f64::total_cmp);
        let cut = areas
            .iter()
            .rev()
            .fold(0., |sum, a| if sum == 0. { *a } else { sum - a });
        assert!((cut - area).abs() < 1e-2, "{name}: {areas:?}");
    }
}

#[test]
fn picks_resolve_to_topology_and_back() {
    let body = holed();
    let Geometry::Solid(solid) = body.mesh(0.05, 0.3).expect("meshed").faces else {
        panic!("closed");
    };
    let mesh = solid.mesh();
    for face in 0..body.count(TopoKind::Face) {
        let id = TopoId::face(face);
        let triangles = id.triangles(mesh).expect("every face has triangles");
        let pick = pick(
            Element::Triangle(triangles.start),
            mesh.group(triangles.start),
            DVec3::ZERO,
        );
        assert_eq!(body.resolve(&pick), Some(id));
        let bounds = body.bounds_of(id).expect("bounds");
        let [a, ..] = mesh.triangle(triangles.start).expect("a triangle");
        assert!(bounds.min.cmple(a + 1e-6).all() && bounds.max.cmpge(a - 1e-6).all());
    }
    for id in [TopoId::edge(3), TopoId::vertex(7), TopoId::face(0)] {
        assert_eq!(TopoId::from_id(id.to_id()), Some(id));
    }
    let lines = body.edges(0.05, 0.3).expect("edges");
    let at = lines.polylines() - 1;
    assert_eq!(
        lines.id(at).and_then(TopoId::from_id).map(|id| id.kind),
        Some(TopoKind::Edge)
    );
}

#[test]
fn only_faces_new_to_a_tolerance_are_meshed() {
    let (coarse, fine) = ((0.5, 0.5), (0.05, 0.2));
    let cylinder = || Body::cylinder(DVec3::ZERO, 2., 5.).expect("a cylinder");
    let far = cuboid([10.; 3], [1.; 3]);
    let notch = cuboid([8., 8., -1.], [3., 3., 12.]);
    type Make = fn(&Body, &Body) -> Body;
    let same: Make = |body, _| body.clone();
    let union: Make = |body, other| body.union(other).expect("a union");
    let subtract: Make = |body, other| body.subtract(other).expect("a cut");
    // Case, body meshed first, at, what is then made of it, meshed at,
    // and faces reused: planes bounded by straight edges at any tolerance,
    // and faces the boolean kept at the same one.
    for (case, body, first, make, other, then, reused) in [
        (
            "box finer",
            cuboid([0.; 3], [10.; 3]),
            coarse,
            same,
            &far,
            fine,
            6,
        ),
        ("cylinder finer", cylinder(), coarse, same, &far, fine, 0),
        ("holed box again", holed(), fine, same, &far, fine, 7),
        (
            "union with a far box",
            cylinder(),
            fine,
            union,
            &far,
            fine,
            3,
        ),
        (
            "notched holed box",
            holed(),
            fine,
            subtract,
            &notch,
            fine,
            3,
        ),
    ] {
        body.mesh(first.0, first.1).expect(case);
        let made = make(&body, other);
        let mesh = made.mesh(then.0, then.1).expect(case);
        assert_eq!(mesh.reused_faces, reused, "{case}");
        let unshared = round_trip(&made).mesh(then.0, then.1).expect(case);
        let (Geometry::Solid(a), Geometry::Solid(b)) = (&mesh.faces, &unshared.faces) else {
            panic!("{case} is not closed");
        };
        assert_eq!(a.mesh().len(), b.mesh().len(), "{case}");
        assert_eq!(a.mesh().groups().len(), b.mesh().groups().len(), "{case}");
    }
}

#[test]
fn cap_picks_resolve_to_the_face_they_cut() {
    let body = holed();
    let across = Section::plane(DVec3::new(0., 0., 5.), DVec3::Z);
    let corner = Section::aabb(
        Aabb {
            min: DVec3::splat(-1.),
            max: DVec3::new(11., 11., 4.),
        },
        Keep::Inside,
    );
    let aabb = |min: [f64; 3], max: [f64; 3]| Aabb {
        min: DVec3::from(min),
        max: DVec3::from(max),
    };
    // Case, section, picked point on its cap, bounds of the face it cuts.
    for (case, section, at, face) in [
        (
            "outer wall",
            across,
            [0.05, 5., 5.],
            aabb([0., 0., 0.], [0., 10., 10.]),
        ),
        (
            "hole",
            across,
            [5., 7.1, 5.],
            aabb([3., 3., 0.], [7., 7., 10.]),
        ),
        (
            "box top",
            corner,
            [9.9, 5., 4.],
            aabb([10., 0., 0.], [10., 10., 10.]),
        ),
    ] {
        let cap = Element::Cap {
            section: 0,
            triangle: 0,
        };
        let found = body.resolve_cap(&pick(cap, None, DVec3::from(at)), &section);
        let bounds = found.and_then(|id| body.bounds_of(id)).expect(case);
        assert!(
            within(bounds, face, 1e-6) && within(face, bounds, 1e-6),
            "{case}: {bounds:?}"
        );
    }
    let triangle = pick(Element::Triangle(0), None, DVec3::new(0.05, 5., 5.));
    assert_eq!(body.resolve_cap(&triangle, &across), None);
}

#[test]
fn a_missing_file_is_an_error_not_a_crash() {
    for read in [Body::read_step, Body::read_brep] {
        assert!(read("no/such/file").is_err());
    }
}
