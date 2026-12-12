//! Leaders of callouts and notes: a line from a tip to a knee, then a stub
//! square off the middle of the box side that faces the tip. Pure and
//! deterministic, so the same inputs give the same points everywhere.
use crate::geom::WorldRect;
use glam::DVec2;

/// How much shorter, in item units, the other side's leader must be before
/// a leader leaves the side it is on.
pub const HYSTERESIS: f64 = 8.;
/// A knee dragged within this of the automatic one is automatic.
pub const KNEE_TOLERANCE: f64 = 0.5;

/// A side of a box; y grows downwards, so `Top` is the box's `min.y`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];

    /// The outward unit normal.
    pub fn normal(self) -> DVec2 {
        match self {
            Self::Left => DVec2::NEG_X,
            Self::Right => DVec2::X,
            Self::Top => DVec2::NEG_Y,
            Self::Bottom => DVec2::Y,
        }
    }
    /// The middle of this side of `rect`.
    pub fn middle(self, rect: &WorldRect) -> DVec2 {
        let half = rect.size() / 2.;
        rect.center() + self.normal() * half
    }
    /// The point of a box that stays put while it grows away from a leader
    /// on this side, as a fraction of its size: [`AutoFit::anchor`](crate::AutoFit::anchor).
    pub fn anchor(self) -> DVec2 {
        (self.normal() + DVec2::ONE) / 2.
    }
    /// Whether `point` lies beyond this side's edge, where a leader from
    /// it does not cross the box.
    fn faces(self, rect: &WorldRect, point: DVec2) -> bool {
        match self {
            Self::Left => point.x < rect.min.x,
            Self::Right => point.x > rect.max.x,
            Self::Top => point.y < rect.min.y,
            Self::Bottom => point.y > rect.max.y,
        }
    }
    /// The side facing `point`: top or bottom while it is within the box's
    /// horizontal span, else left or right.
    pub fn facing(rect: &WorldRect, point: DVec2) -> Self {
        if point.x < rect.min.x {
            Self::Left
        } else if point.x > rect.max.x {
            Self::Right
        } else if point.y < rect.center().y {
            Self::Top
        } else {
            Self::Bottom
        }
    }
}

/// Where a leader bends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Knee {
    /// A stub this long off the facing side, usually 1.5 em.
    Auto { stub: f64 },
    /// Where the user put it.
    At(DVec2),
}

impl Knee {
    /// The knee for one dragged to `to`: automatic again when it lands
    /// within [`KNEE_TOLERANCE`] of where routing would put it.
    pub fn dragged(
        to: DVec2,
        stub: f64,
        tip: DVec2,
        text_box: &WorldRect,
        previous: Option<Side>,
    ) -> Self {
        let auto = Self::Auto { stub };
        if route(tip, text_box, auto, previous).knee().distance(to) <= KNEE_TOLERANCE {
            auto
        } else {
            Self::At(to)
        }
    }
}

/// A routed leader: tip, knee, and where it meets the box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leader {
    pub points: [DVec2; 3],
    pub side: Side,
}

impl Leader {
    pub fn tip(&self) -> DVec2 {
        self.points[0]
    }
    pub fn knee(&self) -> DVec2 {
        self.points[1]
    }
    /// Where it meets the box: the middle of `side`.
    pub fn attach(&self) -> DVec2 {
        self.points[2]
    }
    pub fn length(&self) -> f64 {
        self.points[0].distance(self.points[1]) + self.points[1].distance(self.points[2])
    }
}

fn leader(tip: DVec2, text_box: &WorldRect, knee: Knee, side: Side) -> Leader {
    let attach = side.middle(text_box);
    let bend = match knee {
        Knee::Auto { stub } => attach + side.normal() * stub,
        Knee::At(at) => at,
    };
    Leader {
        points: [tip, bend, attach],
        side,
    }
}

/// Routes a leader from `tip` to `text_box`. The side faces the knee when
/// it is pinned, else the tip; `previous`, the side it was on, is kept while
/// it still faces that point and the facing side's leader is not shorter
/// by [`HYSTERESIS`], so a tip moved along a boundary does not flicker.
pub fn route(tip: DVec2, text_box: &WorldRect, knee: Knee, previous: Option<Side>) -> Leader {
    let toward = match knee {
        Knee::Auto { .. } => tip,
        Knee::At(at) => at,
    };
    let facing = leader(tip, text_box, knee, Side::facing(text_box, toward));
    match previous {
        Some(side) if side != facing.side && side.faces(text_box, toward) => {
            let kept = leader(tip, text_box, knee, side);
            if facing.length() <= kept.length() - HYSTERESIS {
                facing
            } else {
                kept
            }
        }
        _ => facing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STUB: f64 = 15.;

    fn text_box() -> WorldRect {
        WorldRect::new(DVec2::new(100., 100.), DVec2::new(200., 140.))
    }

    /// UI-MK-511: the stub leaves the middle of the side facing the tip,
    /// top or bottom while the tip is within the box's span; a pinned knee
    /// stays where it was put and the side faces it.
    #[test]
    fn ui_mk_511_513_a_leader_leaves_the_side_facing_its_tip() {
        let p = DVec2::new;
        // (name, tip, knee, side, knee point)
        let cases = [
            ("left", p(40., 120.), None, Side::Left, p(85., 120.)),
            ("right", p(260., 90.), None, Side::Right, p(215., 120.)),
            ("above", p(120., 20.), None, Side::Top, p(150., 85.)),
            ("below", p(199., 300.), None, Side::Bottom, p(150., 155.)),
            ("above left", p(99., 20.), None, Side::Left, p(85., 120.)),
            (
                "on the span edge",
                p(100., 20.),
                None,
                Side::Top,
                p(150., 85.),
            ),
            (
                "pinned below",
                p(40., 120.),
                Some(p(160., 200.)),
                Side::Bottom,
                p(160., 200.),
            ),
            (
                "pinned right",
                p(40., 120.),
                Some(p(240., 130.)),
                Side::Right,
                p(240., 130.),
            ),
        ];
        for (name, tip, pinned, side, bend) in cases {
            let knee = pinned.map_or(Knee::Auto { stub: STUB }, Knee::At);
            let routed = route(tip, &text_box(), knee, None);
            assert_eq!(routed.side, side, "{name}");
            assert_eq!(
                routed.points,
                [tip, bend, side.middle(&text_box())],
                "{name}"
            );
            assert_eq!(
                routed,
                route(tip, &text_box(), knee, None),
                "{name}: deterministic"
            );
        }
    }

    /// UI-MK-512: a tip swept along the box and back flips side once each
    /// way, the second time only once the other side's leader is 8 shorter.
    #[test]
    fn ui_mk_512_the_side_changes_only_for_a_leader_8_shorter() {
        let knee = Knee::Auto { stub: STUB };
        let rect = text_box();
        let sweep = |xs: &mut dyn Iterator<Item = f64>, start: Side| {
            let mut side = start;
            let mut flips = Vec::new();
            for x in xs {
                let tip = DVec2::new(x, 60.);
                let routed = route(tip, &rect, knee, Some(side));
                if routed.side != side {
                    let other = leader(tip, &rect, knee, side);
                    flips.push((x, other.length() - routed.length()));
                    side = routed.side;
                }
            }
            (side, flips)
        };
        let (side, right) = sweep(&mut (0..=300).map(|x| f64::from(x) * 0.5), Side::Left);
        assert_eq!(side, Side::Top);
        assert_eq!(right.len(), 1, "once rightwards: {right:?}");
        assert_eq!(right[0].0, 100., "the kept side no longer faces the tip");
        let (side, left) = sweep(&mut (0..=300).rev().map(|x| f64::from(x) * 0.5), Side::Top);
        assert_eq!(side, Side::Left);
        assert_eq!(left.len(), 1, "once leftwards: {left:?}");
        let (x, gain) = left[0];
        assert!(gain >= HYSTERESIS, "flipped at {x} for {gain}");
        let before = DVec2::new(x + 0.5, 60.);
        let kept = leader(before, &rect, knee, Side::Top).length();
        let facing = leader(before, &rect, knee, Side::Left).length();
        assert!(kept - facing < HYSTERESIS, "not before it was 8 shorter");
        assert!(x < 100., "the hysteresis lies outside the span: {x}");
    }

    /// UI-MK-513: a knee dragged back within half a point of the automatic
    /// one is automatic again.
    #[test]
    fn ui_mk_513_a_knee_dragged_home_is_automatic() {
        let tip = DVec2::new(40., 120.);
        let auto = Knee::Auto { stub: STUB };
        let home = route(tip, &text_box(), auto, None).knee();
        let cases = [
            (home, auto),
            (home + DVec2::new(0.3, 0.3), auto),
            (
                home + DVec2::new(0.6, 0.),
                Knee::At(home + DVec2::new(0.6, 0.)),
            ),
        ];
        for (to, knee) in cases {
            assert_eq!(
                Knee::dragged(to, STUB, tip, &text_box(), None),
                knee,
                "{to}"
            );
        }
    }
}
