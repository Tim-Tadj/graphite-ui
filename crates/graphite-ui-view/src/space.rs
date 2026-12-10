use glam::DVec2;

/// The types one kind of view works in, named once so that tools, controllers,
/// pickers, snaps and hooks are shared between 2D and 3D views.
pub trait ViewSpace: 'static {
    /// What a controller moves: a camera, or a 2D centre and scale.
    type Pose: Clone + 'static;
    /// A world position, in `f64`.
    type Point: Copy + 'static;
    /// What picking returns: an item, a part, an index.
    type Pick: Clone + 'static;
    /// What the view hands tools and hooks: cursor, overlay, picks, jobs, frames.
    type Cx: ?Sized;
}

/// What a controller may ask of the view; it never renders and never reads raw input.
pub trait ViewQueries<S: ViewSpace> {
    /// The frame size in logical pixels.
    fn size(&self) -> DVec2;
    /// The world point under a pixel, if anything is drawn there.
    fn point_at(&self, _screen: DVec2) -> Option<S::Point> {
        None
    }
    /// The corners of everything that can be shown.
    fn bounds(&self) -> Option<[S::Point; 2]> {
        None
    }
    fn selection_center(&self) -> Option<S::Point> {
        None
    }
}
