//! Prints what a STEP or BREP file holds and how it meshes per level:
//! `cargo run --example step_info -- model.step`.
use graphite_ui_3d::Geometry;
use graphite_ui_occt::{Body, BodySource, Levels, Part, TopoKind};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("give a .step or .brep file")?;
    let started = std::time::Instant::now();
    let body = if path.to_lowercase().ends_with(".brep") {
        Body::read_brep(&path)?
    } else {
        Body::read_step(&path)?
    };
    let counts = [TopoKind::Face, TopoKind::Edge, TopoKind::Vertex].map(|k| body.count(k));
    println!(
        "{path}: {counts:?} faces, edges, vertices, read in {:?}",
        started.elapsed()
    );
    let source = BodySource::new(body.clone(), Part::Faces, Levels::default());
    for level in 0..Levels::default().count {
        let started = std::time::Instant::now();
        let (tolerance, angle) = source.tolerance(level);
        let mesh = body.mesh(tolerance, angle)?;
        let (kind, triangles) = match &mesh.faces {
            Geometry::Solid(solid) => ("solid", solid.mesh().len()),
            other => ("open mesh", other.len()),
        };
        println!(
            "level {level}: tolerance {tolerance:.4}, {triangles} triangles, {kind}, {} faces reused, {} unmeshed, {:?}",
            mesh.reused_faces,
            mesh.missing_faces,
            started.elapsed()
        );
    }
    Ok(())
}
