//! A sample streamed source: an implicit octree over a field of points,
//! made as nodes load, so a tree of millions of nodes costs nothing until
//! it is seen. Each node adds points to its ancestors' at twice their
//! density, as a point-cloud octree file would.
use graphite_ui::gpui_kit::BackgroundExecutor;
use graphite_ui_3d::glam::{DVec3, Vec3};
use graphite_ui_3d::{Aabb, Geometry, GeometrySource, NodeId, PointCloud, Refine, SourceNode};
use graphite_ui_view::Job;
use std::sync::Arc;

/// Points each node adds.
pub const NODE_POINTS: usize = 512;

#[derive(Clone, Copy, Debug)]
pub struct Octree {
    pub origin: DVec3,
    pub side: f64,
    pub depth: u32,
}

impl Octree {
    /// Every node in the tree.
    pub fn len(&self) -> u64 {
        (0..=self.depth).map(|level| 8_u64.pow(level)).sum()
    }

    fn id(level: u32, [x, y, z]: [u64; 3]) -> NodeId {
        NodeId(u64::from(level) << 60 | x << 40 | y << 20 | z)
    }

    fn cell(id: NodeId) -> (u32, [u64; 3]) {
        let mask = (1 << 20) - 1;
        (
            (id.0 >> 60) as u32,
            [id.0 >> 40 & mask, id.0 >> 20 & mask, id.0 & mask],
        )
    }

    pub fn node(&self, id: NodeId) -> SourceNode {
        let (level, at) = Self::cell(id);
        let size = self.side / f64::from(1 << level);
        let min = self.origin + DVec3::new(at[0] as f64, at[1] as f64, at[2] as f64) * size;
        SourceNode {
            id,
            bounds: Aabb {
                min,
                max: min + DVec3::splat(size),
            },
            // The spacing its points and its ancestors' leave.
            error: size / (NODE_POINTS as f64).cbrt(),
            refine: Refine::Add,
        }
    }

    pub fn children_of(&self, id: NodeId) -> Vec<SourceNode> {
        let (level, [x, y, z]) = Self::cell(id);
        if level >= self.depth {
            return Vec::new();
        }
        (0..8_u64)
            .map(|octant| {
                [
                    x * 2 + (octant & 1),
                    y * 2 + (octant >> 1 & 1),
                    z * 2 + (octant >> 2),
                ]
            })
            .map(|at| self.node(Self::id(level + 1, at)))
            .collect()
    }

    /// A node's own points, the same each time it loads.
    pub fn points(&self, id: NodeId) -> Geometry {
        let node = self.node(id);
        let size = (node.bounds.max - node.bounds.min).x as f32;
        let mut state = id.0 ^ 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) as f32 / u64::MAX as f32
        };
        let positions: Vec<Vec3> = (0..NODE_POINTS)
            .map(|_| Vec3::new(next(), next(), next()) * size)
            .collect();
        Geometry::Points(Arc::new(
            PointCloud::new(positions).with_origin(node.bounds.min),
        ))
    }
}

impl GeometrySource for Octree {
    fn root(&self) -> SourceNode {
        self.node(Self::id(0, [0; 3]))
    }
    fn children(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
        let tree = *self;
        Job::spawn(executor, move |_| Some(tree.children_of(node)))
    }
    fn load(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
        let tree = *self;
        Job::spawn(executor, move |_| Some(tree.points(node)))
    }
}
