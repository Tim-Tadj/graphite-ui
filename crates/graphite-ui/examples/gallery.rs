//! Opens the component gallery in a standalone window. The environment sets it
//! up: `GRAPHITE_UI_DARK=1` the dark theme, `GRAPHITE_UI_TAB=5` that page
//! counted from zero, `GRAPHITE_UI_OPEN=menu` one of `gallery::OVERLAYS` open
//! on its page, `GRAPHITE_UI_SIZE=1280x960` the window size and
//! `GRAPHITE_UI_BACKGROUND=1` a window that does not take the keyboard focus.
//! The window draws its own title bar, menus and ribbon.
use graphite_ui::gallery::{self, GalleryPage};
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::{Assets, TitleBar, theme};
use std::env::{var, var_os};

struct Host(Entity<GalleryPage>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::palette().surface)
            .child(self.0.clone())
    }
}

fn window_options(cx: &App) -> WindowOptions {
    let wanted = var("GRAPHITE_UI_SIZE").ok();
    let parsed = wanted.as_deref().and_then(|wanted| {
        let (width, height) = wanted.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    let (width, height) = parsed.unwrap_or((1280., 960.));
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        focus: var_os("GRAPHITE_UI_BACKGROUND").is_none(),
        ..TitleBar::window_options()
    }
}

fn main() {
    application().with_assets(Assets::default()).run(|cx| {
        graphite_ui::init(cx);
        theme::set_appearance(
            theme::Appearance::from_dark(var_os("GRAPHITE_UI_DARK").is_some()),
            cx,
        );
        let overlay = var("GRAPHITE_UI_OPEN").ok();
        let tab = var("GRAPHITE_UI_TAB").ok().and_then(|tab| tab.parse().ok());
        let tab = overlay.as_deref().and_then(gallery::overlay_page).or(tab);
        open_window(window_options(cx), cx, move |window, cx| {
            window.set_window_title("Component gallery");
            let page = cx.new(|cx| GalleryPage::new(tab.unwrap_or(0), window, cx));
            if let Some(overlay) = &overlay {
                page.update(cx, |page, cx| page.open(overlay, window, cx));
            }
            cx.new(|_| Host(page))
        })
        .expect("failed to open the gallery window");
    });
}
