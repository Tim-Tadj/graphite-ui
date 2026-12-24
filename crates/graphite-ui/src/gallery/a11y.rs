//! Every control that a gallery page or overlay draws has a role, and an
//! operable one a name, read from Kit's element snapshots.
use super::*;
use crate::testing::{self, ElementSnapshot};
use gpui_kit::{ElementId, Role, TestAppContext};
use std::time::Duration;

/// Roles a person operates; each must carry a name.
const OPERABLE: [Role; 16] = [
    Role::Button,
    Role::CheckBox,
    Role::ComboBox,
    Role::ListItem,
    Role::Menu,
    Role::MenuItem,
    Role::MultilineTextInput,
    Role::ProgressIndicator,
    Role::RadioButton,
    Role::Slider,
    Role::SpinButton,
    Role::Switch,
    Role::Tab,
    Role::TextInput,
    Role::Toolbar,
    Role::Tree,
];

/// Parts of Kit that this crate can neither name nor give a role, as the end of
/// the element path (`/` between ids, `#` for a number) and why. Delete an
/// entry when Kit gains the hook.
const KIT_GAPS: [(&str, &str); 10] = [
    (
        "gpui_component::input::input::Input/input",
        "the frame of an input; its input-state child has the role",
    ),
    (
        "gpui_component::command::command::Command/command",
        "the palette frame has no role",
    ),
    (
        "gpui_base::sheet::Sheet/sheet",
        "the sheet frame has no role",
    ),
    ("dock-area", "the dock frame has no role"),
    (
        "gpui_base::date_picker::DatePicker/date-picker",
        "DatePicker has no name hook",
    ),
    (
        "gpui_component::button::button::Button/gpui_base::button::Button/prev",
        "Pagination buttons are unnamed",
    ),
    (
        "gpui_component::button::button::Button/gpui_base::button::Button/next",
        "Pagination buttons are unnamed",
    ),
    (
        "gpui_component::button::button::Button/gpui_base::button::Button/ellipsis",
        "Pagination buttons are unnamed",
    ),
    (
        "gpui_component::stepper::item::StepperItem/stepper-item",
        "Stepper items have no name hook",
    ),
    (
        "gpui_component::color_picker::ColorSelect/gpui_base::color_picker::ColorPicker/color-select/gpui_component::popover::Popover/gpui_base::popover::Popover/gpui_base::popup::Popup/popover/content/content/gpui_component::input::input::Input/input/input-state",
        "ColorPicker's hex input has no name hook",
    ),
];

fn path(element: &ElementSnapshot) -> String {
    let names: Vec<String> = element
        .path()
        .iter()
        .filter_map(|id| match id {
            ElementId::Name(name) | ElementId::NamedInteger(name, _) => Some(name.to_string()),
            ElementId::NamedChild(_, name) => Some(name.to_string()),
            ElementId::Integer(_) => Some("#".into()),
            _ => None,
        })
        .collect();
    let path = names.join("/");
    path.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-')
        .to_string()
}

/// Whether the element takes keyboard focus. Kit's snapshot has no accessor
/// for it, but its `Debug` output names the field.
fn focusable(element: &ElementSnapshot) -> bool {
    format!("{element:?}").contains("focus_action: true")
}

fn gap(element: &ElementSnapshot) -> Option<&'static str> {
    let path = path(element);
    let kit = KIT_GAPS.iter().any(|(end, _)| path.ends_with(end));
    match element.role() {
        _ if kit => None,
        None if focusable(element) => Some("focusable without a role"),
        Some(role)
            if OPERABLE.contains(&role) && element.label().is_none_or(|l| l.trim().is_empty()) =>
        {
            Some("operable without a name")
        }
        _ => None,
    }
}

/// Draws a page, then an overlay on it, and lists every control without a role
/// or a name.
fn audit(cx: &mut TestAppContext, tab: usize, overlay: Option<&str>) -> Vec<String> {
    let mut found = Vec::new();
    {
        let mut window =
            testing::open_view(cx, move |window, cx| GalleryPage::new(tab, window, cx));
        if let Some(name) = overlay {
            window.update_view(|page, window, cx| page.open(name, window, cx));
            window.advance(Duration::from_secs(1));
        }
        let shown = overlay.map_or_else(|| format!("page {tab}"), |name| format!("overlay {name}"));
        for element in window.snapshots() {
            if let Some(why) = gap(&element) {
                let role = element.role();
                found.push(format!("{shown}: {why}: {role:?} {}", path(&element)));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

fn assert_clean(found: Vec<String>) {
    assert!(
        found.is_empty(),
        "{} gaps:
{}",
        found.len(),
        found.join(
            "
"
        )
    );
}

/// One test per page and per overlay, so nextest runs them in parallel.
macro_rules! cases {
    ($pages:ident, $overlays:ident; pages { $($page:ident = $tab:expr),* $(,)? } overlays { $($overlay:ident = $name:expr),* $(,)? }) => {
        const $pages: &[usize] = &[$($tab),*];
        const $overlays: &[&str] = &[$($name),*];
        mod page_controls {
            use super::*;
            $(
                #[gpui_kit::test]
                fn $page(cx: &mut TestAppContext) {
                    assert_clean(audit(cx, $tab, None));
                }
            )*
        }
        mod overlay_controls {
            use super::*;
            $(
                #[gpui_kit::test]
                fn $overlay(cx: &mut TestAppContext) {
                    let tab = overlay_page($name).expect("a known overlay");
                    assert_clean(audit(cx, tab, Some($name)));
                }
            )*
        }
    };
}

cases! {
    TESTED_PAGES, TESTED_OVERLAYS;
    pages {
        page_00=0, page_01=1, page_02=2, page_03=3, page_04=4, page_05=5, page_06=6, page_07=7, page_08=8, page_09=9, page_10=10, page_11=11, page_12=12, page_13=13, page_14=14, page_15=15, page_16=16, page_17=17, page_18=18, page_19=19, page_20=20, page_21=21, page_22=22, page_23=23, page_24=24, page_25=25, page_26=26, page_27=27, page_28=28, page_29=29, page_30=30,
    }
    overlays {
        select="select", dialog="dialog", toast="toast", notice="notice", toast_stack="toast-stack", message_prompt="message-prompt", message_danger="message-danger", wizard="wizard", tool_window="tool-window", notification_center="notification-center", tasks="tasks", dialog_nested="dialog-nested", menu="menu", context_menu="context-menu", combobox="combobox", color_picker="color-picker", date_picker="date-picker", swatch_menu="swatch-menu", style_gallery="style-gallery", popover="popover", confirm="confirm", sheet="sheet", command_palette="command-palette", menu_bar="menu-bar", app_menu="app-menu", key_tips="key-tips", key_tips_ribbon="key-tips-ribbon", ribbon_collapsed="ribbon-collapsed", hover_card="hover-card", classic_select="classic-select", tile_drag="tile-drag", tile_box="tile-box", table_drag="table-drag", table_drop="table-drop", table_columns="table-columns",
    }
}

#[test]
fn every_page_and_overlay_has_a_test() {
    let pages: Vec<usize> = (0..PAGES).collect();
    assert_eq!(TESTED_PAGES, pages, "add a case for the new page");
    let overlays: Vec<&str> = OVERLAYS.iter().map(|(name, _)| *name).collect();
    assert_eq!(TESTED_OVERLAYS, overlays, "add a case for the new overlay");
}
