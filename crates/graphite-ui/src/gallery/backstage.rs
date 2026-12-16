//! The backstage: a navigation rail and the page it selects.
use super::GalleryPage;
use crate::theme;
use crate::{
    self as ui, Backstage, BackstageItem, BackstageState, Button, Glyph, TextExt, backstage_state,
    text,
};
use gpui_kit::{
    Context, Div, Entity, FocusHandle, InteractiveElement, ParentElement, Styled, Window, div, px,
};

pub struct BackstageSample {
    state: Entity<BackstageState>,
    page_focus: FocusHandle,
    open: bool,
}

impl BackstageSample {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let state = backstage_state(window, cx);
        state.update(cx, |state, cx| state.open(window, cx));
        Self {
            state,
            page_focus: cx.focus_handle(),
            open: true,
        }
    }
}

const PAGES: [(&str, &str, &str); 5] = [
    (
        "start",
        "Start",
        "Begin here: the pages a document opens with.",
    ),
    ("recent", "Recent", "The drawings opened most recently."),
    (
        "export",
        "Export",
        "Write the current drawing out in another form.",
    ),
    (
        "settings",
        "Settings",
        "Preferences for how the application behaves.",
    ),
    (
        "help",
        "Help",
        "Guides and shortcuts for using the application.",
    ),
];

fn page_body(id: &str, page_focus: &FocusHandle) -> Div {
    let (_, title, body) = PAGES
        .iter()
        .find(|(page, _, _)| *page == id)
        .copied()
        .unwrap_or(PAGES[0]);
    text::column()
        .track_focus(page_focus)
        .p(px(theme::metrics().s16))
        .gap(px(theme::metrics().s8))
        .child(text::heading(title))
        .child(text::body(body))
        .child(text::small("Focus this page, then press Escape: the backstage closes.").muted())
}

impl GalleryPage {
    pub(super) fn backstage_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let sample = &mut self.backstage;
        if !sample.open {
            let state = sample.state.clone();
            let page = cx.weak_entity();
            return div().h(px(520.)).child(
                ui::panel()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        text::column()
                            .items_center()
                            .gap(px(theme::metrics().s12))
                            .child(text::body("The backstage is closed."))
                            .child(
                                Button::new("gallery-backstage-open", "Open backstage")
                                    .primary()
                                    .on_click(move |_, window, cx| {
                                        state.update(cx, |state, cx| state.open(window, cx));
                                        page.update(cx, |page, cx| {
                                            page.backstage.open = true;
                                            cx.notify();
                                        })
                                        .ok();
                                    }),
                            ),
                    ),
            );
        }
        let page = cx.weak_entity();
        let selected = sample.state.read(cx).selected().map(str::to_owned);
        div()
            .flex()
            .flex_col()
            .h(px(520.))
            .child(
                Backstage::new("gallery-backstage", &sample.state)
                    .item(BackstageItem::new("start", "Start").glyph(Glyph::Home))
                    .item(BackstageItem::new("recent", "Recent").glyph(Glyph::Clock))
                    .item(BackstageItem::new("export", "Export").glyph(Glyph::File))
                    .separator()
                    .item(
                        BackstageItem::new("archive", "Archive")
                            .glyph(Glyph::File)
                            .enabled(false),
                    )
                    .footer_item(BackstageItem::new("settings", "Settings").glyph(Glyph::Settings))
                    .footer_item(BackstageItem::new("help", "Help").glyph(Glyph::Help))
                    .on_close(move |_, cx| {
                        page.update(cx, |page, cx| {
                            page.backstage.open = false;
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(page_body(
                        selected.as_deref().unwrap_or("start"),
                        &sample.page_focus,
                    )),
            )
            .child(
                text::small("Back or Escape closes it and returns focus to where it was.")
                    .muted()
                    .pt(px(theme::metrics().s8)),
            )
    }
}
