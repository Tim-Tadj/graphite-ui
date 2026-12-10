//! Sections: planes and boxes that cut layers open. The planner resolves a
//! scene's sections to at most [`MAX_PLANES`] eye-relative planes, culls
//! chunks they remove and frees chunks they keep whole; both renderers keep
//! what passes the same test per fragment, point and step along a line.
use crate::scene::Aabb;
use glam::{DAffine3, DQuat, DVec3, DVec4, Vec3, Vec4};

/// The most planes a scene's sections resolve to; a box takes six.
pub const MAX_PLANES: usize = 8;

/// Which part of a box a section keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Keep {
    #[default]
    Inside,
    Outside,
}

/// A cut through the scene, in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Section {
    /// Keeps the side `normal` points to.
    Plane { point: DVec3, normal: DVec3 },
    /// An oriented box: its centre, half its size along each of its axes,
    /// and how those axes are turned from the world's.
    Box {
        center: DVec3,
        half: DVec3,
        rotation: DQuat,
        keep: Keep,
    },
}

impl Section {
    pub fn plane(point: DVec3, normal: DVec3) -> Self {
        Self::Plane {
            point,
            normal: normal.normalize_or(DVec3::Z),
        }
    }
    /// The axis-aligned box `bounds`.
    pub fn aabb(bounds: Aabb, keep: Keep) -> Self {
        Self::Box {
            center: bounds.center(),
            half: (bounds.max - bounds.min) * 0.5,
            rotation: DQuat::IDENTITY,
            keep,
        }
    }

    /// The planes its cut faces lie on, each positive on the side the cut
    /// keeps, where a cap is lifted to.
    pub(crate) fn cap_planes(&self) -> Vec<DVec4> {
        let flip = matches!(
            self,
            Self::Box {
                keep: Keep::Outside,
                ..
            }
        );
        let planes = self.planes();
        if flip {
            planes.into_iter().map(|plane| -plane).collect()
        } else {
            planes
        }
    }

    /// Its planes as `normal, -normal·point`, each positive on the side it
    /// keeps; a box's face inwards.
    fn planes(&self) -> Vec<DVec4> {
        let plane = |point: DVec3, normal: DVec3| normal.extend(-normal.dot(point));
        match *self {
            Self::Plane { point, normal } => vec![plane(point, normal)],
            Self::Box {
                center,
                half,
                rotation,
                ..
            } => (0..3)
                .flat_map(|axis| {
                    let normal = rotation * DVec3::AXES[axis];
                    let reach = normal * half[axis];
                    [
                        plane(center - reach, normal),
                        plane(center + reach, -normal),
                    ]
                })
                .collect(),
        }
    }
}

/// A scene's sections resolved for one frame: eye-relative planes, kept
/// where `normal·p + d ≥ 0`, except that the planes in `outside` belong to a
/// box keeping its outside, which removes only what is inside all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cuts {
    pub planes: [DVec4; MAX_PLANES],
    pub count: usize,
    pub outside: u8,
}

impl Cuts {
    /// The cuts of `sections` seen from `eye`, and how many sections did
    /// not fit: planes past [`MAX_PLANES`], or a second box keeping its
    /// outside.
    pub(crate) fn resolve(sections: &[Section], eye: DVec3) -> (Self, usize) {
        let (mut cuts, mut left) = (Self::default(), 0);
        for section in sections {
            let planes = section.planes();
            let outside = matches!(
                section,
                Section::Box {
                    keep: Keep::Outside,
                    ..
                }
            );
            if cuts.count + planes.len() > MAX_PLANES || (outside && cuts.outside != 0) {
                left += 1;
                continue;
            }
            for plane in planes {
                if outside {
                    cuts.outside |= 1 << cuts.count;
                }
                let shift = plane.truncate().dot(eye) + plane.w;
                cuts.planes[cuts.count] = plane.truncate().extend(shift);
                cuts.count += 1;
            }
        }
        (cuts, left)
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Whether the cuts keep the eye-relative point `at`.
    pub(crate) fn keeps(&self, at: DVec3) -> bool {
        let mut inside_box = self.outside != 0;
        for (index, plane) in self.planes[..self.count].iter().enumerate() {
            let on = plane.truncate().dot(at) + plane.w >= 0.;
            if self.outside >> index & 1 == 1 {
                inside_box &= on;
            } else if !on {
                return false;
            }
        }
        !inside_box
    }

    /// Whether a box of eye-relative `corners` is removed whole, and
    /// whether it is kept whole.
    pub(crate) fn classify(&self, corners: &[DVec3; 8]) -> (bool, bool) {
        let mut inside_box = self.outside != 0;
        let (mut removed, mut kept, mut freed) = (false, true, self.outside == 0);
        for (index, plane) in self.planes[..self.count].iter().enumerate() {
            let side = |c: &DVec3| plane.truncate().dot(*c) + plane.w;
            let all_in = corners.iter().all(|c| side(c) >= 0.);
            let all_out = corners.iter().all(|c| side(c) < 0.);
            if self.outside >> index & 1 == 1 {
                inside_box &= all_in;
                freed |= all_out;
            } else {
                removed |= all_out;
                kept &= all_in;
            }
        }
        (removed || inside_box, kept && freed && !removed)
    }

    /// The cuts in the offsets of an item placed by `eye_relative`.
    pub(crate) fn local(&self, eye_relative: DAffine3) -> LocalCuts {
        let mut planes = [Vec4::ZERO; MAX_PLANES];
        for (local, plane) in planes.iter_mut().zip(&self.planes[..self.count]) {
            let normal = plane.truncate();
            let turned = eye_relative.matrix3.transpose() * normal;
            *local = turned
                .as_vec3()
                .extend((normal.dot(eye_relative.translation) + plane.w) as f32);
        }
        LocalCuts {
            planes,
            count: self.count,
            outside: u32::from(self.outside),
        }
    }
}

/// Cuts in an item's own offsets, as renderers test them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LocalCuts {
    pub(crate) planes: [Vec4; MAX_PLANES],
    pub(crate) count: usize,
    pub(crate) outside: u32,
}

impl LocalCuts {
    /// Whether the cut keeps a point whose value for plane `i` is
    /// `value(i)`.
    #[inline(always)]
    pub(crate) fn keeps_by(&self, value: impl Fn(usize) -> f32) -> bool {
        let mut inside_box = self.outside != 0;
        for index in 0..self.count {
            let on = value(index) >= 0.;
            if self.outside >> index & 1 == 1 {
                inside_box &= on;
            } else if !on {
                return false;
            }
        }
        !inside_box
    }
    #[inline(always)]
    pub(crate) fn keeps(&self, local: Vec3) -> bool {
        let planes = &self.planes;
        self.count == 0 || self.keeps_by(|i| planes[i].truncate().dot(local) + planes[i].w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_keep_their_side_and_classify_boxes() {
        let unit = Aabb {
            min: DVec3::splat(-1.),
            max: DVec3::splat(1.),
        };
        let eye = DVec3::new(500_000., 6_000_000., 10.);
        let cube = |at: DVec3| {
            Aabb {
                min: at - 0.25,
                max: at + 0.25,
            }
            .corners()
            .map(|c| c - eye)
        };
        let half = Section::plane(eye, DVec3::X);
        let inside = Section::aabb(
            unit.transformed(DAffine3::from_translation(eye)),
            Keep::Inside,
        );
        let outside = Section::aabb(
            unit.transformed(DAffine3::from_translation(eye)),
            Keep::Outside,
        );
        for (sections, at, keeps, class) in [
            (vec![half], DVec3::X, true, (false, true)),
            (vec![half], -DVec3::X, false, (true, false)),
            (vec![half], DVec3::ZERO, true, (false, false)),
            (vec![inside], DVec3::ZERO, true, (false, true)),
            (vec![inside], DVec3::X * 3., false, (true, false)),
            (vec![outside], DVec3::ZERO, false, (true, false)),
            (vec![outside], DVec3::Y * 3., true, (false, true)),
            (
                vec![half, outside],
                DVec3::new(0.5, 3., 0.),
                true,
                (false, true),
            ),
        ] {
            let (cuts, left) = Cuts::resolve(&sections, eye);
            assert_eq!(left, 0);
            let local = cuts.local(DAffine3::IDENTITY);
            let case = format!("{sections:?} at {at}");
            assert_eq!(local.keeps(at.as_vec3()), keeps, "{case}");
            assert_eq!(cuts.classify(&cube(eye + at)), class, "{case}");
        }
        let (_, left) = Cuts::resolve(&[inside, outside, half], eye);
        assert_eq!(left, 1, "a second box overflows eight planes");
    }
}
