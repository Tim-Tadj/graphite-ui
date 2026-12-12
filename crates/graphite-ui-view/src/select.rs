use crate::input::Modifiers;
use crate::space::ViewSpace;
use graphite_ui::Selection;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SelectOp {
    Replace,
    Add,
    Toggle,
    Remove,
}

/// What selected: a click, a box dragged from `from` to `to` in pixels, or
/// a lasso pressed at `from` whose pointer is now at `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum SelectGesture {
    Click,
    Box { from: glam::DVec2, to: glam::DVec2 },
    Lasso { from: glam::DVec2, to: glam::DVec2 },
}

/// Which items a box selects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Containment {
    /// Wholly inside the box.
    Inside,
    /// Inside or crossing it.
    Touching,
    /// Dragged rightwards `Inside`, leftwards `Touching`, judged by the
    /// pointer against the press point.
    #[default]
    Directional,
}

impl Containment {
    /// `Inside` or `Touching` for this gesture.
    pub fn resolve(self, gesture: &SelectGesture) -> Self {
        match (self, gesture) {
            (
                Self::Directional,
                SelectGesture::Box { from, to } | SelectGesture::Lasso { from, to },
            ) if to.x < from.x => Self::Touching,
            (Self::Directional, _) => Self::Inside,
            (other, _) => other,
        }
    }
}

/// Maps modifiers and gesture to a [`SelectOp`].
pub trait SelectionPolicy {
    fn op(&self, modifiers: Modifiers, gesture: &SelectGesture) -> SelectOp;
}

/// A table of modifiers to operations, `otherwise` when none matches. The
/// default: Ctrl (Command on macOS) toggles, Shift adds, both remove, a plain
/// click or box replaces.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModifierPolicy {
    pub rules: Vec<(Modifiers, SelectOp)>,
    pub otherwise: SelectOp,
}

impl Default for ModifierPolicy {
    fn default() -> Self {
        let ctrl = Modifiers::SECONDARY;
        Self {
            rules: vec![
                (ctrl, SelectOp::Toggle),
                (Modifiers::SHIFT, SelectOp::Add),
                (ctrl.and(Modifiers::SHIFT), SelectOp::Remove),
            ],
            otherwise: SelectOp::Replace,
        }
    }
}

impl SelectionPolicy for ModifierPolicy {
    fn op(&self, modifiers: Modifiers, _: &SelectGesture) -> SelectOp {
        let rule = self.rules.iter().find(|(m, _)| *m == modifiers);
        rule.map_or(self.otherwise, |(_, op)| *op)
    }
}

/// What every selection store does with hits, so tools stay store-agnostic.
pub trait SelectionOps<K> {
    /// Applies `op` to `hits`; `true` when the selection changed.
    fn apply(&mut self, op: SelectOp, hits: &[K]) -> bool;
    /// Empties it; `true` when anything was selected.
    fn clear_all(&mut self) -> bool;
}

impl<K: Ord + Clone> SelectionOps<K> for Selection<K> {
    fn apply(&mut self, op: SelectOp, hits: &[K]) -> bool {
        let hits: BTreeSet<K> = hits.iter().cloned().collect();
        let rows = self.rows();
        let next: BTreeSet<K> = match op {
            SelectOp::Replace => hits,
            SelectOp::Add => rows.union(&hits).cloned().collect(),
            SelectOp::Remove => rows.difference(&hits).cloned().collect(),
            SelectOp::Toggle => rows.symmetric_difference(&hits).cloned().collect(),
        };
        let changed = &next != rows;
        if changed {
            self.set(next);
        }
        changed
    }
    fn clear_all(&mut self) -> bool {
        let had = !self.is_empty();
        self.clear();
        had
    }
}

/// Something under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct PickCandidate<P> {
    pub pick: P,
    /// Pixels from the pointer.
    pub distance: f64,
    /// Nearer the viewer is smaller: depth in 3D, reversed stacking order in 2D.
    pub depth: f64,
}

/// Chooses among the candidates near the pointer.
pub trait PickPolicy<S: ViewSpace> {
    /// Pixels around the pointer that count.
    fn radius(&self) -> f64;
    fn choose<'a>(
        &self,
        candidates: &'a [PickCandidate<S::Pick>],
    ) -> Option<&'a PickCandidate<S::Pick>>;
}

/// The nearest to the pointer within `radius`, then the topmost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearestPick {
    pub radius: f64,
}

impl Default for NearestPick {
    fn default() -> Self {
        Self { radius: 6. }
    }
}

impl<S: ViewSpace> PickPolicy<S> for NearestPick {
    fn radius(&self) -> f64 {
        self.radius
    }
    fn choose<'a>(
        &self,
        candidates: &'a [PickCandidate<S::Pick>],
    ) -> Option<&'a PickCandidate<S::Pick>> {
        candidates
            .iter()
            .filter(|c| c.distance <= self.radius)
            .min_by(|a, b| {
                a.distance
                    .total_cmp(&b.distance)
                    .then(a.depth.total_cmp(&b.depth))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec2;

    #[test]
    fn modifiers_choose_the_operation_and_ops_apply() {
        let policy = ModifierPolicy::default();
        let ctrl = Modifiers::SECONDARY;
        for (modifiers, op, expected) in [
            (Modifiers::NONE, SelectOp::Replace, vec![2, 3, 4]),
            (Modifiers::SHIFT, SelectOp::Add, vec![1, 2, 3, 4]),
            (ctrl, SelectOp::Toggle, vec![1, 3, 4]),
            (ctrl.and(Modifiers::SHIFT), SelectOp::Remove, vec![1]),
            (Modifiers::ALT, SelectOp::Replace, vec![2, 3, 4]),
        ] {
            assert_eq!(
                policy.op(modifiers, &SelectGesture::Click),
                op,
                "{modifiers:?}"
            );
            let mut selection = Selection::default();
            selection.set(BTreeSet::from([1, 2]));
            assert!(selection.apply(op, &[2, 3, 4]));
            assert_eq!(
                selection.rows().iter().copied().collect::<Vec<_>>(),
                expected,
                "{op:?}"
            );
        }
        let mut selection: Selection<i32> = Selection::default();
        assert!(
            !selection.apply(SelectOp::Remove, &[1]),
            "no change reported"
        );
        assert!(!selection.clear_all());
    }

    #[test]
    fn containment_follows_the_drag_direction() {
        let right = SelectGesture::Box {
            from: DVec2::ZERO,
            to: DVec2::new(5., 5.),
        };
        let left = SelectGesture::Box {
            from: DVec2::ZERO,
            to: DVec2::new(-5., 5.),
        };
        let lasso_left = SelectGesture::Lasso {
            from: DVec2::ZERO,
            to: DVec2::new(-1., 9.),
        };
        for (containment, gesture, expected) in [
            (Containment::Directional, right, Containment::Inside),
            (Containment::Directional, left, Containment::Touching),
            (Containment::Directional, lasso_left, Containment::Touching),
            (
                Containment::Directional,
                SelectGesture::Click,
                Containment::Inside,
            ),
            (Containment::Inside, left, Containment::Inside),
            (Containment::Touching, right, Containment::Touching),
        ] {
            assert_eq!(containment.resolve(&gesture), expected);
        }
    }

    #[test]
    fn the_nearest_pick_then_the_topmost_wins() {
        struct S;
        impl ViewSpace for S {
            type Pose = ();
            type Point = DVec2;
            type Pick = char;
            type Cx = ();
        }
        let c = |pick, distance, depth| PickCandidate {
            pick,
            distance,
            depth,
        };
        for (candidates, expected) in [
            (vec![c('a', 3., 1.), c('b', 1., 9.)], Some('b')),
            (vec![c('a', 2., 5.), c('b', 2., 1.)], Some('b')),
            (vec![c('a', 7., 0.)], None),
            (vec![], None),
        ] {
            let chosen = PickPolicy::<S>::choose(&NearestPick::default(), &candidates);
            assert_eq!(chosen.map(|c| c.pick), expected);
        }
    }
}
