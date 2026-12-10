//! The narrow bridge to the C++ shim: shapes are opaque, results are flat
//! arrays that `body` turns into viewport geometry.
#[cxx::bridge(namespace = "graphite_occt")]
pub(crate) mod bridge {
    /// Triangles per face, in face order; positions are x, y, z triples.
    struct Faces {
        positions: Vec<f64>,
        triangles: Vec<u32>,
        /// The first triangle of each face that has any, and that face.
        starts: Vec<u32>,
        faces: Vec<u32>,
        /// Faces the mesher left without triangles.
        missing: u32,
        /// Faces taken from the cache rather than meshed.
        reused: u32,
    }

    /// Polylines: points as x, y, z triples, `starts` with one more entry
    /// than there are lines, and a face or edge index per line.
    struct Polylines {
        points: Vec<f64>,
        starts: Vec<u32>,
        ids: Vec<u32>,
    }

    struct Extent {
        found: bool,
        min_x: f64,
        min_y: f64,
        min_z: f64,
        max_x: f64,
        max_y: f64,
        max_z: f64,
    }

    unsafe extern "C++" {
        include!("graphite-ui-occt/cpp/shim.h");

        type Shape;
        /// Face triangulations by tolerance, for one body and those made from it.
        type MeshCache;

        fn read_step(path: &str) -> Result<UniquePtr<Shape>>;
        fn read_brep(path: &str) -> Result<UniquePtr<Shape>>;
        fn write_brep(shape: &Shape, path: &str) -> Result<()>;
        fn make_box(x: f64, y: f64, z: f64, dx: f64, dy: f64, dz: f64) -> Result<UniquePtr<Shape>>;
        fn make_cylinder(
            x: f64,
            y: f64,
            z: f64,
            radius: f64,
            height: f64,
        ) -> Result<UniquePtr<Shape>>;
        fn make_sphere(x: f64, y: f64, z: f64, radius: f64) -> Result<UniquePtr<Shape>>;
        /// 0 union, 1 subtract, 2 intersect. `history` gets a quad per link
        /// from a result face to an input face: result face, operand (0 `a`,
        /// 1 `b`), input face, and 0 kept, 1 modified or 2 generated.
        fn boolean(
            a: &Shape,
            b: &Shape,
            op: u8,
            history: &mut Vec<u32>,
        ) -> Result<UniquePtr<Shape>>;
        fn mesh_cache() -> Result<UniquePtr<MeshCache>>;
        /// Copies what `from` holds for faces of `shape` into `into`.
        fn inherit(shape: &Shape, into: Pin<&mut MeshCache>, from: &MeshCache) -> Result<()>;
        /// 0 faces, 1 edges, 2 vertices.
        fn count(shape: &Shape, kind: u8) -> u32;
        /// The whole shape's bounds when `index` is `u32::MAX`.
        fn extent(shape: &Shape, kind: u8, index: u32) -> Extent;
        fn volume(shape: &Shape) -> f64;
        fn is_valid(shape: &Shape) -> bool;
        /// Meshes the faces `cache` has nothing reusable for at this
        /// tolerance, or every face unless `reuse`.
        fn tessellate(
            shape: &Shape,
            cache: Pin<&mut MeshCache>,
            deflection: f64,
            angle: f64,
            reuse: bool,
        ) -> Result<Faces>;
        fn edges(shape: &Shape, deflection: f64, angle: f64) -> Result<Polylines>;
        fn vertices(shape: &Shape) -> Vec<f64>;
        /// The plane `a x + b y + c z + d = 0`; ids are the faces cut.
        fn section(
            shape: &Shape,
            a: f64,
            b: f64,
            c: f64,
            d: f64,
            deflection: f64,
        ) -> Result<Polylines>;
    }
}

// SAFETY: the shim never changes a shape after making it: meshing works on
// a copy and booleans and sections run non-destructively, and OCCT counts
// handle references atomically, so shapes may be shared across threads.
unsafe impl Send for bridge::Shape {}
unsafe impl Sync for bridge::Shape {}
// SAFETY: a cache holds shapes and triangulations, whose handles count
// atomically, and `Body` only reaches it through a mutex.
unsafe impl Send for bridge::MeshCache {}
