//! An undo stack that only orders and calls the application's closures: the
//! application owns the data and applies each change itself. Kit's
//! `UndoHistory` is not wrapped because it keeps unlabelled items with no way
//! to list steps, jump to one, merge by key or mark a saved point.
use crate::strings::Text;
use crate::{Command, Glyph};
use gpui_kit::{App, Context, Entity, EventEmitter, SharedString, Window};
use std::rc::Rc;

type Op = Rc<dyn Fn(&mut Window, &mut App)>;
type Active = Rc<dyn Fn(&Window, &App) -> Option<Entity<UndoStack>>>;

/// One change the application has made and how to take it back and redo it.
#[derive(Clone)]
pub struct Edit {
    label: SharedString,
    undo: Op,
    redo: Op,
    merge: Option<SharedString>,
}

impl Edit {
    pub fn new(
        label: impl Into<SharedString>,
        undo: impl Fn(&mut Window, &mut App) + 'static,
        redo: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            undo: Rc::new(undo),
            redo: Rc::new(redo),
            merge: None,
        }
    }

    /// Folds this edit into the step before it when that step has the same key
    /// and nothing but pushes happened since, so typing is one step. Undo then
    /// reverses every folded edit, newest first.
    pub fn merge_key(mut self, key: impl Into<SharedString>) -> Self {
        self.merge = Some(key.into());
        self
    }
}

struct Step {
    label: SharedString,
    merge: Option<SharedString>,
    edits: Vec<Edit>,
}

/// Sent when a step, the position or the saved mark changed.
pub enum UndoEvent {
    Changed,
}

/// The steps taken, the position among them and which position was saved.
pub struct UndoStack {
    steps: Vec<Step>,
    done: usize,
    clean: Option<usize>,
    limit: usize,
    group: Option<Step>,
    replaying: bool,
    can_merge: bool,
}

impl EventEmitter<UndoEvent> for UndoStack {}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new()
    }
}

impl UndoStack {
    /// Empty and clean, keeping up to 100 steps.
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            done: 0,
            clean: Some(0),
            limit: 100,
            group: None,
            replaying: false,
            can_merge: false,
        }
    }

    /// Keeps at most `steps` steps; the oldest are dropped, and with them the
    /// saved mark if it pointed before the first one left.
    pub fn limit(mut self, steps: usize) -> Self {
        self.limit = steps;
        self
    }

    /// Records a change the application has already made; redo steps are
    /// dropped. Inside [`Self::transaction`] it joins that step. Ignored while
    /// an undo or redo is running, so an operation may call code that pushes.
    pub fn push(&mut self, edit: Edit, cx: &mut Context<Self>) {
        if self.replaying {
            return;
        }
        match &mut self.group {
            Some(group) => group.edits.push(edit),
            None => {
                let step = Step {
                    label: edit.label.clone(),
                    merge: edit.merge.clone(),
                    edits: vec![edit],
                };
                self.commit(step, cx);
            }
        }
    }

    /// Edits pushed by `f` become one step named `label`; one that pushes
    /// nothing records nothing, and a nested one joins the outer.
    pub fn transaction<R>(
        &mut self,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>) -> R,
    ) -> R {
        let outer = self.group.is_none() && !self.replaying;
        if outer {
            self.group = Some(Step {
                label: label.into(),
                merge: None,
                edits: Vec::new(),
            });
        }
        let result = f(self, cx);
        if let Some(step) = self.group.take().filter(|_| outer)
            && !step.edits.is_empty()
        {
            self.commit(step, cx);
        }
        result
    }

    fn commit(&mut self, step: Step, cx: &mut Context<Self>) {
        self.steps.truncate(self.done);
        if self.clean.is_some_and(|clean| clean > self.done) {
            self.clean = None;
        }
        let key = step.merge.clone();
        let folds = self.can_merge
            && key.is_some()
            && self.clean != Some(self.done)
            && self.steps.last().is_some_and(|last| last.merge == key);
        match self.steps.last_mut().filter(|_| folds) {
            Some(last) => {
                last.label = step.label;
                last.edits.extend(step.edits);
            }
            None => {
                self.steps.push(step);
                self.done += 1;
                while self.steps.len() > self.limit {
                    self.steps.remove(0);
                    self.done = self.done.saturating_sub(1);
                    self.clean = self.clean.and_then(|clean| clean.checked_sub(1));
                }
            }
        }
        self.can_merge = key.is_some();
        self.changed(cx);
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.emit(UndoEvent::Changed);
        cx.notify();
    }

    /// Undoes the latest step; `false` when there is none.
    pub fn undo(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> bool {
        let to = this.read(cx).done.checked_sub(1);
        to.is_some_and(|to| Self::jump(this, to, window, cx))
    }

    /// Redoes the step after the position; `false` when there is none.
    pub fn redo(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> bool {
        let to = this.read(cx).done + 1;
        Self::jump(this, to, window, cx)
    }

    /// Moves to `position` steps taken (0 is before the first step), undoing
    /// or redoing every step between; `false` when already there or out of
    /// range.
    pub fn jump(this: &Entity<Self>, position: usize, window: &mut Window, cx: &mut App) -> bool {
        let ops = this.update(cx, |stack, _| stack.travel(position));
        let Some(ops) = ops else { return false };
        for op in ops {
            op(window, cx);
        }
        this.update(cx, |stack, cx| {
            stack.replaying = false;
            stack.changed(cx);
        });
        true
    }

    fn travel(&mut self, to: usize) -> Option<Vec<Op>> {
        if to == self.done || to > self.steps.len() || self.replaying || self.group.is_some() {
            return None;
        }
        let ops = if to < self.done {
            let undone = self.steps[to..self.done].iter().rev();
            let edits = undone.flat_map(|step| step.edits.iter().rev());
            edits.map(|edit| edit.undo.clone()).collect()
        } else {
            let redone = self.steps[self.done..to].iter();
            let edits = redone.flat_map(|step| step.edits.iter());
            edits.map(|edit| edit.redo.clone()).collect()
        };
        self.done = to;
        self.replaying = true;
        self.can_merge = false;
        Some(ops)
    }

    /// Marks the current position as saved.
    pub fn mark_clean(&mut self, cx: &mut Context<Self>) {
        self.clean = Some(self.done);
        self.can_merge = false;
        self.changed(cx);
    }

    /// Whether the position differs from the saved one; once the saved
    /// position can no longer be reached it stays dirty until `mark_clean`.
    pub fn is_dirty(&self) -> bool {
        self.clean != Some(self.done)
    }

    /// Forgets every step and marks the empty stack saved, for a document just
    /// opened.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.steps.clear();
        self.done = 0;
        self.clean = Some(0);
        self.can_merge = false;
        self.changed(cx);
    }

    pub fn can_undo(&self) -> bool {
        self.done > 0
    }

    pub fn can_redo(&self) -> bool {
        self.done < self.steps.len()
    }

    /// The label of the step undo would reverse.
    pub fn undo_label(&self) -> Option<&SharedString> {
        self.steps.get(self.done.checked_sub(1)?).map(|s| &s.label)
    }

    /// The label of the step redo would apply.
    pub fn redo_label(&self) -> Option<&SharedString> {
        self.steps.get(self.done).map(|s| &s.label)
    }

    /// Every step's label, oldest first.
    pub fn labels(&self) -> impl Iterator<Item = &SharedString> {
        self.steps.iter().map(|step| &step.label)
    }

    /// How many steps are taken: 0 is before the first.
    pub fn position(&self) -> usize {
        self.done
    }

    /// `edit.undo` (Ctrl+Z, Cmd+Z on macOS) and `edit.redo` (Ctrl+Y and
    /// Ctrl+Shift+Z; Cmd+Shift+Z on macOS) for
    /// [`Commands::register_in`](crate::Commands::register_in). Labels read
    /// "Undo Move" and "Redo Move", and they are disabled with nothing to do.
    /// `active` names the stack they act on, so one registration serves an
    /// app-wide stack or the stack of the focused document, and `None`
    /// disables them.
    pub fn commands(
        active: impl Fn(&Window, &App) -> Option<Entity<UndoStack>> + 'static,
    ) -> Vec<Command> {
        let active: Active = Rc::new(active);
        let ways = [
            Way {
                id: "edit.undo",
                keys: &["secondary-z"],
                glyph: Glyph::Undo,
                plain: Text::Undo,
                named: Text::UndoStep,
                can: UndoStack::can_undo,
                label: UndoStack::undo_label,
                run: UndoStack::undo,
            },
            Way {
                id: "edit.redo",
                keys: if cfg!(target_os = "macos") {
                    &["secondary-shift-z"]
                } else {
                    &["ctrl-y", "secondary-shift-z"]
                },
                glyph: Glyph::Redo,
                plain: Text::Redo,
                named: Text::RedoStep,
                can: UndoStack::can_redo,
                label: UndoStack::redo_label,
                run: UndoStack::redo,
            },
        ];
        ways.into_iter()
            .map(|way| {
                let (on_label, on_state, on_run) = (active.clone(), active.clone(), active.clone());
                let Way { plain, named, .. } = way;
                Command::new(way.id, plain.get())
                    .icon(way.glyph)
                    .shortcuts(way.keys.iter().copied())
                    .label_when(move |window, cx| {
                        let stack = on_label(window, cx);
                        let step = stack.and_then(|stack| (way.label)(stack.read(cx)).cloned());
                        match step {
                            Some(step) => named.fill(&[("step", &step)]),
                            None => plain.get(),
                        }
                    })
                    .enabled_when(move |window, cx| {
                        on_state(window, cx).is_some_and(|stack| (way.can)(stack.read(cx)))
                    })
                    .on_run(move |window, cx| {
                        if let Some(stack) = on_run(window, cx) {
                            (way.run)(&stack, window, cx);
                        }
                    })
            })
            .collect()
    }
}

/// What differs between `edit.undo` and `edit.redo`.
#[derive(Clone, Copy)]
struct Way {
    id: &'static str,
    keys: &'static [&'static str],
    glyph: Glyph,
    plain: Text,
    named: Text,
    can: fn(&UndoStack) -> bool,
    label: fn(&UndoStack) -> Option<&SharedString>,
    run: fn(&Entity<UndoStack>, &mut Window, &mut App) -> bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Commands;
    use gpui_kit::{AppContext, IntoElement, Render, TestAppContext, div};
    use std::cell::RefCell;

    struct Blank;
    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    type Log = Rc<RefCell<Vec<String>>>;
    /// Name, limit, script, calls, step labels, position, dirty.
    type Case = (
        &'static str,
        usize,
        &'static [Do],
        &'static [&'static str],
        &'static [&'static str],
        usize,
        bool,
    );

    enum Do {
        Push(&'static str),
        Merge(&'static str, &'static str),
        Group(&'static str, &'static [&'static str]),
        Undo,
        Redo,
        Jump(usize),
        Clean,
    }
    use Do::*;

    fn edit(label: &'static str, log: &Log) -> Edit {
        let (undone, redone) = (log.clone(), log.clone());
        Edit::new(
            label,
            move |_, _| undone.borrow_mut().push(format!("undo {label}")),
            move |_, _| redone.borrow_mut().push(format!("redo {label}")),
        )
    }

    #[gpui_kit::test]
    fn the_stack_orders_merges_groups_limits_and_marks_saved(cx: &mut TestAppContext) {
        let (_, window) = cx.add_window_view(|_, _| Blank);
        let cases: [Case; 12] = [
            (
                "undo and redo",
                100,
                &[Push("a"), Push("b"), Undo, Redo, Undo, Undo, Undo, Redo],
                &["undo b", "redo b", "undo b", "undo a", "redo a"],
                &["a", "b"],
                1,
                true,
            ),
            (
                "a push drops the redo steps",
                100,
                &[Push("a"), Push("b"), Undo, Push("c"), Redo],
                &["undo b"],
                &["a", "c"],
                2,
                true,
            ),
            (
                "one key is one step, undone newest first",
                100,
                &[Merge("a", "k"), Merge("b", "k"), Undo],
                &["undo b", "undo a"],
                &["b"],
                0,
                false,
            ),
            (
                "another key or a plain push starts a step",
                100,
                &[Merge("a", "k"), Merge("b", "j"), Push("c"), Merge("d", "j")],
                &[],
                &["a", "b", "c", "d"],
                4,
                true,
            ),
            (
                "undo and redo end merging",
                100,
                &[Merge("a", "k"), Undo, Redo, Merge("b", "k")],
                &["undo a", "redo a"],
                &["a", "b"],
                2,
                true,
            ),
            (
                "the saved step is not extended",
                100,
                &[Merge("a", "k"), Clean, Merge("b", "k")],
                &[],
                &["a", "b"],
                2,
                true,
            ),
            (
                "a transaction is one step",
                100,
                &[Group("g", &["a", "b", "c"]), Group("none", &[]), Undo, Redo],
                &["undo c", "undo b", "undo a", "redo a", "redo b", "redo c"],
                &["g"],
                1,
                true,
            ),
            (
                "the depth limit drops the oldest",
                2,
                &[Push("a"), Push("b"), Push("c"), Undo, Undo, Undo],
                &["undo c", "undo b"],
                &["b", "c"],
                0,
                true,
            ),
            (
                "jump goes back and forward",
                100,
                &[Push("a"), Push("b"), Push("c"), Jump(0), Jump(2), Jump(9)],
                &["undo c", "undo b", "undo a", "redo a", "redo b"],
                &["a", "b", "c"],
                2,
                true,
            ),
            (
                "clean again after undo and redo",
                100,
                &[Push("a"), Clean, Push("b"), Undo],
                &["undo b"],
                &["a", "b"],
                1,
                false,
            ),
            (
                "dirty when undone past the saved step",
                100,
                &[Push("a"), Clean, Undo],
                &["undo a"],
                &["a"],
                0,
                true,
            ),
            (
                "dirty for good once the saved step is dropped",
                100,
                &[
                    Push("a"),
                    Push("b"),
                    Clean,
                    Undo,
                    Push("c"),
                    Undo,
                    Redo,
                    Undo,
                ],
                &["undo b", "undo c", "redo c", "undo c"],
                &["a", "c"],
                1,
                true,
            ),
        ];
        for (name, limit, script, expected, labels, position, dirty) in cases {
            let log = Log::default();
            let stack = window.update(|_, cx| cx.new(|_| UndoStack::new().limit(limit)));
            window.update(|window, cx| {
                for step in script {
                    let log = &log;
                    stack.update(cx, |stack, cx| match step {
                        Push(label) => stack.push(edit(label, log), cx),
                        Merge(label, key) => stack.push(edit(label, log).merge_key(*key), cx),
                        Group(label, edits) => stack.transaction(*label, cx, |stack, cx| {
                            edits.iter().for_each(|e| stack.push(edit(e, log), cx))
                        }),
                        Clean => stack.mark_clean(cx),
                        _ => {}
                    });
                    match step {
                        Undo => drop(UndoStack::undo(&stack, window, cx)),
                        Redo => drop(UndoStack::redo(&stack, window, cx)),
                        Jump(to) => drop(UndoStack::jump(&stack, *to, window, cx)),
                        _ => {}
                    }
                }
                let stack = stack.read(cx);
                let found: Vec<&str> = stack.labels().map(|l| l.as_ref()).collect();
                assert_eq!(found, labels, "{name}: steps");
                assert_eq!(stack.position(), position, "{name}: position");
                assert_eq!(stack.is_dirty(), dirty, "{name}: dirty");
            });
            assert_eq!(*log.borrow(), expected, "{name}: calls");
        }
    }

    #[gpui_kit::test]
    fn the_commands_follow_the_stack(cx: &mut TestAppContext) {
        let (_, window) = cx.add_window_view(|_, _| Blank);
        let log = Log::default();
        let stack = window.update(|_, cx| cx.new(|_| UndoStack::new()));
        let shared = stack.clone();
        let _commands = window.update(|window, cx| {
            let commands = UndoStack::commands(move |_, _| Some(shared.clone()));
            Commands::register_in(window, commands, cx)
        });
        let shown = |window: &mut gpui_kit::VisualTestContext| {
            window.update(|window, cx| {
                ["edit.undo", "edit.redo"].map(|id| {
                    let command = Commands::get(id, window, cx).unwrap();
                    let state = Commands::state(id, None, window, cx).unwrap();
                    (command.label().to_string(), state.enabled)
                })
            })
        };
        let keys = window.update(|window, cx| {
            ["edit.undo", "edit.redo"].map(|id| {
                let command = Commands::get(id, window, cx).unwrap();
                command.all_shortcut_keys().to_vec()
            })
        });
        let expected: [&[&str]; 2] = if cfg!(target_os = "macos") {
            [&["secondary-z"], &["secondary-shift-z"]]
        } else {
            [&["secondary-z"], &["ctrl-y", "secondary-shift-z"]]
        };
        assert_eq!(keys, expected);
        assert_eq!(
            shown(window),
            [("Undo".into(), false), ("Redo".into(), false)]
        );
        window.update(|_, cx| stack.update(cx, |s, cx| s.push(edit("Move", &log), cx)));
        assert_eq!(
            shown(window),
            [("Undo Move".into(), true), ("Redo".into(), false)]
        );
        window.update(|window, cx| assert!(Commands::run("edit.undo", window, cx)));
        assert_eq!(
            shown(window),
            [("Undo".into(), false), ("Redo Move".into(), true)]
        );
        window.update(|window, cx| assert!(Commands::run("edit.redo", window, cx)));
        assert_eq!(*log.borrow(), ["undo Move", "redo Move"]);
    }
}
