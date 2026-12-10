//! A body as a streamed layer: a chain of levels, each halving the chord
//! tolerance of the one above, loaded off the UI thread as the view needs.
use crate::body::{Body, TopoId};
use glam::{DVec3, DVec4};
use graphite_ui::gpui_kit::BackgroundExecutor;
use graphite_ui_3d::{Aabb, Geometry, GeometrySource, NodeId, Refine, SourceNode};
use graphite_ui_view::Job;
use std::sync::Arc;

/// How finely each level is meshed.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Levels {
    /// The first level's chord tolerance in model units; `None` takes a
    /// twentieth of the body's diagonal.
    pub coarsest: Option<f64>,
    pub count: u32,
    /// Radians between neighbouring normals at the first level; halved per
    /// level down to a tenth of a radian.
    pub angle: f64,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            coarsest: None,
            count: 6,
            angle: 0.8,
        }
    }
}

impl Levels {
    pub fn new(coarsest: Option<f64>, count: u32) -> Self {
        Self {
            coarsest,
            count: count.max(1),
            ..Self::default()
        }
    }
}

/// Which of a body's parts a source streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Faces: a solid with a face group per face, capped exactly.
    Faces,
    /// Edges: a polyline per edge.
    Edges,
}

/// A [`GeometrySource`] over one part of a [`Body`]. Node `k` is level `k`;
/// its error is its tolerance, so the viewport refines while that shows.
#[derive(Clone, Debug)]
pub struct BodySource {
    body: Body,
    part: Part,
    levels: Levels,
    bounds: Aabb,
    coarsest: f64,
}

impl BodySource {
    pub fn new(body: Body, part: Part, levels: Levels) -> Self {
        let bounds = body.bounds();
        let diagonal = (bounds.max - bounds.min).length().max(f64::MIN_POSITIVE);
        let coarsest = levels.coarsest.unwrap_or(diagonal / 20.);
        let levels = Levels {
            count: levels.count.max(1),
            ..levels
        };
        Self {
            body,
            part,
            levels,
            bounds,
            coarsest,
        }
    }
    pub fn body(&self) -> &Body {
        &self.body
    }
    /// Level `level`'s chord tolerance and angle.
    pub fn tolerance(&self, level: u32) -> (f64, f64) {
        let scale = 0.5_f64.powi(level as i32);
        (self.coarsest * scale, (self.levels.angle * scale).max(0.1))
    }
    fn node(&self, level: u32) -> SourceNode {
        SourceNode {
            id: NodeId(level.into()),
            bounds: self.bounds,
            error: self.tolerance(level).0,
            refine: Refine::Replace,
        }
    }
    /// Level `level` as the viewport draws it.
    pub fn level(&self, level: u32) -> Option<Geometry> {
        let (tolerance, angle) = self.tolerance(level);
        match self.part {
            Part::Faces => Some(self.body.mesh(tolerance, angle).ok()?.faces),
            Part::Edges => Some(Geometry::Lines(Arc::new(
                self.body.edges(tolerance, angle).ok()?,
            ))),
        }
    }
}

impl GeometrySource for BodySource {
    fn root(&self) -> SourceNode {
        self.node(0)
    }
    fn children(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
        let next = u32::try_from(node.0 + 1).ok();
        let found: Vec<SourceNode> = next
            .filter(|next| *next < self.levels.count)
            .map(|next| self.node(next))
            .into_iter()
            .collect();
        Job::spawn(executor, move |_| Some(found))
    }
    fn load(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
        let (source, level) = (self.clone(), u32::try_from(node.0).ok());
        Job::spawn(executor, move |_| source.level(level?))
    }
    fn locate(&self, id: u64, executor: &BackgroundExecutor) -> Job<Option<Aabb>> {
        let body = self.body.clone();
        Job::spawn(executor, move |_| {
            Some(TopoId::from_id(id).and_then(|id| body.bounds_of(id)))
        })
    }
    fn section(&self, plane: DVec4, executor: &BackgroundExecutor) -> Option<Job<Vec<Vec<DVec3>>>> {
        if self.part != Part::Faces {
            return None;
        }
        let (body, finest) = (self.body.clone(), self.tolerance(self.levels.count - 1).0);
        Some(Job::spawn(executor, move |_| {
            body.section_loops(plane, finest).ok()
        }))
    }
}
