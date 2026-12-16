use super::*;
use crate::commands::ids;
use crate::draw::Join;
use crate::edit::{EditKind, EditRequest};
use crate::geom::WorldRect;
use crate::item::{Item, ItemId, Part};
use crate::layer::{CanvasLayer, ItemOp, LayerId, LayerProps, Placement};
use crate::plan::LayerEntry;
use crate::segments::{Placed, SegmentIndex};
use crate::state::{CanvasEvent, ItemKey, Link, Pick};
use crate::tools::{PanTool, PointTool, ZoomTool};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{App, Context, SharedString};
use graphite_ui::strings::Text;
use graphite_ui::{CommandState, Edit};
use graphite_ui_view::{Action, CancelStep, Flow, Phase, SelectOp, ToolEvent, ViewInput, actions};
use std::rc::Rc;
use std::sync::Arc;

impl CanvasView {
    /// Runs a command of [`commands`](crate::commands) by id; `false` for
    /// one it does not know. Undo and redo need a window and run through
    /// [`RunCommand`].
    pub fn run_command(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        // A shortcut wins the key before the canvas sees it, so the tool is
        // offered what the command's usual key means to a gesture.
        let none = graphite_ui_view::Modifiers::NONE;
        let key = match id {
            ids::ACTIVATE | ids::EDIT_TEXT => Some(("enter", none)),
            ids::DELETE => Some(("backspace", none)),
            ids::NEXT => Some(("tab", none)),
            ids::PREVIOUS => Some(("tab", graphite_ui_view::Modifiers::SHIFT)),
            actions::CANCEL => Some(("escape", none)),
            _ => None,
        };
        // An open prompt holds these keys; a typed entry the tool's.
        if let Some((key, modifiers)) = key
            && (self.prompt_key(key, cx) || key != "escape" && self.tool_key(key, modifiers, cx))
        {
            return true;
        }
        let size = self.state.size;
        let keys: Vec<ItemKey> = self.state.selection.rows().iter().copied().collect();
        let nudge = |x: f64, y: f64, far: bool| Some((DVec2::new(x, y), far));
        let step = match id {
            ids::NUDGE_LEFT => nudge(-1., 0., false),
            ids::NUDGE_RIGHT => nudge(1., 0., false),
            ids::NUDGE_UP => nudge(0., -1., false),
            ids::NUDGE_DOWN => nudge(0., 1., false),
            ids::NUDGE_LEFT_FAR => nudge(-1., 0., true),
            ids::NUDGE_RIGHT_FAR => nudge(1., 0., true),
            ids::NUDGE_UP_FAR => nudge(0., -1., true),
            ids::NUDGE_DOWN_FAR => nudge(0., 1., true),
            _ => None,
        };
        if let Some((dir, far)) = step {
            let editable = keys.iter().all(|k| self.state.is_editable(*k));
            if keys.is_empty() || !editable {
                return true;
            }
            let by = self.state.nudge_offset(dir, far);
            let request = EditRequest::new(keys, EditKind::Move(by), Text::CanvasNudge.get())
                .merge("canvas.nudge");
            self.state.request_edit(request);
            self.flush(cx);
            return true;
        }
        match id {
            actions::FIT => self.fit(cx),
            ids::TOOL_SELECT => {
                self.commit_text_edit(cx);
                self.put_away_tools();
                self.flush(cx);
            }
            actions::CANCEL => {
                self.cancel(cx);
            }
            actions::FIT_SELECTION => self.fit_items(&keys, cx),
            actions::TOGGLE_SNAP => {
                self.state.snap_enabled = !self.state.snap_enabled;
                cx.notify();
            }
            ids::SELECT_ALL => {
                let all = self.state.region(
                    WorldRect::new(DVec2::splat(-f64::MAX), DVec2::splat(f64::MAX)),
                    graphite_ui_view::Containment::Touching,
                );
                self.state.select(SelectOp::Replace, &all);
                self.flush(cx);
            }
            ids::DELETE | ids::DUPLICATE if !keys.is_empty() => {
                let kind = if id == ids::DELETE {
                    EditKind::Delete
                } else {
                    EditKind::Duplicate(self.state.nudge_offset(DVec2::ONE, true))
                };
                let label = if id == ids::DELETE {
                    Text::CanvasDelete
                } else {
                    Text::CanvasDuplicate
                };
                self.state
                    .request_edit(EditRequest::new(keys, kind, label.get()));
                self.flush(cx);
            }
            ids::DELETE | ids::DUPLICATE => {}
            ids::NEXT | ids::PREVIOUS => self.traverse(id == ids::NEXT, cx),
            ids::ACTIVATE => {
                if let [key] = keys[..]
                    && let Some(bounds) = self.state.item_bounds(key)
                {
                    let pick = Pick {
                        layer: key.0,
                        item: key.1,
                        part: crate::item::Part::BODY,
                        world: bounds.center(),
                    };
                    self.state.emit(CanvasEvent::Activated(pick));
                    self.flush(cx);
                }
            }
            ids::EDIT_TEXT => self.edit_or_activate(None, cx),
            ids::TOOL_PAN => self.set_tool(Box::new(PanTool::default()), cx),
            ids::TOOL_ZOOM => self.set_tool(Box::new(ZoomTool::default()), cx),
            ids::TOOL_POINT => {
                self.tools
                    .push(Box::new(PointTool::default()), &mut self.state);
                self.flush(cx);
            }
            actions::ZOOM_IN
            | actions::ZOOM_OUT
            | actions::ACTUAL
            | actions::ROTATE_LEFT
            | actions::ROTATE_RIGHT
            | actions::ROTATE_RESET
            | actions::PAN_LEFT
            | actions::PAN_RIGHT
            | actions::PAN_UP
            | actions::PAN_DOWN => {
                let action = Action::new(id.to_owned(), Phase::Once, size / 2.);
                let before = self.state.view;
                self.navigate(&action, cx);
                let after = self.state.view;
                if after != before
                    && !graphite_ui::motion::reduced(cx)
                    && self.preset.nav.transition_ms > 0.
                {
                    // Steps ease like fit does.
                    self.state.view = before;
                    self.zoom_to(after, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Whether the canvas answers `id` now, and whether it is checked.
    pub fn command_state(&self, id: &str, cx: &App) -> Option<CommandState> {
        let selected = !self.state.selection.is_empty();
        let history = self.history.as_ref().map(|h| h.read(cx));
        let state = |enabled| {
            Some(CommandState {
                enabled,
                checked: None,
            })
        };
        match id {
            ids::DELETE
            | ids::DUPLICATE
            | actions::FIT_SELECTION
            | ids::ACTIVATE
            | ids::EDIT_TEXT => state(selected),
            ids::NUDGE_LEFT
            | ids::NUDGE_RIGHT
            | ids::NUDGE_UP
            | ids::NUDGE_DOWN
            | ids::NUDGE_LEFT_FAR
            | ids::NUDGE_RIGHT_FAR
            | ids::NUDGE_UP_FAR
            | ids::NUDGE_DOWN_FAR => state(selected),
            ids::UNDO => state(history.is_some_and(|h| h.can_undo())),
            ids::REDO => state(history.is_some_and(|h| h.can_redo())),
            actions::TOGGLE_SNAP => Some(CommandState {
                enabled: true,
                checked: Some(self.state.snap_enabled),
            }),
            ids::TOOL_SELECT | ids::TOOL_PAN | ids::TOOL_ZOOM | ids::TOOL_POINT => {
                let active = self.tools.active().id();
                let tool = match id {
                    ids::TOOL_SELECT => "canvas.select",
                    ids::TOOL_PAN => "canvas.pan",
                    ids::TOOL_ZOOM => "canvas.zoom",
                    _ => "canvas.point",
                };
                Some(CommandState {
                    enabled: true,
                    checked: Some(active == tool),
                })
            }
            _ => None,
        }
    }

    /// Offers a key to the tools, as Enter ends a path being drawn and
    /// Backspace takes its last point back; `false` when none took it. For
    /// an application whose own shortcut or focus keeps the key from the canvas.
    pub fn tool_key(
        &mut self,
        key: &str,
        modifiers: graphite_ui_view::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let event = ToolEvent {
            world: None,
            input: ViewInput::KeyDown {
                key: key.to_owned().into(),
                modifiers,
            },
            time: self.now(),
        };
        let taken = self.tools.dispatch(&event, &mut self.state) != Flow::Pass;
        self.flush(cx);
        taken
    }

    /// One step of `view.cancel`: a drag of the bindings, a glide or the
    /// tool's gesture; then the text editor; then the tool; then the selection.
    pub fn cancel(&mut self, cx: &mut Context<Self>) -> CancelStep {
        let mut bound = false;
        for action in self.router.cancel() {
            bound = true;
            self.navigate(&action, cx);
        }
        // A middle or held-key press counts as the gesture, moved or not.
        let navigating = self.navigating.take().is_some();
        if bound || navigating || self.glide.is_some() {
            self.glide = None;
            self.inertia.stop();
            self.box_start = None;
            self.state.set_overlay(None);
            if let Some(view) = self.gesture_view.take() {
                self.apply_view(view, cx);
            }
            self.flush(cx);
            return CancelStep::Gesture;
        }
        // Closing the text editor or a prompt counts as the gesture in progress.
        if self.cancel_text_edit(cx) || self.cancel_prompt(cx) {
            return CancelStep::Gesture;
        }
        let step = if self.tools.active_mut().cancel(&mut self.state) {
            CancelStep::Gesture
        } else if let Some(tool) = self.tools.pop(&mut self.state) {
            self.put_away(tool);
            CancelStep::Tool
        } else {
            self.state.clear_selection();
            CancelStep::Selection
        };
        self.flush(cx);
        step
    }

    /// Opens the in-place editor on the text `part` of an item names;
    /// `false` when it names none or its layer is locked.
    pub fn edit_text(&mut self, key: ItemKey, part: Part, cx: &mut Context<Self>) -> bool {
        if !self.state.is_editable(key) {
            return false;
        }
        // What was typed into another item is kept, as a click away keeps it.
        self.commit_text_edit(cx);
        if !self.state.open_editor(key, part) {
            return false;
        }
        self.editor_fresh = true;
        self.flush(cx);
        true
    }
    /// The item and part whose text is being edited.
    pub fn text_editing(&self) -> Option<(ItemKey, Part)> {
        let editing = self.state.editing.as_ref()?;
        Some((editing.lifted.key, editing.text.part))
    }
    /// The text in the open editor, if it differs from the text it opened with.
    pub(super) fn typed(&self, cx: &App) -> Option<SharedString> {
        let editing = self.state.editing.as_ref()?;
        // Until its first render the editor still holds the text of the last edit.
        let (editor, _) = self.editor.as_ref().filter(|_| !self.editor_fresh)?;
        Some(editor.value(cx)).filter(|text| *text != editing.text.text)
    }
    /// Whether the open editor's text differs from the text it opened
    /// with: what a commit would report. `false` while none is open.
    pub fn text_edit_changed(&self, cx: &App) -> bool {
        self.typed(cx).is_some()
    }
    /// Shows the edited item refitted to what the editor holds.
    pub(super) fn retype_editor(&mut self, cx: &App) {
        if self.editor_fresh || self.state.editing.is_none() {
            return;
        }
        if let Some((editor, _)) = &self.editor {
            let typed = editor.value(cx);
            self.state.retype_editor(&typed);
        }
    }
    /// Closes the editor and reports a changed text as `CanvasEvent::TextEdited`.
    pub fn commit_text_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let typed = self.typed(cx);
        let Some(editing) = self.state.close_editor() else {
            return false;
        };
        self.refocus = true;
        let (item, part) = (editing.lifted.key, editing.text.part);
        let empty = typed.as_ref().unwrap_or(&editing.text.text).is_empty();
        if let Some(text) = typed {
            self.state
                .emit(CanvasEvent::TextEdited { item, part, text });
        }
        self.state
            .emit(CanvasEvent::TextEditEnded { item, part, empty });
        self.flush(cx);
        true
    }
    /// Closes the editor and drops what was typed; `false` when none was open.
    pub fn cancel_text_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editing) = self.state.close_editor() else {
            return false;
        };
        self.refocus = true;
        self.state.emit(CanvasEvent::TextEditEnded {
            item: editing.lifted.key,
            part: editing.text.part,
            empty: editing.text.text.is_empty(),
        });
        self.flush(cx);
        true
    }

    /// Links `child` to `parent`, in the same layer, replacing any link
    /// the child had; `false` across layers or to itself.
    pub fn link(&mut self, parent: ItemKey, child: ItemKey, link: Link) -> bool {
        if parent.0 != child.0 || parent == child {
            return false;
        }
        self.unlink(child);
        self.state.links.push((parent, child, link));
        true
    }
    /// Removes the link of `child` to its parent; `false` when it had none.
    pub fn unlink(&mut self, child: ItemKey) -> bool {
        let before = self.state.links.len();
        self.state.links.retain(|l| l.1 != child);
        self.state.links.len() != before
    }

    /// Runs `f`, recording the history steps it makes, by edits, inserts
    /// and transactions, as one step named `label`; nested ones join the
    /// outermost.
    pub fn transact<R>(
        &mut self,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>) -> R,
    ) -> R {
        let outer = self.pending.is_none();
        if outer {
            self.pending = Some(Pending {
                label: label.into(),
                forward: Vec::new(),
                inverse: Vec::new(),
            });
        }
        let result = f(self, cx);
        if let Some(pending) = self.pending.take_if(|_| outer)
            && !pending.forward.is_empty()
        {
            self.record(pending.label, None, pending.forward, pending.inverse, cx);
        }
        result
    }

    /// Edits the text of `pick`, or of the one selected item, else activates it.
    pub(super) fn edit_or_activate(&mut self, pick: Option<Pick>, cx: &mut Context<Self>) {
        let pick = pick.or_else(|| {
            let keys: Vec<ItemKey> = self.state.selection.rows().iter().copied().collect();
            let [key] = keys[..] else {
                return None;
            };
            let bounds = self.state.item_bounds(key)?;
            Some(Pick {
                layer: key.0,
                item: key.1,
                part: Part::BODY,
                world: bounds.center(),
            })
        });
        let Some(pick) = pick else {
            return;
        };
        if !self.edit_text(pick.key(), pick.part, cx) {
            self.state.emit(CanvasEvent::Activated(pick));
        }
    }

    /// Selects the item after or before the selected one in draw order,
    /// across layers, and brings it into view.
    pub(super) fn traverse(&mut self, forward: bool, cx: &mut Context<Self>) {
        let current = self.state.selection.rows().iter().next_back().copied();
        let order: Vec<LayerId> = self
            .state
            .layers
            .iter()
            .filter(|e| e.props.visible && e.props.pickable && !e.props.locked)
            .map(|e| e.id)
            .collect();
        let order: Vec<LayerId> = if forward {
            order
        } else {
            order.into_iter().rev().collect()
        };
        let start = current.and_then(|c| order.iter().position(|l| *l == c.0));
        let mut found = None;
        for (i, layer) in order.iter().enumerate() {
            let from = match start {
                Some(s) if i < s => continue,
                Some(s) if i == s => current.map(|c| c.1),
                _ => None,
            };
            let Some(entry) = self.state.layer(*layer) else {
                continue;
            };
            let mut from = from;
            while let Some(id) = entry.layer.next_item(from, forward) {
                if self.state.item_filter.selectable((*layer, id)) {
                    found = Some((*layer, id));
                    break;
                }
                from = Some(id);
            }
            if found.is_some() {
                break;
            }
        }
        let Some(key) = found else {
            return;
        };
        self.state.select(SelectOp::Replace, &[key]);
        if let Some(bounds) = self.state.item_bounds(key)
            && !self.state.visible().contains_rect(&bounds)
        {
            let mut view = self.state.view;
            view.center = bounds.center();
            self.zoom_to(view, cx);
        }
        self.flush(cx);
    }

    /// Applies an edit to the layers that take transactions, records it in
    /// the history and reports it; `false` when nothing changed.
    pub fn apply_edit(&mut self, request: &EditRequest, cx: &mut Context<Self>) -> bool {
        let mut per_layer: Vec<(LayerId, Vec<ItemOp>)> = Vec::new();
        let mut items = request.items.clone();
        if matches!(request.kind, EditKind::Move(_) | EditKind::Scale { .. }) {
            for &(parent, child, _) in &self.state.links {
                if items.contains(&parent) && !items.contains(&child) {
                    items.push(child);
                }
            }
        }
        for key in &items {
            let Some((item, placement)) = self.state.item(*key) else {
                continue;
            };
            let op = match &request.kind {
                EditKind::Handle {
                    part,
                    to,
                    modifiers,
                    speed,
                } => {
                    let local = placement.transform.inverse().transform_point2(*to);
                    let Some(reshaped) = item.with_handle(*part, local, *modifiers, *speed) else {
                        continue;
                    };
                    ItemOp::set(key.1, reshaped, placement)
                }
                EditKind::Move(_) | EditKind::Scale { .. } => {
                    let Some(transform) = request.transform() else {
                        continue;
                    };
                    let mut placed = placement;
                    placed.transform = transform * placement.transform;
                    ItemOp::set(key.1, item, placed)
                }
                _ => continue,
            };
            match per_layer.iter_mut().find(|(l, _)| *l == key.0) {
                Some((_, ops)) => ops.push(op),
                None => per_layer.push((key.0, vec![op])),
            }
        }
        let mut forward = Vec::new();
        let mut inverse = Vec::new();
        for (layer, ops) in per_layer {
            if let Some((done, undo)) = self.apply_ops(layer, ops, cx) {
                forward.push((layer, done));
                inverse.push((layer, undo));
            }
        }
        if forward.is_empty() {
            return false;
        }
        inverse.reverse();
        self.record(
            request.label.clone(),
            request.merge.clone(),
            forward,
            inverse,
            cx,
        );
        self.state.emit(CanvasEvent::Edited(request.clone()));
        true
    }

    /// Pushes applied transactions and their inverses as one history step.
    pub(super) fn record(
        &mut self,
        label: SharedString,
        merge: Option<SharedString>,
        forward: Vec<(LayerId, Vec<ItemOp>)>,
        inverse: Vec<(LayerId, Vec<ItemOp>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = &self.history else {
            return;
        };
        if let Some(pending) = &mut self.pending {
            pending.forward.extend(forward);
            let mut inverse = inverse;
            inverse.append(&mut pending.inverse);
            pending.inverse = inverse;
            return;
        }
        let (redo, undo): (Steps, Steps) = (Rc::new(forward), Rc::new(inverse));
        let (on_undo, on_redo) = (cx.weak_entity(), cx.weak_entity());
        let mut edit = Edit::new(
            label,
            move |_, cx| {
                on_undo.update(cx, |this, cx| this.replay(&undo, cx)).ok();
            },
            move |_, cx| {
                on_redo.update(cx, |this, cx| this.replay(&redo, cx)).ok();
            },
        );
        if let Some(key) = merge {
            edit = edit.merge_key(key);
        }
        history.update(cx, |stack, cx| stack.push(edit, cx));
    }

    /// Adds an item to a layer that takes transactions under an id the
    /// layer has free, as one history step named `label`; `None` when the
    /// layer takes no new items.
    pub fn insert_item(
        &mut self,
        layer: LayerId,
        item: Arc<dyn Item>,
        placement: Placement,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Option<ItemId> {
        let id = self.state.layer(layer)?.layer.free_id()?;
        let ops = vec![ItemOp::set(id, item, placement)];
        let (ops, undo) = self.apply_ops(layer, ops, cx)?;
        self.record(
            label.into(),
            None,
            vec![(layer, ops)],
            vec![(layer, undo)],
            cx,
        );
        Some(id)
    }

    /// Adds a drawn item, or puts the joined item of a freehand stroke in
    /// place of the one it continues, folding into that one's history step.
    pub(super) fn add_drawn(
        &mut self,
        layer: LayerId,
        item: Arc<dyn Item>,
        label: SharedString,
        join: Join,
        cx: &mut Context<Self>,
    ) -> Option<ItemKey> {
        let (key, placement) = match join {
            Join::Into(key) => (key, self.state.item(key)?.1),
            _ => {
                let id = self.state.layer(layer)?.layer.free_id()?;
                ((layer, id), Placement::default())
            }
        };
        let ops = vec![ItemOp::set(key.1, item, placement)];
        let (ops, undo) = self.apply_ops(key.0, ops, cx)?;
        let merge = (join != Join::Not).then(|| format!("canvas.join.{}.{}", (key.0).0, (key.1).0));
        self.record(
            label,
            merge.map(Into::into),
            vec![(key.0, ops)],
            vec![(key.0, undo)],
            cx,
        );
        Some(key)
    }

    /// Gives snapping the line work of a sheet, replacing what the sheet
    /// had: an index in the sheet's own coordinates and the transform that
    /// places the sheet in the world. `SegmentSnap` looks in every sheet.
    pub fn set_segments(&mut self, sheet: u64, index: Arc<SegmentIndex>, to_world: DAffine2) {
        self.state.segments.retain(|placed| placed.sheet != sheet);
        self.state.segments.push(Placed {
            sheet,
            index,
            to_world,
        });
        self.regather_snaps();
    }
    /// Forgets a sheet's line work; `false` when it had none.
    pub fn remove_segments(&mut self, sheet: u64) -> bool {
        let before = self.state.segments.len();
        self.state.segments.retain(|placed| placed.sheet != sheet);
        self.regather_snaps();
        self.state.segments.len() != before
    }
    /// Providers gather as a gesture starts, so line work that changes
    /// under a tool already up would otherwise wait for its next point.
    pub(super) fn regather_snaps(&mut self) {
        self.state.prepare_snapping(self.state.snap_anchor());
    }
    /// The size of the canvas in logical pixels, as last laid out.
    pub fn viewport_size(&self) -> DVec2 {
        self.state.size
    }

    /// Steps already hold what links changed, so they replay as they are.
    pub(super) fn replay(&mut self, steps: &[(LayerId, Vec<ItemOp>)], cx: &mut Context<Self>) {
        for (layer, ops) in steps {
            self.apply_raw(*layer, ops, cx);
        }
        self.flush(cx);
    }

    /// Applies one transaction to a layer, and what it changes in linked
    /// items, and returns its inverse; `None` when the layer takes no
    /// edits. Inside [`Self::transact`] it joins that step.
    pub fn apply_transaction(
        &mut self,
        layer: LayerId,
        ops: &[ItemOp],
        cx: &mut Context<Self>,
    ) -> Option<Vec<ItemOp>> {
        let (done, inverse) = self.apply_ops(layer, ops.to_vec(), cx)?;
        if let Some(pending) = &mut self.pending {
            pending.forward.push((layer, done));
            pending.inverse.insert(0, (layer, inverse.clone()));
        }
        Some(inverse)
    }

    fn apply_raw(
        &mut self,
        layer: LayerId,
        ops: &[ItemOp],
        cx: &mut Context<Self>,
    ) -> Option<Vec<ItemOp>> {
        let index = self.state.layers.iter().position(|l| l.id == layer)?;
        let inverse = self.state.layers[index].layer.apply(ops)?;
        self.state.snap_layer_changed(index);
        self.collect_changes();
        self.plan = None;
        cx.notify();
        Some(inverse)
    }

    /// Applies `ops` then what they change in linked items: a removed
    /// parent takes its children, and a changed parent or child hears of
    /// it. Returns all that was applied and its inverse.
    pub(super) fn apply_ops(
        &mut self,
        layer: LayerId,
        mut ops: Vec<ItemOp>,
        cx: &mut Context<Self>,
    ) -> Option<(Vec<ItemOp>, Vec<ItemOp>)> {
        let mut inverse = self.apply_raw(layer, &ops, cx)?;
        let follow = self.linked_ops(layer, &ops);
        if !follow.is_empty()
            && let Some(mut undo) = self.apply_raw(layer, &follow, cx)
        {
            undo.append(&mut inverse);
            inverse = undo;
            ops.extend(follow);
        }
        Some((ops, inverse))
    }

    /// What the links of `layer` make of a change by `ops`.
    fn linked_ops(&self, layer: LayerId, ops: &[ItemOp]) -> Vec<ItemOp> {
        let mut follow = Vec::new();
        let changed = |key: ItemKey| key.0 == layer && ops.iter().any(|op| op.id == key.1);
        for &(parent, child, _) in &self.state.links {
            if !(changed(parent) || changed(child)) {
                continue;
            }
            let Some((item, placement)) = self.state.item(child) else {
                continue;
            };
            match self.state.item(parent) {
                Some((from, at)) => {
                    let to_item = placement.transform.inverse() * at.transform;
                    if let Some(moved) = item.on_linked_change(from.as_ref(), to_item) {
                        follow.push(ItemOp::set(child.1, moved, placement));
                    }
                }
                None if changed(parent) => follow.push(ItemOp::remove(child.1)),
                None => {}
            }
        }
        follow
    }

    pub(super) fn push_layer(&mut self, props: LayerProps, layer: Box<dyn CanvasLayer>) -> LayerId {
        let id = LayerId(self.next_layer);
        self.next_layer += 1;
        self.state.layers.push(LayerEntry { id, props, layer });
        self.state.snap_epoch += 1;
        self.revisions.all();
        self.plan = None;
        id
    }
    /// Replaces the rasteriser when the options now ask for another.
    pub(super) fn follow_preference(&mut self, before: &CanvasOptions) {
        #[cfg(feature = "raster-gpu")]
        if self.options.rasterizer != before.rasterizer {
            self.rasterizer = rasterizer_for(self.options.rasterizer);
            self.backend = None;
            self.reset_tiles();
        }
        #[cfg(not(feature = "raster-gpu"))]
        let _ = before;
    }
}
