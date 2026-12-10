//! Needs Open CASCADE on PATH: run through scripts/occt.ps1.
use glam::{DVec3, DVec4};
use graphite_ui_3d::{Element, Geometry, Mesh, Pick};
use graphite_ui_occt::{Body, BodySource, Levels, Part, TopoId, TopoKind};
use std::f64::consts::PI;

fn cuboid(low: [f64; 3], size: [f64; 3]) -> Body {
    Body::cuboid(DVec3::from(low), DVec3::from(size)).expect("a box")
}

/// A box with a round hole through it, written to BREP and read back.
fn holed() -> Body {
    let hole = Body::cylinder(DVec3::new(5., 5., -1.), 2., 12.).expect("a cylinder");
    let cut = cuboid([0.; 3], [10.; 3]).subtract(&hole).expect("a hole");
    let file = std::env::temp_dir().join("graphite-ui-occt-holed.brep");
    cut.write_brep(&file).expect("written");
    Body::read_brep(&file).expect("read back")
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
fn booleans_keep_volume_and_validity() {
    let unit = || cuboid([0.; 3], [1.; 3]);
    let ball = |x: f64| Body::sphere(DVec3::new(x, 0.5, 0.5), 0.5).expect("a ball");
    let union = |a: &Body, b: &Body| a.union(b);
    let subtract = |a: &Body, b: &Body| a.subtract(b);
    let intersect = |a: &Body, b: &Body| a.intersect(b);
    type Op = fn(&Body, &Body) -> Result<Body, graphite_ui_occt::OcctError>;
    let sphere = 4. / 3. * PI * 0.125;
    // Case, other body, operation, expected volume.
    let cases: [(&str, Body, Op, f64); 6] = [
        ("disjoint", cuboid([3., 0., 0.], [1.; 3]), union, 2.),
        ("touching", cuboid([1., 0., 0.], [1.; 3]), union, 2.),
        ("coplanar", cuboid([0.5, 0., 0.], [1.; 3]), intersect, 0.5),
        ("tangent", ball(1.5), subtract, 1.),
        ("nested", cuboid([0.25; 3], [0.5; 3]), subtract, 1. - 0.125),
        ("sphere inside", ball(0.5), intersect, sphere),
    ];
    for (case, other, op, volume) in cases {
        let result = op(&unit(), &other).expect(case);
        assert!(result.is_valid(), "{case}");
        assert!(
            (result.volume() - volume).abs() < 1e-6,
            "{case}: {}",
            result.volume()
        );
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
        let pick = Pick {
            layer: Default::default(),
            node: None,
            element: Element::Triangle(triangles.start),
            id: mesh.group(triangles.start),
            position: DVec3::ZERO,
        };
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
fn a_missing_file_is_an_error_not_a_crash() {
    for read in [Body::read_step, Body::read_brep] {
        assert!(read("no/such/file").is_err());
    }
}
