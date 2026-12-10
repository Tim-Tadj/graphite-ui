//! Saved views as plain data, captured from a viewport and applied with an
//! eased flight.
use crate::camera::Camera;
use crate::scene::LayerId;
use crate::section::Section;

/// A named view: where the camera is, the clock time, the sections and the
/// layers hidden. Applying it shows every other layer.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Bookmark {
    pub name: String,
    pub camera: Camera,
    /// For an application that animates its scene; the viewport keeps no time.
    pub time: Option<f64>,
    pub sections: Vec<Section>,
    pub hidden: Vec<LayerId>,
}

impl Bookmark {
    pub fn new(name: impl Into<String>, camera: Camera) -> Self {
        Self {
            name: name.into(),
            camera,
            ..Self::default()
        }
    }
    pub fn time(mut self, time: f64) -> Self {
        self.time = Some(time);
        self
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;
    use crate::section::Keep;
    use glam::DVec3;

    #[test]
    fn a_bookmark_survives_json() {
        let camera = Camera::look_at(DVec3::new(500_000.25, 6e6, 30.), DVec3::ZERO, DVec3::Z);
        let mut bookmark = Bookmark::new("north wall", camera).time(12.5);
        bookmark.sections = vec![
            Section::plane(DVec3::ZERO, DVec3::X),
            Section::aabb(
                crate::scene::Aabb::from_points([DVec3::ZERO, DVec3::ONE]),
                Keep::Outside,
            ),
        ];
        bookmark.hidden = vec![LayerId(3)];
        let json = serde_json::to_string(&bookmark).unwrap();
        assert_eq!(serde_json::from_str::<Bookmark>(&json).unwrap(), bookmark);
    }
}
