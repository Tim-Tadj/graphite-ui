use crate::input::{ActionParams, Button, InputBindings, Modifiers, Trigger};
use crate::router::InputOptions;
use crate::select::Containment;
use graphite_ui::Command;
use graphite_ui::Keymap;
use graphite_ui::strings::Text;
use std::borrow::Cow;

/// The ids of the built-in actions and view commands; applications add their own.
pub mod actions {
    pub const PAN: &str = "view.pan";
    pub const ZOOM: &str = "view.zoom";
    /// Zooms one axis of a 2D view, as plots do.
    pub const ZOOM_X: &str = "view.zoom_x";
    pub const ZOOM_Y: &str = "view.zoom_y";
    pub const ORBIT: &str = "view.orbit";
    pub const ROTATE: &str = "view.rotate";
    pub const SELECT: &str = "view.select";
    pub const CENTER: &str = "view.center";
    pub const CONTEXT: &str = "view.context";
    /// Held to suspend snapping.
    pub const SNAP_OFF: &str = "view.snap_off";
    pub const FIT: &str = "view.fit";
    pub const ZOOM_IN: &str = "view.zoom_in";
    pub const ZOOM_OUT: &str = "view.zoom_out";
    pub const ACTUAL: &str = "view.actual";
    pub const CANCEL: &str = "view.cancel";
    pub const TOGGLE_SNAP: &str = "view.toggle_snap";
    /// Turns a 2D view by `NavOptions::rotate_step`, or back to level.
    pub const ROTATE_LEFT: &str = "view.rotate_left";
    pub const ROTATE_RIGHT: &str = "view.rotate_right";
    pub const ROTATE_RESET: &str = "view.rotate_reset";
    pub const FIT_SELECTION: &str = "view.fit_selection";
    /// A drag that zooms to the rectangle it spans.
    pub const ZOOM_RECT: &str = "view.zoom_rect";
    /// A drag that selects what its box holds, over items or not.
    pub const MARQUEE: &str = "view.marquee";
    /// Pans by `NavOptions::pan_step`, as arrow keys do on maps and plots.
    pub const PAN_LEFT: &str = "view.pan_left";
    pub const PAN_RIGHT: &str = "view.pan_right";
    pub const PAN_UP: &str = "view.pan_up";
    pub const PAN_DOWN: &str = "view.pan_down";
    /// Turns the view about the eye, as first-person and game views look.
    pub const LOOK: &str = "view.look";
    /// Moves the eye along a view axis: `ActionParams::axis` 0 is right, 1
    /// up and 2 forward, and `invert` goes the other way. Held keys move
    /// until released; motion input moves by its amount.
    pub const MOVE: &str = "view.move";
    /// Sets the point a view turns about without moving the view.
    pub const PIVOT: &str = "view.pivot";
}

/// Where a zoom is centred.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Pivot {
    #[default]
    Cursor,
    Center,
    Selection,
}

/// Numbers a controller reads.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct NavOptions {
    pub pivot: Pivot,
    /// The zoom factor of a key press or toolbar button.
    pub zoom_step: f64,
    pub min_scale: f64,
    pub max_scale: f64,
    /// Radians of orbit or rotation per pixel dragged.
    pub radians_per_pixel: f64,
    /// Eased moves such as fit; zero jumps.
    pub transition_ms: f64,
    /// Fraction of glide speed kept after one second.
    pub glide_decay: f64,
    /// Glide stops below this many pixels per second.
    pub glide_min_speed: f64,
    /// Pixels kept clear around a fit.
    pub fit_margin: f64,
    /// Radians a rotate command turns a 2D view.
    pub rotate_step: f64,
    /// Pixels a pan command moves.
    pub pan_step: f64,
}

impl Default for NavOptions {
    fn default() -> Self {
        Self {
            pivot: Pivot::Cursor,
            zoom_step: 1.25,
            min_scale: 1e-6,
            max_scale: 1e6,
            radians_per_pixel: 0.005,
            transition_ms: 250.,
            glide_decay: 0.02,
            glide_min_speed: 20.,
            fit_margin: 16.,
            rotate_step: std::f64::consts::PI / 12.,
            pan_step: 80.,
        }
    }
}

/// How far one nudge moves a selection; Shift moves `InputPreset::nudge_far` times as far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Nudge {
    /// One logical pixel.
    Pixel,
    /// One grid step.
    Grid,
    /// A grid step while snapping is on, else a pixel.
    #[default]
    GridWhenSnapping,
}

/// A named set of input behaviour: bindings for continuous input, shortcuts
/// for the view's commands, controller options and box-select containment.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct InputPreset {
    pub name: Cow<'static, str>,
    pub bindings: InputBindings,
    /// Shortcuts of the commands in [`view_commands`]; see [`Keymap`].
    pub keymap: Keymap,
    pub nav: NavOptions,
    pub input: InputOptions,
    pub containment: Containment,
    pub nudge: Nudge,
    pub nudge_far: f64,
    /// The name of the controller a view builds for this preset, such as
    /// `orbit`, `map` or `first-person`; `None` keeps the view's default.
    pub controller: Option<Cow<'static, str>>,
}

impl Default for InputPreset {
    fn default() -> Self {
        presets::standard()
    }
}

impl InputPreset {
    pub fn new(name: impl Into<Cow<'static, str>>, bindings: InputBindings) -> Self {
        Self {
            name: name.into(),
            bindings,
            keymap: presets::view_keys(),
            nav: NavOptions::default(),
            input: InputOptions::default(),
            containment: Containment::Directional,
            nudge: Nudge::default(),
            nudge_far: 10.,
            controller: None,
        }
    }
    pub fn keymap(mut self, keymap: Keymap) -> Self {
        self.keymap = keymap;
        self
    }
    pub fn nav(mut self, nav: NavOptions) -> Self {
        self.nav = nav;
        self
    }
    pub fn input(mut self, input: InputOptions) -> Self {
        self.input = input;
        self
    }
    pub fn containment(mut self, containment: Containment) -> Self {
        self.containment = containment;
        self
    }
    pub fn nudge(mut self, nudge: Nudge) -> Self {
        self.nudge = nudge;
        self
    }
    pub fn controller(mut self, name: impl Into<Cow<'static, str>>) -> Self {
        self.controller = Some(name.into());
        self
    }
}

/// The view's discrete commands with the preset's shortcuts. Register them
/// with `Commands::register`, relabelled or filtered as the application likes;
/// the view answers [`graphite_ui::RunCommand`] for these ids on its focus handle.
pub fn view_commands(preset: &InputPreset) -> Vec<Command> {
    [
        (actions::FIT, Text::ViewFit),
        (actions::ZOOM_IN, Text::ViewZoomIn),
        (actions::ZOOM_OUT, Text::ViewZoomOut),
        (actions::ACTUAL, Text::FitActual),
        (actions::TOGGLE_SNAP, Text::ViewSnap),
        (actions::CANCEL, Text::Cancel),
    ]
    .into_iter()
    .map(|(id, label)| {
        let keys = preset.keymap.get(id).unwrap_or_default().to_vec();
        Command::new(id, label.get()).shortcuts(keys)
    })
    .collect()
}

/// Built-in presets, each from public API so an application can start from
/// one and change it.
pub mod presets {
    use super::*;
    use crate::input::MotionAxis;
    use actions::*;

    /// Shortcuts shared by the presets.
    pub fn view_keys() -> Keymap {
        Keymap::new()
            .bind(FIT, "home, f")
            .bind(ZOOM_IN, "=, +")
            .bind(ZOOM_OUT, "-")
            .bind(ACTUAL, "1")
            .bind(TOGGLE_SNAP, "f3")
            .bind(CANCEL, "escape")
    }

    fn common() -> InputBindings {
        let ctrl = Modifiers::SECONDARY;
        InputBindings::new()
            .with(Trigger::touch_scroll(), PAN)
            .with(Trigger::touch_scroll().with(ctrl), ZOOM)
            .with(Trigger::pinch(), ZOOM)
            .with(Trigger::click(Button::Left), SELECT)
            .with(Trigger::click(Button::Left).with(ctrl), SELECT)
            .with(Trigger::click(Button::Left).with(Modifiers::SHIFT), SELECT)
            .with(Trigger::click(Button::Right), CONTEXT)
            .with(Trigger::drag(Button::Left).holding("space"), PAN)
            .with(Trigger::key("alt"), SNAP_OFF)
            .with(Trigger::motion(MotionAxis::TranslateX), PAN)
            .with(Trigger::motion(MotionAxis::TranslateZ), ZOOM)
    }

    /// Middle drag pans, the wheel zooms about the cursor, right drag
    /// orbits, double click centres; left drag is left to the active tool.
    pub fn standard() -> InputPreset {
        let bindings = common()
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::wheel(), ZOOM)
            .with(Trigger::drag(Button::Right), ORBIT)
            .with(Trigger::double_click(Button::Left), CENTER);
        InputPreset::new("standard", bindings)
    }

    /// Drafting: middle drag pans, Shift middle drag orbits, a middle double
    /// click fits, the wheel zooms about the cursor.
    pub fn cad() -> InputPreset {
        let bindings = common()
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::drag(Button::Middle).with(Modifiers::SHIFT), ORBIT)
            .with(Trigger::double_click(Button::Middle), FIT)
            .with(Trigger::wheel(), ZOOM);
        InputPreset::new("cad", bindings)
    }

    /// 3D modelling: middle drag orbits, Shift pans, Ctrl zooms; the
    /// touchpad orbits and Shift pans.
    pub fn modeller() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let zoom = ActionParams::default().axis(Some(1));
        let bindings = InputBindings::new()
            .with(Trigger::drag(Button::Middle), ORBIT)
            .with(Trigger::drag(Button::Middle).with(Modifiers::SHIFT), PAN)
            .with_params(Trigger::drag(Button::Middle).with(ctrl), ZOOM, zoom)
            .with(Trigger::wheel(), ZOOM)
            .with(Trigger::touch_scroll(), ORBIT)
            .with(Trigger::touch_scroll().with(Modifiers::SHIFT), PAN)
            .with(Trigger::touch_scroll().with(ctrl), ZOOM)
            .with(Trigger::pinch(), ZOOM)
            .with(Trigger::click(Button::Left), SELECT)
            .with(Trigger::click(Button::Left).with(ctrl), SELECT)
            .with(Trigger::click(Button::Left).with(Modifiers::SHIFT), SELECT)
            .with(Trigger::click(Button::Right), CONTEXT)
            .with(Trigger::double_click(Button::Left), CENTER);
        InputPreset::new("modeller", bindings).containment(Containment::Touching)
    }

    /// Maps and plots: left drag pans with glide, the wheel zooms, a double
    /// click zooms in twofold.
    pub fn map() -> InputPreset {
        let glide = ActionParams::default().glide(true);
        let bindings = common()
            .with_params(Trigger::drag(Button::Left), PAN, glide)
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::drag(Button::Right), ROTATE)
            .with(Trigger::wheel(), ZOOM)
            .with_params(
                Trigger::double_click(Button::Left),
                ZOOM,
                ActionParams::default().step(2.),
            );
        InputPreset::new("map", bindings).containment(Containment::Touching)
    }

    /// Design tools: the wheel scrolls, Ctrl zooms about the cursor, Shift
    /// scrolls across; a box selects what it touches.
    pub fn design() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = common()
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::wheel(), PAN)
            .with(Trigger::wheel().with(ctrl), ZOOM)
            .with(Trigger::wheel().with(Modifiers::SHIFT), PAN);
        InputPreset::new("design", bindings).containment(Containment::Touching)
    }

    /// Plots: left drag pans, the wheel zooms both axes, Ctrl the y axis and
    /// Shift the x axis only; a double click fits.
    pub fn plot() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let bindings = common()
            .with(Trigger::drag(Button::Left), PAN)
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::wheel(), ZOOM)
            .with(Trigger::wheel().with(ctrl), ZOOM_Y)
            .with(Trigger::wheel().with(Modifiers::SHIFT), ZOOM_X)
            .with(Trigger::double_click(Button::Left), FIT);
        InputPreset::new("plot", bindings)
    }

    /// Pictures: left or middle drag pans, the wheel zooms, 0 fits and 1
    /// shows actual size, as `graphite_ui::ViewerBindings::DEFAULT`.
    pub fn image() -> InputPreset {
        let bindings = common()
            .with(Trigger::drag(Button::Left), PAN)
            .with(Trigger::drag(Button::Middle), PAN)
            .with(Trigger::wheel(), ZOOM);
        let keys = view_keys().bind(FIT, "0").bind(ZOOM_IN, "+, =");
        InputPreset::new("image", bindings).keymap(keys)
    }

    pub fn all() -> Vec<InputPreset> {
        vec![
            standard(),
            cad(),
            modeller(),
            map(),
            image(),
            design(),
            plot(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{DeviceClass, TriggerKind};

    #[test]
    fn presets_agree_on_the_common_gestures_and_have_no_conflicts() {
        let wheel = TriggerKind::Scroll(Some(DeviceClass::Wheel));
        let middle = TriggerKind::Drag(Button::Middle);
        let left = TriggerKind::Drag(Button::Left);
        for (preset, middle_drag, left_drag) in [
            (presets::standard(), Some(actions::PAN), None),
            (presets::cad(), Some(actions::PAN), None),
            (presets::modeller(), Some(actions::ORBIT), None),
            (presets::map(), Some(actions::PAN), Some(actions::PAN)),
            (presets::image(), Some(actions::PAN), Some(actions::PAN)),
            (presets::plot(), Some(actions::PAN), Some(actions::PAN)),
        ] {
            let find = |kind| {
                let b = preset.bindings.find(kind, Modifiers::NONE, &[]);
                b.map(|b| b.action.to_string())
            };
            let name = &preset.name;
            assert_eq!(find(&wheel).as_deref(), Some(actions::ZOOM), "{name}");
            assert_eq!(find(&middle).as_deref(), middle_drag, "{name}");
            assert_eq!(find(&left).as_deref(), left_drag, "{name}");
            assert!(preset.bindings.conflicts().is_empty(), "{name}");
        }
        let design = presets::design();
        let wheel_action = design.bindings.find(&wheel, Modifiers::NONE, &[]);
        assert_eq!(
            wheel_action.map(|b| b.action.to_string()).as_deref(),
            Some(actions::PAN),
            "design scrolls"
        );
        assert!(design.bindings.conflicts().is_empty());
        assert_eq!(presets::all().len(), 7);
    }

    #[test]
    fn view_commands_carry_the_preset_shortcuts() {
        let commands = view_commands(&presets::image());
        let fit = commands.iter().find(|c| c.id() == actions::FIT).unwrap();
        assert_eq!(fit.shortcut_keys(), Some("0"));
        let custom = presets::standard().keymap(Keymap::new().unbind(actions::FIT));
        let fit = view_commands(&custom)
            .into_iter()
            .find(|c| c.id() == actions::FIT);
        assert_eq!(fit.unwrap().shortcut_keys(), None);
    }
}
