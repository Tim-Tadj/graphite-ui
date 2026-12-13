//! Settings and shortcuts: a searchable settings body with every row mark and
//! a choice control in a row, and the shortcut editor over the gallery's own
//! commands.
use super::{GalleryPage, sample};
use crate::{
    self as ui, Button, Glyph, Segmented, SettingRow, SettingsSection, SettingsState, SettingsView,
    ShortcutEditor, ShortcutEditorState, text,
};
use gpui_kit::{AppContext, Context, Entity, ParentElement, Styled, Window, px};

/// What the sample rows edit.
struct Demo {
    theme: usize,
    compression: usize,
    journal: bool,
    scale: usize,
}

pub struct Settings {
    demo: Entity<Demo>,
    settings: Entity<SettingsState>,
    shortcuts: Entity<ShortcutEditorState>,
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let demo = cx.new(|_| Demo {
            theme: 0,
            compression: 1,
            journal: true,
            scale: 1,
        });
        cx.observe(&demo, |_, _, cx| cx.notify()).detach();
        Self {
            demo,
            settings: cx.new(|cx| SettingsState::new(window, cx)),
            shortcuts: cx.new(|cx| ShortcutEditorState::new(window, cx)),
        }
    }
}

impl GalleryPage {
    pub(super) fn settings(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let page = &self.settings;
        let demo = page.demo.read(cx);
        let (theme, compression, journal, scale) =
            (demo.theme, demo.compression, demo.journal, demo.scale);
        let set = |f: fn(&mut Demo, usize)| {
            let demo = page.demo.clone();
            move |index: &usize, _: &mut Window, cx: &mut gpui_kit::App| {
                demo.update(cx, |demo, cx| {
                    f(demo, *index);
                    cx.notify();
                })
            }
        };
        let flip = page.demo.clone();
        let reset = |f: fn(&mut Demo)| {
            let demo = page.demo.clone();
            move |_: &mut Window, cx: &mut gpui_kit::App| {
                demo.update(cx, |demo, cx| {
                    f(demo);
                    cx.notify();
                })
            }
        };
        let appearance = SettingsSection::new("appearance", "Appearance", Glyph::Sun)
            .row(
                SettingRow::new("theme", "Theme")
                    .description("Follow the system or choose a fixed look")
                    .control(
                        Segmented::new("theme", "Theme", theme)
                            .option("System")
                            .option("Light")
                            .option("Dark")
                            .on_change(set(|d, i| d.theme = i)),
                    )
                    .modified(theme != 0)
                    .on_reset(reset(|d| d.theme = 0)),
            )
            .row(
                SettingRow::new("scale", "UI scale")
                    .description("Larger text and controls; applies at once")
                    .control(
                        Segmented::new("scale", "UI scale", scale)
                            .option("90%")
                            .option("100%")
                            .option("125%")
                            .on_change(set(|d, i| d.scale = i)),
                    )
                    .modified(scale != 1)
                    .on_reset(reset(|d| d.scale = 1)),
            );
        let files = SettingsSection::new("files", "Files and saving", Glyph::Save)
            .row(
                SettingRow::new("files.compression", "Save compression")
                    .description("Fast saves quickly; Smaller makes the file smaller")
                    .control(
                        Segmented::new("compression", "Save compression", compression)
                            .option("Fast")
                            .option("Smaller")
                            .on_change(set(|d, i| d.compression = i)),
                    )
                    .modified(compression != 0)
                    .on_reset(reset(|d| d.compression = 0)),
            )
            .row(
                SettingRow::new("files.journal", "Recovery journal")
                    .description("Keep a journal so a crash loses nothing")
                    .control(
                        ui::switch("journal", "Recovery journal", journal)
                            .bare()
                            .on_click({
                                let demo = flip.clone();
                                move |on, _, cx| {
                                    demo.update(cx, |d, cx| {
                                        d.journal = !*on;
                                        cx.notify();
                                    })
                                }
                            }),
                    )
                    .modified(!journal)
                    .on_reset(reset(|d| d.journal = true)),
            )
            .row(
                SettingRow::new("files.network", "Network-drive files")
                    .description("Read into memory when opened")
                    .control(
                        ui::switch("network", "Network-drive files", true)
                            .bare()
                            .disabled(true),
                    )
                    .locked("Set by your administrator"),
            );
        let general = SettingsSection::new("general", "General", Glyph::Settings).row(
            SettingRow::new("language", "Language")
                .description("The language of menus and messages")
                .control(Button::new("language", "English").small())
                .needs_restart(true),
        );
        let view = SettingsView::new("settings", &page.settings)
            .section(general)
            .section(appearance)
            .section(files)
            .footer(Button::new("restart", "Restart now").primary());
        let reveal = {
            let state = page.settings.clone();
            Button::new("reveal", "Reveal Save compression")
                .small()
                .on_click(move |_, window, cx| {
                    state.update(cx, |state, cx| {
                        state.reveal("files.compression", window, cx)
                    })
                })
        };
        let settings = text::column()
            .gap(px(8.))
            .child(gpui_kit::div().flex().child(reveal))
            .child(ui::panel().h(px(460.)).child(view));
        let shortcuts = ui::panel()
            .h(px(420.))
            .child(ShortcutEditor::new("shortcuts", &page.shortcuts));
        text::column()
            .gap(px(crate::theme::metrics().s8))
            .child(sample("SettingsView", settings))
            .child(sample("ShortcutEditor", shortcuts))
    }
}
