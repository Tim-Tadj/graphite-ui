//! The canvas's input presets and commands. Each preset is built from public
//! API, so an application can start from one and change any cell.
use crate::tools::DUPLICATE;
use graphite_ui::strings::Text;
use graphite_ui::{Command, Keymap};
use graphite_ui_view::{
    ActionParams, Button, Containment, InputBindings, InputPreset, Modifiers, MotionAxis, Nudge,
    Trigger, actions::*, view_commands,
};

/// Ids of the canvas's own commands, beside the view's in `graphite_ui_view::actions`.
pub mod ids {
    pub const SELECT_ALL: &str = "canvas.select_all";
    pub const DELETE: &str = "canvas.delete";
    /// Also the drag binding that duplicates what it moves.
    pub const DUPLICATE: &str = super::DUPLICATE;
    pub const NUDGE_LEFT: &str = "canvas.nudge_left";
    pub const NUDGE_RIGHT: &str = "canvas.nudge_right";
    pub const NUDGE_UP: &str = "canvas.nudge_up";
    pub const NUDGE_DOWN: &str = "canvas.nudge_down";
    pub const NUDGE_LEFT_FAR: &str = "canvas.nudge_left_far";
    pub const NUDGE_RIGHT_FAR: &str = "canvas.nudge_right_far";
    pub const NUDGE_UP_FAR: &str = "canvas.nudge_up_far";
    pub const NUDGE_DOWN_FAR: &str = "canvas.nudge_down_far";
    /// The next and previous item in draw order, as Tab moves focus.
    pub const NEXT: &str = "canvas.next";
    pub const PREVIOUS: &str = "canvas.previous";
    pub const ACTIVATE: &str = "canvas.activate";
    /// Edits the text of the item picked or selected in place; on one
    /// without editable text it activates.
    pub const EDIT_TEXT: &str = "canvas.edit_text";
    pub const UNDO: &str = "edit.undo";
    pub const REDO: &str = "edit.redo";
    pub const TOOL_SELECT: &str = "tool.select";
    pub const TOOL_PAN: &str = "tool.pan";
    pub const TOOL_ZOOM: &str = "tool.zoom";
    pub const TOOL_POINT: &str = "tool.point";
}

/// The canvas's commands with the preset's shortcuts: the view's, then
/// rotation, selection, editing, traversal, history and tools. Register
/// them with `Commands::register`; the canvas answers them on its focus
/// handle and says which are enabled.
pub fn commands(preset: &InputPreset) -> Vec<Command> {
    use ids::*;
    let mut out = view_commands(preset);
    let more = [
        (FIT_SELECTION, Text::CanvasFitSelection),
        (ROTATE_LEFT, Text::CanvasRotateLeft),
        (ROTATE_RIGHT, Text::CanvasRotateRight),
        (ROTATE_RESET, Text::CanvasRotateReset),
        (PAN_LEFT, Text::CanvasPanLeft),
        (PAN_RIGHT, Text::CanvasPanRight),
        (PAN_UP, Text::CanvasPanUp),
        (PAN_DOWN, Text::CanvasPanDown),
        (SELECT_ALL, Text::CanvasSelectAll),
        (DELETE, Text::CanvasDelete),
        (DUPLICATE, Text::CanvasDuplicate),
        (NUDGE_LEFT, Text::CanvasNudgeLeft),
        (NUDGE_RIGHT, Text::CanvasNudgeRight),
        (NUDGE_UP, Text::CanvasNudgeUp),
        (NUDGE_DOWN, Text::CanvasNudgeDown),
        (NUDGE_LEFT_FAR, Text::CanvasNudgeLeftFar),
        (NUDGE_RIGHT_FAR, Text::CanvasNudgeRightFar),
        (NUDGE_UP_FAR, Text::CanvasNudgeUpFar),
        (NUDGE_DOWN_FAR, Text::CanvasNudgeDownFar),
        (NEXT, Text::CanvasNext),
        (PREVIOUS, Text::CanvasPrevious),
        (ACTIVATE, Text::CanvasActivate),
        (EDIT_TEXT, Text::CanvasEditText),
        (UNDO, Text::Undo),
        (REDO, Text::Redo),
        (TOOL_SELECT, Text::CanvasToolSelect),
        (TOOL_PAN, Text::CanvasToolPan),
        (TOOL_ZOOM, Text::CanvasToolZoom),
        (TOOL_POINT, Text::CanvasToolPoint),
    ];
    out.extend(more.into_iter().map(|(id, label)| {
        let keys = preset.keymap.get(id).unwrap_or_default().to_vec();
        Command::new(id, label.get()).shortcuts(keys)
    }));
    out
}

/// The canvas presets of the design's table: `default`, `design`, `cad`,
/// `map` and `plot`.
pub mod presets {
    use super::ids::*;
    use super::{
        ActionParams, Button, Containment, InputBindings, InputPreset, Keymap, Modifiers,
        MotionAxis, Nudge, Trigger,
    };
    use graphite_ui_view::actions::*;

    /// The key whose hold suspends snapping: Ctrl, or Command on macOS.
    fn secondary_key() -> &'static str {
        if cfg!(target_os = "macos") {
            "platform"
        } else {
            "ctrl"
        }
    }

    /// Touch, pinch, clicks, context menu and motion devices, as every
    /// preset has; two fingers do `touch`.
    fn base_with(touch: &'static str) -> InputBindings {
        let ctrl = Modifiers::SECONDARY;
        InputBindings::new()
            .with(Trigger::touch_scroll(), touch)
            .with(Trigger::touch_scroll().with(ctrl), ZOOM)
            .with(Trigger::pinch(), ZOOM)
            .with(Trigger::click(Button::Left), SELECT)
            .with(Trigger::click(Button::Left).with(ctrl), SELECT)
            .with(Trigger::click(Button::Left).with(Modifiers::SHIFT), SELECT)
            .with(Trigger::click(Button::Right), CONTEXT)
            .with(Trigger::motion(MotionAxis::TranslateX), PAN)
            .with(Trigger::motion(MotionAxis::TranslateZ), ZOOM)
    }
    fn base() -> InputBindings {
        base_with(PAN)
    }

    fn across() -> ActionParams {
        ActionParams::default().onto(Some(0))
    }
    fn along() -> ActionParams {
        ActionParams::default().onto(Some(1))
    }

    /// Shortcuts of the drawing presets: fit, zoom, nudge, duplicate,
    /// delete, traversal and history.
    fn edit_keys() -> Keymap {
        Keymap::new()
            .bind(FIT, "home, shift-1")
            .bind(FIT_SELECTION, "shift-2")
            .bind(ACTUAL, "shift-0")
            .bind(ZOOM_IN, "secondary-=")
            .bind(ZOOM_OUT, "secondary--")
            .bind(TOGGLE_SNAP, "f9")
            .bind(CANCEL, "escape")
            .bind(NUDGE_LEFT, "left")
            .bind(NUDGE_RIGHT, "right")
            .bind(NUDGE_UP, "up")
            .bind(NUDGE_DOWN, "down")
            .bind(NUDGE_LEFT_FAR, "shift-left")
            .bind(NUDGE_RIGHT_FAR, "shift-right")
            .bind(NUDGE_UP_FAR, "shift-up")
            .bind(NUDGE_DOWN_FAR, "shift-down")
            .bind(DUPLICATE, "secondary-d")
            .bind(DELETE, "delete, backspace")
            .bind(SELECT_ALL, "secondary-a")
            .bind(NEXT, "tab")
            .bind(PREVIOUS, "shift-tab")
            .bind(ACTIVATE, "enter")
            .bind(EDIT_TEXT, "f2")
            .bind(UNDO, "secondary-z")
            .bind(
                REDO,
                if cfg!(target_os = "macos") {
                    "secondary-shift-z"
                } else {
                    "ctrl-y, secondary-shift-z"
                },
            )
    }

    /// Shortcuts of the viewing presets: fit, zoom and arrows that pan.
    fn view_keys() -> Keymap {
        Keymap::new()
            .bind(FIT, "home")
            .bind(ZOOM_IN, "secondary-=, +, =")
            .bind(ZOOM_OUT, "secondary--, -")
            .bind(CANCEL, "escape")
            .bind(PAN_LEFT, "left")
            .bind(PAN_RIGHT, "right")
            .bind(PAN_UP, "up")
            .bind(PAN_DOWN, "down")
            .bind(SELECT_ALL, "secondary-a")
            .bind(NEXT, "tab")
            .bind(PREVIOUS, "shift-tab")
            .bind(ACTIVATE, "enter")
    }

    /// Shortcuts of the presets where Enter edits text, as a double click does.
    fn text_keys() -> Keymap {
        edit_keys().unbind(ACTIVATE).bind(EDIT_TEXT, "enter, f2")
    }

    /// Diagrams and drawings: the wheel zooms about the pointer, Shift
    /// scrolls across, middle or Space drag pans, a box selects inside
    /// rightwards and touching leftwards, a double click or Enter edits
    /// text, Alt-drag duplicates, holding Ctrl suspends snapping and F9
    /// toggles it.
    pub fn default() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = base()
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::drag(Button::Left).holding("space"), PAN)
            .with(Trigger::wheel(), ZOOM)
            .with(Trigger::wheel().with(ctrl), ZOOM)
            .with_params(Trigger::wheel().with(Modifiers::SHIFT), PAN, across())
            .with(Trigger::drag(Button::Left).with(Modifiers::ALT), DUPLICATE)
            .with(Trigger::double_click(Button::Left), EDIT_TEXT)
            .with(Trigger::key(secondary_key()), SNAP_OFF);
        InputPreset::new("default", bindings)
            .keymap(text_keys())
            .containment(Containment::Directional)
            .nudge(Nudge::GridWhenSnapping)
    }

    /// Design tools: the wheel scrolls, Ctrl zooms, Shift scrolls across; a
    /// box selects what it touches; a double click edits text; nudges are pixels.
    pub fn design() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = base()
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::drag(Button::Left).holding("space"), PAN)
            .with(Trigger::wheel(), PAN)
            .with(Trigger::wheel().with(ctrl), ZOOM)
            .with_params(Trigger::wheel().with(Modifiers::SHIFT), PAN, across())
            .with(Trigger::drag(Button::Left).with(Modifiers::ALT), DUPLICATE)
            .with(Trigger::double_click(Button::Left), EDIT_TEXT)
            .with(Trigger::key(secondary_key()), SNAP_OFF);
        InputPreset::new("design", bindings)
            .keymap(text_keys().unbind(TOGGLE_SNAP))
            .containment(Containment::Touching)
            .nudge(Nudge::Pixel)
    }

    /// Drafting: middle drag pans, the wheel zooms, Ctrl scrolls across and
    /// Shift along; a double click activates; F9 toggles snapping; nudges
    /// are grid steps.
    pub fn cad() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = base()
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::wheel(), ZOOM)
            .with_params(Trigger::wheel().with(ctrl), PAN, across())
            .with_params(Trigger::wheel().with(Modifiers::SHIFT), PAN, along())
            .with(Trigger::double_click(Button::Left), ACTIVATE);
        let keys = edit_keys()
            .bind(FIT, "home")
            .bind(FIT_SELECTION, "secondary-home")
            .unbind(ACTUAL)
            .bind(ZOOM_IN, "secondary-=, +, =")
            .bind(ZOOM_OUT, "secondary--, -");
        InputPreset::new("cad", bindings)
            .keymap(keys)
            .containment(Containment::Directional)
            .nudge(Nudge::Grid)
    }

    /// Maps: left drag pans and glides, every wheel and the touchpad zoom,
    /// Ctrl-drag selects what a box holds, Shift-drag zooms to a box, right
    /// drag turns the view and N levels it, a double click zooms in a level.
    pub fn map() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = base_with(ZOOM)
            .with_params(
                Trigger::drag(Button::Left),
                PAN,
                ActionParams::default().glide(true),
            )
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::drag(Button::Left).with(ctrl), MARQUEE)
            .with(
                Trigger::drag(Button::Left).with(Modifiers::SHIFT),
                ZOOM_RECT,
            )
            .with(Trigger::drag(Button::Right), ROTATE)
            .with(Trigger::wheel(), ZOOM)
            .with(Trigger::wheel().with(ctrl), ZOOM)
            .with(Trigger::wheel().with(Modifiers::SHIFT), ZOOM)
            .with_params(
                Trigger::double_click(Button::Left),
                ZOOM,
                ActionParams::default().step(2.),
            );
        InputPreset::new("map", bindings)
            .keymap(view_keys().bind(ROTATE_RESET, "n"))
            .containment(Containment::Inside)
    }

    /// Plots: left drag pans, the wheel zooms, Ctrl the y axis and Shift the
    /// x axis only, Ctrl-drag selects inside a box, right drag zooms to a
    /// box, a double click fits; the view does not turn.
    pub fn plot() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = base()
            .with(Trigger::drag(Button::Left), PAN)
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::drag(Button::Left).with(ctrl), MARQUEE)
            .with(Trigger::drag(Button::Right), ZOOM_RECT)
            .with(Trigger::wheel(), ZOOM)
            .with(Trigger::wheel().with(ctrl), ZOOM_Y)
            .with(Trigger::wheel().with(Modifiers::SHIFT), ZOOM_X)
            .with(Trigger::double_click(Button::Left), FIT);
        InputPreset::new("plot", bindings)
            .keymap(view_keys())
            .containment(Containment::Inside)
    }

    pub fn all() -> Vec<InputPreset> {
        vec![default(), design(), cad(), map(), plot()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_ui_view::{DeviceClass, TriggerKind};

    /// The design's preset table, one row per action, one column per preset.
    #[test]
    fn presets_follow_the_table() {
        let ctrl = Modifiers::SECONDARY;
        let shift = Modifiers::SHIFT;
        let wheel = TriggerKind::Scroll(Some(DeviceClass::Wheel));
        let touch = TriggerKind::Scroll(Some(DeviceClass::TouchSurface));
        let drag = TriggerKind::Drag;
        let (left, middle, right) = (Button::Left, Button::Middle, Button::Right);
        type Row = (
            &'static str,
            TriggerKind,
            Modifiers,
            [Option<&'static str>; 5],
        );
        let rows: Vec<Row> = vec![
            ("middle drag", drag(middle), Modifiers::NONE, [Some(PAN); 5]),
            (
                "left drag",
                drag(left),
                Modifiers::NONE,
                [None, None, None, Some(PAN), Some(PAN)],
            ),
            (
                "wheel",
                wheel.clone(),
                Modifiers::NONE,
                [Some(ZOOM), Some(PAN), Some(ZOOM), Some(ZOOM), Some(ZOOM)],
            ),
            (
                "ctrl wheel",
                wheel.clone(),
                ctrl,
                [Some(ZOOM), Some(ZOOM), Some(PAN), Some(ZOOM), Some(ZOOM_Y)],
            ),
            (
                "shift wheel",
                wheel,
                shift,
                [Some(PAN), Some(PAN), Some(PAN), Some(ZOOM), Some(ZOOM_X)],
            ),
            (
                "two fingers",
                touch,
                Modifiers::NONE,
                [Some(PAN), Some(PAN), Some(PAN), Some(ZOOM), Some(PAN)],
            ),
            (
                "pinch",
                TriggerKind::Pinch,
                Modifiers::NONE,
                [Some(ZOOM); 5],
            ),
            (
                "ctrl drag",
                drag(left),
                ctrl,
                [None, None, None, Some(MARQUEE), Some(MARQUEE)],
            ),
            (
                "shift drag",
                drag(left),
                shift,
                [None, None, None, Some(ZOOM_RECT), None],
            ),
            (
                "right drag",
                drag(right),
                Modifiers::NONE,
                [None, None, None, Some(ROTATE), Some(ZOOM_RECT)],
            ),
            (
                "alt drag",
                drag(left),
                Modifiers::ALT,
                [Some(DUPLICATE), Some(DUPLICATE), None, None, None],
            ),
            (
                "double click",
                TriggerKind::DoubleClick(left),
                Modifiers::NONE,
                [
                    Some(ids::EDIT_TEXT),
                    Some(ids::EDIT_TEXT),
                    Some(ids::ACTIVATE),
                    Some(ZOOM),
                    Some(FIT),
                ],
            ),
        ];
        let presets = presets::all();
        for (name, kind, modifiers, expected) in rows {
            for (preset, want) in presets.iter().zip(expected) {
                let found = preset.bindings.find(&kind, modifiers, &[]);
                assert_eq!(found.map(|b| &*b.action), want, "{name} in {}", preset.name);
            }
        }
        // (command, shortcut per preset; `None` unbound)
        let keys: [(&str, [Option<&str>; 5]); 9] = [
            (
                ids::EDIT_TEXT,
                [Some("enter"), Some("enter"), Some("f2"), None, None],
            ),
            (
                ids::ACTIVATE,
                [None, None, Some("enter"), Some("enter"), Some("enter")],
            ),
            (
                FIT,
                [
                    Some("home"),
                    Some("home"),
                    Some("home"),
                    Some("home"),
                    Some("home"),
                ],
            ),
            (
                FIT_SELECTION,
                [
                    Some("shift-2"),
                    Some("shift-2"),
                    Some("secondary-home"),
                    None,
                    None,
                ],
            ),
            (
                ids::NUDGE_LEFT,
                [Some("left"), Some("left"), Some("left"), None, None],
            ),
            (PAN_LEFT, [None, None, None, Some("left"), Some("left")]),
            (TOGGLE_SNAP, [Some("f9"), None, Some("f9"), None, None]),
            (ROTATE_RESET, [None, None, None, Some("n"), None]),
            (
                ids::DUPLICATE,
                [
                    Some("secondary-d"),
                    Some("secondary-d"),
                    Some("secondary-d"),
                    None,
                    None,
                ],
            ),
        ];
        for (id, expected) in keys {
            for (preset, want) in presets.iter().zip(expected) {
                let command = commands(preset)
                    .into_iter()
                    .find(|c| c.id() == id)
                    .expect(id);
                assert_eq!(command.shortcut_keys(), want, "{id} in {}", preset.name);
            }
        }
        let glides = |p: &InputPreset| p.bindings.iter().any(|b| b.params.glide);
        assert_eq!(
            presets.iter().map(glides).collect::<Vec<_>>(),
            [false, false, false, true, false]
        );
        let containment: Vec<_> = presets.iter().map(|p| p.containment).collect();
        use Containment::*;
        assert_eq!(
            containment,
            [Directional, Touching, Directional, Inside, Inside]
        );
        for preset in &presets {
            assert!(preset.bindings.conflicts().is_empty(), "{}", preset.name);
        }
    }
}
