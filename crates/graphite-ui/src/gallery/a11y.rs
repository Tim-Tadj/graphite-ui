//! Every control that a gallery page or overlay draws has a role, and an
//! operable one a name, read from Kit's element snapshots.
use super::*;
use gpui_base::test_support::{ElementSnapshot, snapshots};
use gpui_kit::base::Root;
use gpui_kit::{ElementId, Role, TestAppContext, VisualTestContext};
use std::cell::RefCell;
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
const KIT_GAPS: [(&str, &str); 11] = [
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
        "gpui_base::select::Select/multi-combo-box",
        "Combobox has no name hook",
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
        "popup-menu",
        "PopupMenu and its MenuItemElement/# entries have no name hook",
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
    let kit =
        path.ends_with("MenuItemElement/#") || KIT_GAPS.iter().any(|(end, _)| path.ends_with(end));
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

/// Draws each page, then each overlay on its page, and lists every control
/// without a role or a name.
fn audit(cx: &mut TestAppContext, runs: &[(usize, Option<&str>)]) -> Vec<String> {
    cx.update(crate::init);
    let mut found = Vec::new();
    for &(tab, overlay) in runs {
        let shown = Rc::new(RefCell::new(None));
        let slot = shown.clone();
        let window = cx.add_window(move |window, cx| {
            let page = cx.new(|cx| GalleryPage::new(tab, window, cx));
            *slot.borrow_mut() = Some(page.clone());
            Root::new(page, window, cx)
        });
        let window = &mut VisualTestContext::from_window(window.into(), cx);
        let page = shown.take().expect("the page is built with its window");
        window.run_until_parked();
        if let Some(name) = overlay {
            window.update(|window, cx| page.update(cx, |page, cx| page.open(name, window, cx)));
            window.run_until_parked();
            window.executor().advance_clock(Duration::from_secs(1));
            window.run_until_parked();
        }
        let shown = overlay.map_or_else(|| format!("page {tab}"), |name| format!("overlay {name}"));
        for element in window.update(|window, _| snapshots(window)) {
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

#[gpui_kit::test]
fn every_page_control_has_a_role_and_a_name(cx: &mut TestAppContext) {
    let runs: Vec<_> = (0..PAGES).map(|tab| (tab, None)).collect();
    let found = audit(cx, &runs);
    assert!(
        found.is_empty(),
        "{} gaps:\n{}",
        found.len(),
        found.join("\n")
    );
}

#[gpui_kit::test]
fn every_overlay_control_has_a_role_and_a_name(cx: &mut TestAppContext) {
    let runs: Vec<_> = OVERLAYS
        .iter()
        .map(|(name, tab)| (*tab, Some(*name)))
        .collect();
    let found = audit(cx, &runs);
    assert!(
        found.is_empty(),
        "{} gaps:\n{}",
        found.len(),
        found.join("\n")
    );
}
