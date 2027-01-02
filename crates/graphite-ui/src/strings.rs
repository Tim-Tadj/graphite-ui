//! Every English string the library draws itself. A lookup follows Kit's
//! locale (`gpui_kit::component::set_locale`): an exact match such as `pt-BR`,
//! then its language `pt`, then an override for every locale, then English.
//! The table is process-wide because validators and builders have no `App`.
use gpui_kit::SharedString;
use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::RwLock;

macro_rules! texts {
    ($($name:ident, $key:literal, $english:literal;)*) => {
        /// A built-in string; `{name}` marks a value filled in by [`Text::fill`].
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[non_exhaustive]
        pub enum Text { $($name),* }

        impl Text {
            pub const ALL: &'static [Text] = &[$(Text::$name),*];
            /// The stable key used by [`load`].
            pub fn key(self) -> &'static str {
                match self { $(Text::$name => $key),* }
            }
            /// The default text.
            pub fn english(self) -> &'static str {
                match self { $(Text::$name => $english),* }
            }
        }
    };
}

texts! {
    Ok, "dialog.ok", "OK";
    Confirm, "dialog.confirm", "Confirm";
    Cancel, "dialog.cancel", "Cancel";
    Close, "dialog.close", "Close";
    Working, "dialog.working", "Working…";
    TypeToConfirm, "dialog.type_to_confirm", "Type {text} to confirm";
    Steps, "wizard.steps", "Steps";
    Back, "wizard.back", "Back";
    Next, "wizard.next", "Next";
    Finish, "wizard.finish", "Finish";
    StepOf, "wizard.step_of", "Step {step} of {count}";
    Undo, "toast.undo", "Undo";
    Dismiss, "toast.dismiss", "Dismiss";
    ToastMore, "toast.more", "+{count} more";
    Notifications, "toast.notifications", "Notifications";
    NothingYet, "toast.empty", "Nothing yet.";
    Clear, "toast.clear", "Clear";
    Search, "field.search", "Search";
    NotSelected, "field.not_selected", "Not selected";
    Choose, "field.choose", "Choose…";
    Browse, "field.browse", "Browse…";
    DropFiles, "drop.files", "Drop files here";
    DropTypes, "drop.types", "Accepts {types}";
    DateFormat, "field.date_format", "%d %b %Y";
    RemoveTag, "tags.remove", "Remove {tag}";
    NoActivity, "log.empty", "No activity yet";
    MoreOptions, "menu.more_options", "More {label} options";
    NoMatches, "menu.no_matches", "No matches";
    Columns, "table.columns", "Columns";
    SelectGroup, "table.select_group", "Select {group}";
    GroupSummary, "table.group_summary", "{group}, {count} rows";
    RemoveFilter, "filter.remove", "Remove filter {filter}";
    AddFilter, "filter.add", "Add filter";
    Filters, "filter.bar", "Filters";
    PinRibbon, "ribbon.pin", "Pin the ribbon";
    CollapseRibbon, "ribbon.collapse", "Collapse the ribbon";
    TabShown, "ribbon.tab_shown", "{label} tab shown";
    AppMenu, "chrome.app_menu", "Application menu";
    QuickAccess, "chrome.quick_access", "Quick access";
    SearchCommands, "chrome.search_commands", "Search commands";
    CustomiseQuickAccess, "chrome.quick_access_customise", "Customise quick access";
    AddToQuickAccess, "chrome.quick_access_add", "Add to quick access";
    RemoveFromQuickAccess, "chrome.quick_access_remove", "Remove from quick access";
    MoveEarlier, "chrome.quick_access_earlier", "Move left";
    MoveLater, "chrome.quick_access_later", "Move right";
    ResetQuickAccess, "chrome.quick_access_reset", "Reset";
    Increase, "field.increase", "Increase";
    Decrease, "field.decrease", "Decrease";
    CodeEditor, "field.code_editor", "Code editor";
    Property, "tree.property", "Property";
    Value, "tree.value", "Value";
    EnterNumber, "number.enter", "Enter a number";
    NotANumber, "number.invalid", "Enter a number.";
    NumberBetween, "number.between", "Enter a number from {min} to {max}.";
    NumberAtLeast, "number.at_least", "Enter {min} or more.";
    NumberAtMost, "number.at_most", "Enter {max} or less.";
    HotkeyPrompt, "hotkey.prompt", "Press a shortcut";
    HotkeyNone, "hotkey.none", "None";
    HotkeyAdd, "hotkey.add", "Add a shortcut";
    HotkeyRemove, "hotkey.remove", "Remove {keys}";
    HotkeyInUse, "hotkey.in_use", "Also used by {commands}";
    HotkeyInvalid, "hotkey.invalid", "Not a valid shortcut";
    ShortcutsEmpty, "shortcuts.empty", "No shortcuts";
    CloseTab, "shell.close_tab", "Close {title}";
    AllTabs, "shell.all_tabs", "All tabs";
    ScrollTabsLeft, "shell.scroll_tabs_left", "Scroll tabs left";
    ScrollTabsRight, "shell.scroll_tabs_right", "Scroll tabs right";
    ViewUnavailable, "shell.unavailable", "This view is no longer available.";
    NextRegion, "shell.next_region", "Next region";
    PreviousRegion, "shell.previous_region", "Previous region";
    NextDocument, "shell.next_document", "Next document";
    PreviousDocument, "shell.previous_document", "Previous document";
    CloseDocument, "shell.close_document", "Close document";
    Documents, "shell.documents", "Documents";
    LeftPanel, "shell.left_panel", "Left panel";
    RightPanel, "shell.right_panel", "Right panel";
    BottomPanel, "shell.bottom_panel", "Bottom panel";
    PanelMoveLeft, "shell.panel_move_left", "Move left";
    PanelMoveRight, "shell.panel_move_right", "Move right";
    PanelMoveBottom, "shell.panel_move_bottom", "Move to bottom";
    PanelHide, "shell.panel_hide", "Hide";
    ResetLayout, "shell.reset_layout", "Reset layout";
    Tasks, "tasks.title", "Tasks";
    TasksRunning, "tasks.running", "{count} running";
    TasksFailed, "tasks.failed_count", "{count} failed";
    NoTasks, "tasks.empty", "No tasks.";
    TaskDone, "tasks.done", "Done";
    TaskCancelled, "tasks.cancelled", "Cancelled";
    ClearFinished, "tasks.clear", "Clear finished";
    Required, "form.required", "This field is required.";
    Checking, "form.checking", "Checking…";
    Loading, "load.loading", "Loading…";
    LoadFailed, "load.failed", "Couldn't load this.";
    LoadEmpty, "load.empty", "Nothing to show.";
    Retry, "load.retry", "Try again";
    Redo, "edit.redo", "Redo";
    UndoStep, "edit.undo_step", "Undo {step}";
    RedoStep, "edit.redo_step", "Redo {step}";
    HistoryStart, "history.start", "Start";
    VideoPlay, "video.play", "Play";
    VideoPause, "video.pause", "Pause";
    VideoSeek, "video.seek", "Seek";
    VideoMute, "video.mute", "Mute";
    VideoUnmute, "video.unmute", "Unmute";
    VideoVolume, "video.volume", "Volume";
    VideoFullscreen, "video.fullscreen", "Fullscreen";
    VideoExitFullscreen, "video.exit_fullscreen", "Exit fullscreen";
    VideoFit, "video.fit", "Fit: {mode}";
    FitContain, "fit.contain", "Contain";
    FitCover, "fit.cover", "Cover";
    FitFill, "fit.fill", "Fill";
    FitScaleDown, "fit.scale_down", "Scale down";
    FitActual, "fit.actual", "Actual size";
    ImageViewer, "image.viewer", "Image viewer";
    ImageFit, "image.fit", "Fit to window";
    ImageOneToOne, "image.one_to_one", "1:1";
    RatingValue, "rating.value", "Rating {value} of {max}";
    AvatarMore, "avatar.more", "{count} more";
    SlideOf, "carousel.slide", "Slide {index} of {count}";
    Previous, "carousel.previous", "Previous";
    Carousel, "carousel.label", "Carousel";
    TileGrid, "tile_grid.label", "Tiles";
    TileItem, "tile_grid.item", "1 item";
    TileItems, "tile_grid.items", "{count} items";
    SettingsSearch, "settings.search", "Search settings";
    SettingsSections, "settings.sections", "Settings sections";
    SettingsNoMatch, "settings.no_match", "No settings match";
    SettingsNoMatchHint, "settings.no_match_hint", "Try another word.";
    SettingsModified, "settings.modified", "Changed from the default";
    SettingsReset, "settings.reset", "Reset {name} to its default";
    SettingsLocked, "settings.locked", "Locked: {reason}";
    SettingsRestart, "settings.restart", "Takes effect after a restart";
    ShortcutsSearch, "shortcuts.search", "Search commands or keys";
    ShortcutsRecord, "shortcuts.record", "Press the keys, Enter to accept, Esc to cancel";
    ShortcutsChange, "shortcuts.change", "Change the shortcut of {command}";
    ShortcutsConflict, "shortcuts.conflict", "{keys} is used by {command}";
    ShortcutsReplace, "shortcuts.replace", "Replace";
    ShortcutsCancel, "shortcuts.cancel", "Cancel";
    ShortcutsReset, "shortcuts.reset", "Reset the shortcut of {command}";
    ShortcutsResetAll, "shortcuts.reset_all", "Reset all";
    CopyPath, "json.copy_path", "Copy path";
    CopyValue, "json.copy_value", "Copy value";
    JsonInvalid, "json.invalid", "Not valid JSON.";
    LogErrors, "log.errors", "Errors";
    LogWarnings, "log.warnings", "Warnings";
    LogSuccess, "log.success", "Succeeded";
    LogInfo, "log.info", "Other";
    LogFollow, "log.follow", "Follow";
    LogNoMatches, "log.no_matches", "No lines match";
    LogLevels, "log.levels", "Show lines by level";
    RampStop, "ramp.stop", "Stop at {position}%";
    RampRemove, "ramp.remove", "Remove stop";
    RampBar, "ramp.bar", "Colour ramp";
    SwatchNone, "swatch.none", "No colour";
    SwatchMixed, "swatch.mixed", "Mixed";
    PickerName, "picker.name", "Custom colour";
    PickerSquare, "picker.square", "Saturation and value";
    PickerSquareValue, "picker.square_value", "Saturation {saturation}%, value {value}%";
    PickerHue, "picker.hue", "Hue";
    PickerHex, "picker.hex", "Hex colour";
    PickerAdd, "picker.add", "Add to palette";
    ColourBlue, "colour.blue", "Blue";
    ColourOrange, "colour.orange", "Orange";
    ColourGreen, "colour.green", "Green";
    ColourPurple, "colour.purple", "Purple";
    ColourTeal, "colour.teal", "Teal";
    ColourMagenta, "colour.magenta", "Magenta";
    ColourOlive, "colour.olive", "Olive";
    ColourSlate, "colour.slate", "Slate";
    ViewFit, "view.fit", "Fit to view";
    ViewZoomIn, "view.zoom_in", "Zoom in";
    ViewZoomOut, "view.zoom_out", "Zoom out";
    ViewSnap, "view.snap", "Snap";
    ViewReduced, "view.reduced", "Reduced";
    ViewReducedTip, "view.reduced_tip", "Not drawn in full: {layers}.";
    ViewMinimap, "view.minimap", "Overview";
    Viewport3dCpu, "viewport3d.cpu", "CPU rendering";
    Viewport3dCpuTip, "viewport3d.cpu_tip", "Drawn on the CPU: {reason}.";
    Viewport3dPoints, "viewport3d.points", "{drawn} of {points} points";
    Viewport3dTriangles, "viewport3d.triangles", "{count} triangles";
    Viewport3dPreview, "viewport3d.preview", "preview {share}%";
    Viewport3dMillis, "viewport3d.ms", "{ms} ms";
    Viewport3dRight, "viewport3d.right", "Right";
    Viewport3dLeft, "viewport3d.left", "Left";
    Viewport3dBack, "viewport3d.back", "Back";
    Viewport3dFront, "viewport3d.front", "Front";
    Viewport3dTop, "viewport3d.top", "Top";
    Viewport3dBottom, "viewport3d.bottom", "Bottom";
    Viewport3dLayers, "viewport3d.layers", "Layers";
    Viewport3dToggleLayer, "viewport3d.toggle_layer", "Show or hide {name}";
    Viewport3dOpacity, "viewport3d.opacity", "Opacity";
    Viewport3dViewTop, "viewport3d.view_top", "Top view";
    Viewport3dViewBottom, "viewport3d.view_bottom", "Bottom view";
    Viewport3dViewFront, "viewport3d.view_front", "Front view";
    Viewport3dViewBack, "viewport3d.view_back", "Back view";
    Viewport3dViewLeft, "viewport3d.view_left", "Left view";
    Viewport3dViewRight, "viewport3d.view_right", "Right view";
    Viewport3dViewIsometric, "viewport3d.view_isometric", "Isometric view";
    Viewport3dProjection, "viewport3d.projection", "Switch projection";
    Viewport3dNorthUp, "viewport3d.north_up", "North up";
    Viewport3dMoveForward, "viewport3d.move_forward", "Move forward";
    Viewport3dMoveBack, "viewport3d.move_back", "Move back";
    Viewport3dMoveLeft, "viewport3d.move_left", "Move left";
    Viewport3dMoveRight, "viewport3d.move_right", "Move right";
    Viewport3dMoveUp, "viewport3d.move_up", "Move up";
    Viewport3dMoveDown, "viewport3d.move_down", "Move down";
    Viewport3dAtFocus, "viewport3d.at_focus", "at focus";
    Viewport3dDistance, "viewport3d.distance", "Distance";
    Viewport3dPolyline, "viewport3d.polyline", "Polyline length";
    Viewport3dArea, "viewport3d.area", "Area";
    Viewport3dHeight, "viewport3d.height", "Height";
    Viewport3dAngle, "viewport3d.angle", "Angle";
    Viewport3dPlan, "viewport3d.plan", "plan";
    Viewport3dBoxSelect, "viewport3d.box_select", "Box select";
    Viewport3dLassoSelect, "viewport3d.lasso_select", "Lasso select";
    CanvasStats, "canvas.stats", "{items} items · {tiles} tiles · {labels} labels · {ms} ms";
    CanvasCpu, "canvas.cpu", "CPU raster";
    CanvasCpuTip, "canvas.cpu_tip", "Tiles are drawn on the CPU: {reason}.";
    CanvasFitSelection, "canvas.fit_selection", "Fit selection";
    CanvasRotateLeft, "canvas.rotate_left", "Rotate left";
    CanvasRotateRight, "canvas.rotate_right", "Rotate right";
    CanvasRotateReset, "canvas.rotate_reset", "Reset rotation";
    CanvasPanLeft, "canvas.pan_left", "Pan left";
    CanvasPanRight, "canvas.pan_right", "Pan right";
    CanvasPanUp, "canvas.pan_up", "Pan up";
    CanvasPanDown, "canvas.pan_down", "Pan down";
    CanvasSelectAll, "canvas.select_all", "Select all";
    CanvasDelete, "canvas.delete", "Delete";
    CanvasDuplicate, "canvas.duplicate", "Duplicate";
    CanvasMove, "canvas.move", "Move";
    CanvasResize, "canvas.resize", "Resize";
    CanvasReshape, "canvas.reshape", "Reshape";
    CanvasNudge, "canvas.nudge", "Nudge";
    CanvasNudgeLeft, "canvas.nudge_left", "Nudge left";
    CanvasNudgeRight, "canvas.nudge_right", "Nudge right";
    CanvasNudgeUp, "canvas.nudge_up", "Nudge up";
    CanvasNudgeDown, "canvas.nudge_down", "Nudge down";
    CanvasNudgeLeftFar, "canvas.nudge_left_far", "Nudge far left";
    CanvasNudgeRightFar, "canvas.nudge_right_far", "Nudge far right";
    CanvasNudgeUpFar, "canvas.nudge_up_far", "Nudge far up";
    CanvasNudgeDownFar, "canvas.nudge_down_far", "Nudge far down";
    CanvasNext, "canvas.next", "Next item";
    CanvasPrevious, "canvas.previous", "Previous item";
    CanvasActivate, "canvas.activate", "Open item";
    CanvasEditText, "canvas.edit_text", "Edit text";
    CanvasToolSelect, "canvas.tool_select", "Select tool";
    CanvasToolPan, "canvas.tool_pan", "Pan tool";
    CanvasToolZoom, "canvas.tool_zoom", "Zoom to rectangle";
    CanvasToolPoint, "canvas.tool_point", "Pick a point";
    CanvasDraw, "canvas.draw", "Draw {shape}";
    CanvasLine, "canvas.line", "Line";
    CanvasPolyline, "canvas.polyline", "Polyline";
    CanvasPolygon, "canvas.polygon", "Polygon";
    CanvasRectangle, "canvas.rectangle", "Rectangle";
    CanvasEllipse, "canvas.ellipse", "Ellipse";
    CanvasArc, "canvas.arc", "Arc";
    CanvasCloud, "canvas.cloud", "Cloud";
    CanvasFreehand, "canvas.freehand", "Freehand";
    CanvasLength, "canvas.length", "Length";
    CanvasPolylineLength, "canvas.polyline_length", "Polyline length";
    CanvasArea, "canvas.area", "Area";
    CanvasPerimeter, "canvas.perimeter", "Perimeter";
    CanvasAngle, "canvas.angle", "Angle";
    CanvasRadius, "canvas.radius", "Radius";
    CanvasCount, "canvas.count", "Count";
}

type Table = BTreeMap<(String, &'static str), String>;

static TABLE: RwLock<Table> = RwLock::new(BTreeMap::new());

/// Overrides `text` for `locale`, or for every locale with `None`.
pub fn set(locale: Option<&str>, text: Text, value: impl Into<String>) {
    let mut table = TABLE.write().unwrap_or_else(|e| e.into_inner());
    table.insert((locale.unwrap_or("").to_owned(), text.key()), value.into());
}

/// Reads `key = value` lines (blank lines and `#` comments are skipped) for
/// `locale` or, with `None`, every locale. Returns the lines it could not use.
pub fn load(locale: Option<&str>, source: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for line in source.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let found = line.split_once('=').and_then(|(key, value)| {
            let text = Text::ALL.iter().find(|t| t.key() == key.trim())?;
            Some((*text, value.trim()))
        });
        match found {
            Some((text, value)) => set(locale, text, value),
            None => problems.push(line.to_owned()),
        }
    }
    problems
}

/// Removes every override.
pub fn reset() {
    TABLE.write().unwrap_or_else(|e| e.into_inner()).clear();
}

impl Text {
    /// The text for Kit's current locale.
    pub fn get(self) -> SharedString {
        self.overridden(&gpui_kit::component::locale())
            .unwrap_or_else(|| self.english().into())
    }

    /// The override [`Self::get`] would use for `locale`, if any.
    pub fn overridden(self, locale: &str) -> Option<SharedString> {
        let language = locale.split(['-', '_']).next().unwrap_or("");
        let table = TABLE.read().unwrap_or_else(|e| e.into_inner());
        [locale, language, ""]
            .into_iter()
            .find_map(|scope| table.get(&(scope.to_owned(), self.key())))
            .map(|text| text.clone().into())
    }

    /// [`Self::get`] with each `{name}` replaced by its value.
    pub fn fill(self, values: &[(&str, &dyn Display)]) -> SharedString {
        let mut text = self.get().to_string();
        for (name, value) in values {
            text = text.replace(&format!("{{{name}}}"), &value.to_string());
        }
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lookup_prefers_the_exact_locale_then_the_language_then_any_then_english() {
        let english: Vec<_> = Text::ALL.iter().map(|t| t.english()).collect();
        assert!(english.iter().all(|e| !e.is_empty()));
        set(None, Text::HotkeyNone, "Any");
        set(Some("qq"), Text::HotkeyNone, "Language");
        set(Some("qq-ZZ"), Text::HotkeyNone, "Exact");
        let problems = load(
            Some("qq-YY"),
            "# note\nhotkey.prompt = Drücke\nbogus\nx.y = 1\n",
        );
        assert_eq!(problems, ["bogus", "x.y = 1"]);
        for (locale, text, expected) in [
            ("qq-ZZ", Text::HotkeyNone, "Exact"),
            ("qq-XX", Text::HotkeyNone, "Language"),
            ("qq_XX", Text::HotkeyNone, "Language"),
            ("rr", Text::HotkeyNone, "Any"),
            ("qq-YY", Text::HotkeyPrompt, "Drücke"),
            ("rr", Text::HotkeyPrompt, "Press a shortcut"),
        ] {
            gpui_kit::component::set_locale(locale);
            assert_eq!(&*text.get(), expected, "{locale} {}", text.key());
        }
        gpui_kit::component::set_locale("qq-ZZ");
        set(Some("qq-ZZ"), Text::StepOf, "{count}/{step}");
        assert_eq!(&*Text::StepOf.fill(&[("step", &2), ("count", &5)]), "5/2");
        gpui_kit::component::set_locale("en");
        let range = crate::NumberRange::new(0., 5., 1.);
        assert_eq!(
            range.error_in(&crate::NumberText::point(), "9").as_deref(),
            Some("Enter a number from 0 to 5.")
        );
        set(Some("en"), Text::NumberBetween, "{min}..{max} please");
        assert_eq!(
            range.error_in(&crate::NumberText::point(), "9").as_deref(),
            Some("0..5 please")
        );
        reset();
        assert_eq!(
            range.error_in(&crate::NumberText::point(), "x").as_deref(),
            Some("Enter a number.")
        );
        assert_eq!(&*Text::HotkeyNone.get(), "None");
    }
}
