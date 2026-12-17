//! Menu buttons, split buttons, context menus, menu entries and toolbars.
use super::{FIELD_WIDTH, GalleryPage, said, sample, sample_group, wrap};
use crate::menu::MenuPopup;
use crate::theme::{self, palette};
use crate::{
    self as ui, Button, Glyph, HotkeyInput, HotkeyState, IconButton, InputState, Menu, MenuButton,
    MenuItem, PanelHeader, Segmented, ShortcutSheet, SplitButton, TextExt, Toolbar, text,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Styled, WeakEntity, Window, div, px,
};

const UNITS: [&str; 3] = ["Millimetres", "Metres", "Inches"];
const PREVIEW_WIDTH: f32 = 248.;
const VIEWPORT: f32 = 150.;
const TOOLS: [(Glyph, &str); 4] = [
    (Glyph::Edit, "Draw"),
    (Glyph::Search, "Zoom"),
    (Glyph::Preview, "Orbit"),
    (Glyph::Tool, "Measure"),
];

pub struct Menus {
    snap: bool,
    units: usize,
    tool: usize,
    preview: Option<Entity<MenuPopup>>,
    filter: Entity<InputState>,
    hotkey: Entity<HotkeyState>,
}

impl Menus {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let mut menus = Self {
            snap: true,
            units: 0,
            tool: 0,
            preview: None,
            filter: ui::input_state("Filter layers", window, cx),
            hotkey: cx.new(|cx| HotkeyState::for_command("view.grid", cx)),
        };
        menus.preview = Some(menus.build_preview(cx.weak_entity(), window, cx));
        menus
    }

    fn build_preview(
        &self,
        page: WeakEntity<GalleryPage>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<MenuPopup> {
        MenuPopup::build(layer_menu(page, self.snap, self.units), None, window, cx)
    }
}

fn update(
    page: &WeakEntity<GalleryPage>,
    edit: impl FnOnce(&mut Menus),
    window: &mut Window,
    cx: &mut App,
) {
    let weak = page.clone();
    page.update(cx, |page, cx| {
        edit(&mut page.menus);
        page.menus.preview = Some(page.menus.build_preview(weak, window, cx));
        cx.notify();
    })
    .ok();
}

/// Every kind of entry: icons, shortcut hints, a toggle, a disabled entry, a
/// heading, a radio group, a submenu and a danger entry.
fn layer_menu(page: WeakEntity<GalleryPage>, snap: bool, units: usize) -> Menu {
    let (toggled, chosen) = (page.clone(), page);
    Menu::new()
        .item(
            MenuItem::new("New layer")
                .icon(Glyph::Add)
                .shortcut("ctrl-n")
                .on_click(|_, window, cx| said("New layer")(window, cx)),
        )
        .item(
            MenuItem::new("Duplicate")
                .icon(Glyph::Copy)
                .shortcut("ctrl-d")
                .on_click(|_, window, cx| said("Duplicate")(window, cx)),
        )
        .item(MenuItem::new("Rename").icon(Glyph::Edit).shortcut("f2"))
        .item(
            MenuItem::new("Merge into…")
                .shortcut("ctrl-shift-m")
                .disabled(true),
        )
        .separator()
        .item(
            MenuItem::new("Snap to grid")
                .checked(snap)
                .shortcut("f9")
                .on_click(move |_, window, cx| {
                    update(&toggled, |menus| menus.snap = !menus.snap, window, cx)
                }),
        )
        .separator()
        .label("Units")
        .choice(UNITS, Some(units), move |index, window, cx| {
            update(&chosen, |menus| menus.units = *index, window, cx)
        })
        .separator()
        .submenu(
            MenuItem::new("Export").icon(Glyph::External),
            Menu::new()
                .item(
                    MenuItem::new("Layer states (.las)")
                        .on_click(|_, window, cx| said("Layer states")(window, cx)),
                )
                .item(MenuItem::new("Standards file (.dws)"))
                .separator()
                .item(MenuItem::new("CSV report").shortcut("ctrl-e")),
        )
        .separator()
        .item(
            MenuItem::new("Delete layer")
                .icon(Glyph::Remove)
                .shortcut("delete")
                .danger()
                .on_click(|_, window, cx| said("Delete layer")(window, cx)),
        )
}

impl GalleryPage {
    pub(super) fn menus(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let p = palette();
        let (snap, units) = (self.menus.snap, self.menus.units);
        let page = cx.weak_entity();
        let menu = move || {
            let page = page.clone();
            move |_: &mut Window, _: &mut App| layer_menu(page.clone(), snap, units)
        };
        let buttons = sample_group("Menu button")
            .child(
                wrap()
                    .child(
                        self.trigger("menu", MenuButton::new("menu-layer", "Layer").menu(menu())),
                    )
                    .child(
                        MenuButton::new("menu-new", "New")
                            .icon(Glyph::Add)
                            .primary()
                            .menu(menu()),
                    )
                    .child(MenuButton::new("menu-ghost", "View").ghost().menu(menu()))
                    .child(
                        MenuButton::icon_only("menu-more", Glyph::More, "More actions")
                            .align_end()
                            .menu(menu()),
                    )
                    .child(
                        MenuButton::new("menu-disabled", "Disabled")
                            .disabled(true)
                            .menu(menu()),
                    ),
            )
            .child(
                wrap().child(
                    div().w(px(160.)).child(
                        MenuButton::new("menu-fill", "A very long layer name that truncates")
                            .small()
                            .fill()
                            .menu(menu()),
                    ),
                ),
            )
            .child(
                wrap()
                    .child(MenuButton::new("menu-small", "Layer").small().menu(menu()))
                    .child(
                        MenuButton::new("menu-small-ghost", "View")
                            .ghost()
                            .small()
                            .menu(menu()),
                    )
                    .child(
                        MenuButton::icon_only("menu-small-more", Glyph::More, "More actions")
                            .small()
                            .menu(menu()),
                    ),
            )
            .child(text::section_label("Split button"))
            .child(
                wrap()
                    .child(
                        SplitButton::new("split-run", "Run batch")
                            .icon(Glyph::Run)
                            .primary()
                            .on_click(|_, window, cx| said("Run batch")(window, cx))
                            .menu(run_menu),
                    )
                    .child(
                        SplitButton::new("split-save", "Save")
                            .icon(Glyph::Save)
                            .on_click(|_, window, cx| said("Save")(window, cx))
                            .menu(run_menu),
                    )
                    .child(
                        SplitButton::new("split-disabled", "Plot")
                            .disabled(true)
                            .menu(run_menu),
                    ),
            )
            .child(
                wrap()
                    .child(
                        SplitButton::new("split-small-run", "Run batch")
                            .primary()
                            .small()
                            .menu(run_menu),
                    )
                    .child(
                        SplitButton::new("split-small-save", "Save")
                            .small()
                            .menu(run_menu),
                    ),
            );
        let context = ui::context_menu(
            text::row()
                .id("context-target")
                .justify_center()
                .h(px(64.))
                .rounded(px(theme::metrics().radius))
                .border_1()
                .border_color(p.border)
                .bg(p.sunken)
                .child(ui::icon(Glyph::File, theme::metrics().icon).faint())
                .child(text::body("Right-click A-101 Ground Floor Plan.dwg").muted()),
            menu(),
        );
        let preview = div()
            .w(px(PREVIEW_WIDTH))
            .children(self.menus.preview.clone());
        let layers = ui::panel()
            .flex_none()
            .child(
                PanelHeader::new("Layers")
                    .count("9")
                    .child(MenuButton::icon_only("layers-more", Glyph::More, "More").menu(menu())),
            )
            .child(
                ui::panel_toolbar().child(
                    Toolbar::new("layer-tools", "Layer tools")
                        .child(IconButton::new("tool-add", Glyph::Add, "New layer").small())
                        .child(IconButton::new("tool-copy", Glyph::Copy, "Duplicate").small())
                        .child(
                            IconButton::new("tool-remove", Glyph::Remove, "Delete")
                                .small()
                                .disabled(true),
                        )
                        .separator()
                        .child(IconButton::new("tool-up", Glyph::MoveUp, "Move up").small())
                        .child(IconButton::new("tool-down", Glyph::MoveDown, "Move down").small())
                        .separator()
                        .child(
                            IconButton::new("tool-lock", Glyph::Lock, "Lock")
                                .small()
                                .selected(true),
                        )
                        .child(IconButton::new("tool-hide", Glyph::Hidden, "Freeze").small())
                        .trailing(
                            div()
                                .w(px(FIELD_WIDTH - 60.))
                                .child(ui::search_field(&self.menus.filter)),
                        ),
                ),
            )
            .child(ui::panel_body().child(text::small(
                "A panel toolbar: groups, separators, a trailing search.",
            )));
        let tool = self.menus.tool;
        let pick = std::rc::Rc::new(cx.listener(|page, index: &usize, _, cx| {
            page.menus.tool = *index;
            cx.notify();
        }));
        let viewport = div()
            .relative()
            .h(px(VIEWPORT))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(p.border)
            .bg(p.sunken)
            .child(
                text::row()
                    .absolute()
                    .top(px(theme::metrics().s8))
                    .left(px(theme::metrics().s8))
                    .right(px(theme::metrics().s8))
                    .child(
                        div()
                            .flex()
                            .p(px(theme::metrics().s2))
                            .rounded(px(theme::metrics().panel_radius))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.surface)
                            .child(
                                Toolbar::new("viewport-tools", "Viewport tools")
                                    .children(TOOLS.iter().enumerate().map(
                                        |(index, (glyph, label))| {
                                            let pick = pick.clone();
                                            IconButton::new(
                                                ("viewport-tool", index),
                                                *glyph,
                                                *label,
                                            )
                                            .selected(index == tool)
                                            .on_click(move |_, window, cx| pick(&index, window, cx))
                                        },
                                    ))
                                    .separator()
                                    .child(Button::new("viewport-fit", "Fit").ghost())
                                    .child(
                                        MenuButton::new("viewport-view", "Top")
                                            .ghost()
                                            .menu(view_menu),
                                    ),
                            ),
                    )
                    .child(ui::spacer())
                    .child(
                        Segmented::new("viewport-mode", "Shading", 0)
                            .option("Wireframe")
                            .option("Shaded"),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(theme::metrics().s8))
                    .left(px(theme::metrics().s12))
                    .child(text::small(format!("Viewport · {} tool", TOOLS[tool].1))),
            );
        (
            vec![
                sample("Menu and split buttons", buttons),
                sample(
                    "Context menu",
                    sample_group("One menu description serves buttons and right-clicks")
                        .child(self.trigger("context-menu", context)),
                ),
                layers.into_any_element(),
            ],
            vec![
                sample(
                    "Menu entries",
                    sample_group(
                        "Icons, shortcut hints, a toggle, disabled, a heading, a radio group, a submenu, danger",
                    )
                    .child(preview),
                ),
                sample(
                    "Shortcuts",
                    sample_group("Click the field and press keys to rebind Grid; the sheet follows")
                        .child(HotkeyInput::new(&self.menus.hotkey))
                        .child(ShortcutSheet::new()),
                ),
                sample(
                    "Viewport toolbar",
                    sample_group("Tool modes, text buttons, a menu and a trailing switch")
                        .child(viewport),
                ),
            ],
        )
    }
}

fn run_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new()
        .item(
            MenuItem::new("Run selected drawings")
                .icon(Glyph::Run)
                .shortcut("f5"),
        )
        .item(MenuItem::new("Run from here").shortcut("shift-f5"))
        .item(MenuItem::new("Dry run, no saving"))
        .separator()
        .item(MenuItem::new("Schedule…").icon(Glyph::Calendar))
}

fn view_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new().choice(
        ["Top", "Front", "Right", "Isometric"],
        Some(0),
        |_, _, _| {},
    )
}
