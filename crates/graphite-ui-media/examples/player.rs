//! The player over a generated `TestPattern`, with no codec. `GRAPHITE_UI_DARK=1`
//! starts in the dark theme, `GRAPHITE_VIDEO_AT=12.3` opens paused at that
//! second, `GRAPHITE_UI_SIZE=960x600` sizes the window and
//! `GRAPHITE_UI_BACKGROUND=1` opens it without taking the keyboard focus.
use graphite_ui::Assets;
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::prelude::*;
use graphite_ui_media::{MediaGlyph, PlayerEvent, TestPattern, VideoPlayer, VideoPlayerState};
use std::time::Duration;

struct Demo {
    player: Entity<VideoPlayerState>,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = std::env::var("GRAPHITE_VIDEO_AT")
            .ok()
            .and_then(|at| at.parse::<f32>().ok());
        let source = TestPattern::new(Duration::from_secs(90)).with_audio(true);
        let player = cx.new(|cx| VideoPlayerState::new(source, cx).autoplay(start.is_none()));
        if let Some(at) = start {
            cx.subscribe(&player, move |_, player, event: &PlayerEvent, cx| {
                if matches!(event, PlayerEvent::Opened(_)) {
                    player.update(cx, |player, cx| {
                        player.seek(Duration::from_secs_f32(at), cx)
                    });
                }
            })
            .detach();
        }
        let focus = player.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        Self { player }
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(theme::metrics().s16))
            .bg(palette().background)
            .child(VideoPlayer::new("player", &self.player).flex_1())
    }
}

fn window_options(cx: &App) -> WindowOptions {
    let wanted = std::env::var("GRAPHITE_UI_SIZE").ok();
    let parsed = wanted.as_deref().and_then(|wanted| {
        let (width, height) = wanted.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    let (width, height) = parsed.unwrap_or((960., 600.));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        focus: std::env::var_os("GRAPHITE_UI_BACKGROUND").is_none(),
        ..WindowOptions::default()
    }
}

fn main() {
    application()
        .with_assets(Assets::default().with(MediaGlyph::ASSETS))
        .run(|cx: &mut App| {
            graphite_ui::init(cx);
            theme::set_appearance(
                theme::Appearance::from_dark(std::env::var_os("GRAPHITE_UI_DARK").is_some()),
                cx,
            );
            open_window(window_options(cx), cx, |window, cx| {
                window.set_window_title("Video player");
                cx.new(|cx| Demo::new(window, cx))
            })
            .expect("failed to open the player window");
        });
}
