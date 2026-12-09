//! Toasts: a per-window stack drawn by a root plugin above the app and its
//! dialogs, with tone timers, keyed updates, progress and a history.
use super::{Sheet, open_sheet};
use crate::button::{Button, IconButton};
use crate::icons::{Glyph, icon};
use crate::status::{count_badge, progress_bar, spinner, tone_glyph};
use crate::text;
use crate::theme::{self, Tone, palette};
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, deferred, div, px, relative,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(33);
const ENTER: Duration = Duration::from_millis(180);
/// Long enough for the fade, short enough that a dismissed toast feels gone.
pub(crate) const EXIT: Duration = Duration::from_millis(160);
const TRAVEL: f32 = 12.;
const ACCENT_EDGE: f32 = 3.;
const COUNTDOWN: f32 = 2.;
const MAX_ACTIONS: usize = 2;
const HISTORY: usize = 50;
/// Above Kit's deferred dialog and popover surfaces, so a toast raised by a
/// modal is not hidden under its backdrop.
const LAYER_PRIORITY: usize = 1000;

/// Where the toast stack sits; newest is always nearest the edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ToastPlacement {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    #[default]
    BottomRight,
}

impl ToastPlacement {
    fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopCenter | Self::TopRight)
    }
}

/// Application-wide toast behaviour; install with [`ToastSettings::set`].
#[derive(Clone, Debug)]
pub struct ToastSettings {
    pub placement: ToastPlacement,
    /// Toasts shown before older ones fold into a "+N more" stack.
    pub max_visible: usize,
    pub width: f32,
    /// Clearance at the top: keeps top placements below a title bar and ribbon.
    pub top_inset: f32,
    /// Clearance at the bottom: keeps bottom placements above a status bar.
    pub bottom_inset: f32,
    pub side_inset: f32,
    /// Body text is cut after this many lines.
    pub body_lines: usize,
    /// Neutral, info and success toasts.
    pub short: Duration,
    /// Warning toasts; danger toasts stay until dismissed.
    pub long: Duration,
}

impl Default for ToastSettings {
    fn default() -> Self {
        Self {
            placement: ToastPlacement::default(),
            max_visible: 3,
            width: 360.,
            top_inset: theme::TOP_BAR + theme::PAGE_BAR + theme::S12,
            bottom_inset: theme::STATUS_BAR + theme::S12,
            side_inset: theme::S16,
            body_lines: 3,
            short: Duration::from_secs(5),
            long: Duration::from_secs(10),
        }
    }
}

impl Global for ToastSettings {}

impl ToastSettings {
    /// How long a toast of `tone` stays, or `None` to stay until dismissed.
    pub fn timeout(&self, tone: Tone) -> Option<Duration> {
        match tone {
            Tone::Neutral | Tone::Info | Tone::Success => Some(self.short),
            Tone::Warning => Some(self.long),
            Tone::Danger => None,
        }
    }
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
    pub fn set(self, cx: &mut App) {
        cx.set_global(self);
    }
}

type ToastAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Progress {
    Busy,
    Done(f32),
}

/// A toast: tone icon and accent edge, a title, an optional body, up to two
/// compact actions and a close button. It times out by tone (see
/// [`ToastSettings`]); hover, keyboard focus and an inactive window pause it.
#[derive(Clone)]
pub struct Toast {
    tone: Tone,
    title: SharedString,
    message: SharedString,
    key: Option<SharedString>,
    duration: Option<Option<Duration>>,
    progress: Option<Progress>,
    actions: Vec<(SharedString, ToastAction)>,
    on_close: Option<ToastAction>,
}

impl Toast {
    pub fn new(
        tone: Tone,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
    ) -> Self {
        Self {
            tone,
            title: title.into(),
            message: message.into(),
            key: None,
            duration: None,
            progress: None,
            actions: Vec::new(),
            on_close: None,
        }
    }
    /// A neutral toast offering to undo what `message` reports.
    pub fn undo(
        message: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::new(Tone::Neutral, message, "").action("Undo", f)
    }
    /// A toast with the same key replaces this one in place instead of stacking.
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }
    /// Overrides the tone's timeout; `None` stays until dismissed.
    pub fn duration(mut self, duration: Option<Duration>) -> Self {
        self.duration = Some(duration);
        self
    }
    /// Stays until dismissed, whatever its tone.
    pub fn persistent(self, persistent: bool) -> Self {
        if persistent {
            self.duration(None)
        } else {
            self
        }
    }
    /// A determinate bar at `fraction` (0..=1); the toast stays while it shows.
    pub fn progress(mut self, fraction: f32) -> Self {
        self.progress = Some(Progress::Done(fraction.clamp(0., 1.)));
        self
    }
    /// A spinner in place of the tone icon; the toast stays while it shows.
    pub fn busy(mut self) -> Self {
        self.progress = Some(Progress::Busy);
        self
    }
    /// A compact button; pressing it dismisses the toast first. The first two
    /// are shown.
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push((label.into(), Rc::new(f)));
        self
    }
    /// Runs however the toast closes: timeout, dismiss or action.
    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    fn timeout(&self, settings: &ToastSettings) -> Option<Duration> {
        match (self.progress, self.duration) {
            (Some(_), _) => None,
            (None, Some(duration)) => duration,
            (None, None) => settings.timeout(self.tone),
        }
    }

    /// Show it in `window`. Without the Graphite root layer (see
    /// [`crate::init`]) it falls back to a Kit notification.
    pub fn show(self, window: &mut Window, cx: &mut App) {
        match toast_layer(window, cx) {
            Some(layer) => layer.update(cx, |layer, cx| layer.push(self, window, cx)),
            None => self.show_in_kit(window, cx),
        }
    }

    fn show_in_kit(self, window: &mut Window, cx: &mut App) {
        let autohide = self.timeout(&ToastSettings::get(cx)).is_some();
        let glyph = icon(tone_glyph(self.tone), theme::ICON).text_color(tone_color(self.tone));
        let on_close = self.on_close;
        window.push_notification(
            Notification::new()
                .icon(glyph)
                .when(!self.message.is_empty(), |note| {
                    note.title(self.title.clone())
                })
                .message(if self.message.is_empty() {
                    self.title
                } else {
                    self.message
                })
                .text_color(palette().text)
                .autohide(autohide)
                .when_some(on_close, |note, f| {
                    note.on_close(move |window, cx| f(window, cx))
                }),
            cx,
        );
    }
}

/// A short toast with no title of its own.
pub fn notify(tone: Tone, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    Toast::new(tone, message, "").show(window, cx);
}

/// Dismiss the toast shown with `key`, if any.
pub fn dismiss_toast(key: &str, window: &mut Window, cx: &mut App) {
    if let Some(layer) = toast_layer(window, cx) {
        layer.update(cx, |layer, cx| {
            if let Some(id) = layer.queue.find(key) {
                layer.dismiss(id, window, cx);
            }
        });
    }
}

/// Work whose outcome a dialog or toast reports. Dropping it cancels it.
pub type Job<T = ()> = Task<Result<T, SharedString>>;

/// Show `title` with a spinner while `job` runs, then the same toast as a
/// success with `done`'s text, or as a danger toast with the error.
pub fn toast_job<T: 'static>(
    key: impl Into<SharedString>,
    title: impl Into<SharedString>,
    job: Job<T>,
    done: impl FnOnce(&T) -> SharedString + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (key, title) = (key.into(), title.into());
    Toast::new(Tone::Neutral, title.clone(), "")
        .key(key.clone())
        .busy()
        .show(window, cx);
    window
        .spawn(cx, async move |cx| {
            let result = job.await;
            cx.update(|window, cx| {
                let toast = match &result {
                    Ok(value) => Toast::new(Tone::Success, title, done(value)),
                    Err(error) => Toast::new(Tone::Danger, title, error.clone()),
                };
                toast.key(key).show(window, cx);
            })
            .ok();
        })
        .detach();
}

/// A toast that has left the stack, for a notification centre.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastRecord {
    pub tone: Tone,
    pub title: SharedString,
    pub message: SharedString,
    pub at: Instant,
}

/// The window's toast layer: observe it to follow [`ToastLayer::unread`].
pub fn toast_layer(window: &Window, cx: &App) -> Option<Entity<ToastLayer>> {
    let root = window.root::<Root>()??;
    root.read(cx).plugin::<ToastLayer>()
}

/// Dismissed toasts, newest first, in a sheet; opening it marks them read.
pub fn open_notification_center(window: &mut Window, cx: &mut App) {
    let Some(layer) = toast_layer(window, cx) else {
        return;
    };
    layer.update(cx, |layer, cx| layer.mark_read(cx));
    open_sheet(
        move |_, cx| {
            let history = layer.read(cx).history().to_vec();
            let empty = history.is_empty();
            let clear = layer.clone();
            Sheet::new("Notifications")
                .subtitle(format!("{} earlier", history.len()))
                .children(history.into_iter().map(record_row))
                .when(empty, |sheet| sheet.child(text::hint("Nothing yet.")))
                .action(
                    Button::new("notifications-clear", "Clear")
                        .disabled(empty)
                        .on_click(move |_, _, cx| {
                            clear.update(cx, |layer, cx| layer.clear_history(cx))
                        }),
                )
        },
        window,
        cx,
    );
}

/// A bell that opens [`open_notification_center`], with the unread count.
pub fn notification_button(window: &Window, cx: &App) -> impl IntoElement + use<> {
    let unread = toast_layer(window, cx).map_or(0, |layer| layer.read(cx).unread());
    div()
        .relative()
        .flex_none()
        .child(
            IconButton::new("notification-center", Glyph::Bell, "Notifications")
                .on_click(|_, window, cx| open_notification_center(window, cx)),
        )
        .when(unread > 0, |this| {
            this.child(
                count_badge(unread.to_string())
                    .absolute()
                    .top(px(-theme::S4))
                    .right(px(-theme::S4))
                    .bg(palette().accent)
                    .text_color(palette().on_accent),
            )
        })
}

fn record_row(record: ToastRecord) -> AnyElement {
    text::row()
        .items_start()
        .gap(px(theme::S8))
        .child(div().flex_none().pt(px(theme::S2)).child(
            icon(tone_glyph(record.tone), theme::ICON_SM).text_color(tone_color(record.tone)),
        ))
        .child(
            text::column()
                .flex_1()
                .min_w_0()
                .child(text::body(record.title))
                .when(!record.message.is_empty(), |this| {
                    this.child(text::small(record.message))
                }),
        )
        .into_any_element()
}

fn tone_color(tone: Tone) -> gpui_kit::Hsla {
    match tone {
        Tone::Neutral => palette().muted,
        tone => palette().tone(tone).solid,
    }
}

struct Entry {
    id: u64,
    toast: Toast,
    total: Option<Duration>,
    left: Duration,
    leaving: Option<Duration>,
}

impl Entry {
    fn countdown(&self) -> Option<f32> {
        let total = self.total?;
        Some(self.left.as_secs_f32() / total.as_secs_f32().max(f32::EPSILON))
    }
}

/// The timing and ordering of the stack, free of any window.
#[derive(Default)]
struct Queue {
    entries: Vec<Entry>,
    next: u64,
}

impl Queue {
    /// A keyed toast replaces its namesake in place and restarts its timer.
    fn push(&mut self, toast: Toast, settings: &ToastSettings) -> u64 {
        let total = toast.timeout(settings);
        let left = total.unwrap_or_default();
        let same = toast.key.as_ref().and_then(|key| self.find(key));
        if let Some(entry) = same.and_then(|id| self.entries.iter_mut().find(|e| e.id == id)) {
            *entry = Entry {
                id: entry.id,
                toast,
                total,
                left,
                leaving: None,
            };
            return entry.id;
        }
        self.next += 1;
        self.entries.push(Entry {
            id: self.next,
            toast,
            total,
            left,
            leaving: None,
        });
        self.next
    }

    fn find(&self, key: &str) -> Option<u64> {
        self.entries
            .iter()
            .find(|e| e.leaving.is_none() && e.toast.key.as_deref() == Some(key))
            .map(|e| e.id)
    }

    fn dismiss(&mut self, id: u64) -> bool {
        match self.entries.iter_mut().find(|e| e.id == id) {
            Some(entry) if entry.leaving.is_none() => {
                entry.leaving = Some(Duration::ZERO);
                true
            }
            _ => false,
        }
    }

    /// Count down unless `paused`; returns the toasts that finished leaving.
    fn tick(&mut self, dt: Duration, paused: bool) -> Vec<Entry> {
        for entry in &mut self.entries {
            match &mut entry.leaving {
                Some(gone) => *gone += dt,
                None if entry.total.is_some() && !paused => {
                    entry.left = entry.left.saturating_sub(dt);
                    if entry.left.is_zero() {
                        entry.leaving = Some(Duration::ZERO);
                    }
                }
                None => {}
            }
        }
        let (done, kept) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|e| e.leaving.is_some_and(|gone| gone >= EXIT));
        self.entries = kept;
        done
    }

    fn is_running(&self) -> bool {
        self.entries
            .iter()
            .any(|e| e.leaving.is_some() || e.total.is_some())
    }

    /// The shown toasts, newest first, and how many older ones are folded.
    fn visible(&self, max: usize, expanded: bool) -> (Vec<&Entry>, usize) {
        let all: Vec<&Entry> = self.entries.iter().rev().collect();
        let max = if expanded { all.len() } else { max.max(1) };
        let hidden = all.len().saturating_sub(max);
        (all.into_iter().take(max).collect(), hidden)
    }
}

/// The per-window toast stack, mounted by [`crate::init`] as a root plugin.
pub struct ToastLayer {
    queue: Queue,
    focus: HashMap<u64, FocusHandle>,
    hovered: bool,
    history: Vec<ToastRecord>,
    unread: usize,
    clock: Option<Task<()>>,
}

impl RootPlugin for ToastLayer {}

impl ToastLayer {
    pub(crate) fn new(_: &mut Window, _: &mut Context<Self>) -> Self {
        Self {
            queue: Queue::default(),
            focus: HashMap::new(),
            hovered: false,
            history: Vec::new(),
            unread: 0,
            clock: None,
        }
    }

    /// Toasts that left the stack since [`Self::mark_read`], for a badge.
    pub fn unread(&self) -> usize {
        self.unread
    }
    /// Dismissed toasts, newest first.
    pub fn history(&self) -> &[ToastRecord] {
        &self.history
    }
    /// Add `record` to the history without showing a toast.
    pub fn record(&mut self, record: ToastRecord, cx: &mut Context<Self>) {
        self.history.insert(0, record);
        self.history.truncate(HISTORY);
        self.unread += 1;
        cx.notify();
    }
    pub fn mark_read(&mut self, cx: &mut Context<Self>) {
        self.unread = 0;
        cx.notify();
    }
    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        self.unread = 0;
        cx.notify();
    }
    /// Toasts on screen, leaving ones included.
    pub fn len(&self) -> usize {
        self.queue.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.queue.entries.is_empty()
    }

    fn push(&mut self, toast: Toast, window: &mut Window, cx: &mut Context<Self>) {
        let settings = ToastSettings::get(cx);
        self.queue.push(toast, &settings);
        self.run_clock(window, cx);
        cx.notify();
    }

    fn dismiss(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue.dismiss(id) {
            self.run_clock(window, cx);
            cx.notify();
        }
    }

    fn paused(&self, window: &Window) -> bool {
        self.hovered
            || !window.is_window_active()
            || self.focus.values().any(|focus| focus.is_focused(window))
    }

    fn run_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clock.is_some() {
            return;
        }
        self.clock = Some(cx.spawn_in(window, async move |this, cx| {
            let mut last = cx.background_executor().now();
            loop {
                cx.background_executor().timer(TICK).await;
                let now = cx.background_executor().now();
                let (dt, at) = (now - last, now);
                last = now;
                let running = this.update_in(cx, |this, window, cx| {
                    this.advance(dt, at, window, cx);
                    let running = this.queue.is_running();
                    if !running {
                        this.clock = None;
                    }
                    running
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn advance(&mut self, dt: Duration, at: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let paused = self.paused(window);
        for entry in self.queue.tick(dt, paused) {
            self.focus.remove(&entry.id);
            if entry.toast.progress.is_none() {
                self.history.insert(
                    0,
                    ToastRecord {
                        tone: entry.toast.tone,
                        title: entry.toast.title.clone(),
                        message: entry.toast.message.clone(),
                        at,
                    },
                );
                self.history.truncate(HISTORY);
                self.unread += 1;
            }
            if let Some(f) = entry.toast.on_close {
                f(window, cx);
            }
        }
        cx.notify();
    }

    fn card(&mut self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let settings = ToastSettings::get(cx);
        let Some(entry) = self.queue.entries.iter().find(|e| e.id == id) else {
            return div().into_any_element();
        };
        let p = palette();
        let toast = &entry.toast;
        let focus = self
            .focus
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let accent = match toast.tone {
            Tone::Neutral => p.border_strong,
            tone => p.tone(tone).solid,
        };
        let lead: AnyElement = match toast.progress {
            Some(Progress::Busy) => spinner().into_any_element(),
            _ => icon(tone_glyph(toast.tone), theme::ICON)
                .text_color(tone_color(toast.tone))
                .into_any_element(),
        };
        let leaving = entry.leaving.is_some();
        let countdown = entry.countdown();
        let actions =
            toast
                .actions
                .iter()
                .take(MAX_ACTIONS)
                .enumerate()
                .map(|(at, (label, run))| {
                    let run = run.clone();
                    Button::new(
                        ("toast-action", id as usize * MAX_ACTIONS + at),
                        label.clone(),
                    )
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dismiss(id, window, cx);
                        run(window, cx);
                    }))
                });
        let has_actions = !toast.actions.is_empty();
        // A one-line toast keeps its actions on the title line.
        let inline = toast.message.is_empty() && toast.progress.is_none();
        let actions = text::row()
            .flex_none()
            .justify_end()
            .gap(px(theme::S4))
            .when(!inline, |this| this.pt(px(theme::S4)))
            .children(actions);
        let actions = has_actions.then_some(actions);
        let (below, beside) = if inline {
            (None, actions)
        } else {
            (actions, None)
        };
        let placement = settings.placement;
        let card =
            div()
                .id(("toast", id as usize))
                .role(if matches!(toast.tone, Tone::Warning | Tone::Danger) {
                    Role::Alert
                } else {
                    Role::Status
                })
                .aria_label(toast.title.clone())
                .when(!toast.message.is_empty(), |this| {
                    this.aria_description(toast.message.clone())
                })
                .track_focus(&focus)
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.dismiss(id, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .occlude()
                .relative()
                .flex()
                .w_full()
                .overflow_hidden()
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .rounded(px(theme::PANEL_RADIUS))
                .shadow_md()
                .focus_visible(|style| style.border_color(p.accent))
                .child(div().flex_none().w(px(ACCENT_EDGE)).bg(accent))
                .child(
                    text::row()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .gap(px(theme::S8))
                        .pl(px(theme::S12 - ACCENT_EDGE))
                        .pr(px(theme::S4))
                        .py(px(theme::S8))
                        .child(div().flex_none().pt(px(theme::S2)).child(lead))
                        .child(
                            text::column()
                                .flex_1()
                                .min_w_0()
                                .gap(px(theme::S2))
                                .pt(px(theme::S2))
                                .child(
                                    text::paragraph(toast.title.clone())
                                        .text_color(p.text)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_clamp(2),
                                )
                                .when(!toast.message.is_empty(), |this| {
                                    this.child(
                                        text::hint(toast.message.clone())
                                            .line_clamp(settings.body_lines),
                                    )
                                })
                                .when_some(
                                    match toast.progress {
                                        Some(Progress::Done(f)) => Some(f),
                                        _ => None,
                                    },
                                    |this, fraction| {
                                        this.child(div().pt(px(theme::S4)).child(progress_bar(
                                            ("toast-progress", id as usize),
                                            fraction,
                                            Tone::Neutral,
                                        )))
                                    },
                                )
                                .children(below),
                        )
                        .children(beside)
                        .child(
                            IconButton::new(("toast-close", id as usize), Glyph::Close, "Dismiss")
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dismiss(id, window, cx)
                                })),
                        ),
                )
                .when_some(countdown, |this, left| {
                    this.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .h(px(COUNTDOWN))
                            .w(relative(left))
                            .bg(accent.opacity(0.6)),
                    )
                });
        let travel = if placement.is_top() { -TRAVEL } else { TRAVEL };
        if cx.reduce_motion() {
            return card.into_any_element();
        }
        if leaving {
            card.with_animation(
                ("toast-out", id as usize),
                Animation::new(EXIT),
                move |this, t| this.opacity(1. - t).mt(px(travel * t)),
            )
            .into_any_element()
        } else {
            card.with_animation(
                ("toast-in", id as usize),
                Animation::new(ENTER).with_easing(gpui_kit::ease_out_quint()),
                move |this, t| this.opacity(t).mt(px(travel * (1. - t))),
            )
            .into_any_element()
        }
    }
}

impl Render for ToastLayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.queue.entries.is_empty() {
            self.hovered = false;
            return div().into_any_element();
        }
        let settings = ToastSettings::get(cx);
        let (shown, hidden) = self.queue.visible(settings.max_visible, self.hovered);
        let ids: Vec<u64> = shown.iter().map(|e| e.id).collect();
        let mut cards: Vec<AnyElement> = ids.into_iter().map(|id| self.card(id, cx)).collect();
        let more = (hidden > 0).then(|| {
            let p = palette();
            text::row()
                .id("toast-more")
                .occlude()
                .justify_center()
                .h(px(theme::CONTROL_SM))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .rounded(px(theme::PANEL_RADIUS))
                .child(text::small(format!("+{hidden} more")))
                .into_any_element()
        });
        let placement = settings.placement;
        // Newest nearest the edge: top stacks read down, bottom stacks read up.
        if !placement.is_top() {
            cards.reverse();
        }
        let stack = text::column()
            .id("toast-stack")
            .absolute()
            .w(px(settings.width))
            .gap(px(theme::S8))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .map(|this| {
                if placement.is_top() {
                    this.top(px(settings.top_inset))
                        .children(cards)
                        .children(more)
                } else {
                    this.bottom(px(settings.bottom_inset))
                        .children(more)
                        .children(cards)
                }
            })
            .map(|this| match placement {
                ToastPlacement::TopLeft | ToastPlacement::BottomLeft => {
                    this.left(px(settings.side_inset))
                }
                ToastPlacement::TopRight | ToastPlacement::BottomRight => {
                    this.right(px(settings.side_inset))
                }
                _ => this.left(relative(0.5)).ml(px(-settings.width / 2.)),
            });
        deferred(div().absolute().size_full().child(stack))
            .with_priority(LAYER_PRIORITY)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(tone: Tone) -> Toast {
        Toast::new(tone, "Title", "")
    }

    fn shown(queue: &Queue) -> usize {
        queue.entries.iter().filter(|e| e.leaving.is_none()).count()
    }

    #[test]
    fn a_toast_times_out_by_tone() {
        let s = ToastSettings::default();
        let cases = [
            (toast(Tone::Info), s.short, true),
            (toast(Tone::Success), s.short, true),
            (toast(Tone::Warning), s.short, false),
            (toast(Tone::Warning), s.long, true),
            (toast(Tone::Danger), s.long * 10, false),
            (toast(Tone::Info).busy(), s.long, false),
            (toast(Tone::Info).persistent(true), s.long, false),
            (toast(Tone::Danger).duration(Some(s.short)), s.short, true),
        ];
        for (at, (toast, after, gone)) in cases.into_iter().enumerate() {
            let mut queue = Queue::default();
            queue.push(toast, &s);
            queue.tick(after, false);
            assert_eq!(shown(&queue) == 0, gone, "case {at}");
        }
    }

    #[test]
    fn a_paused_toast_keeps_its_time_and_leaves_after_exit() {
        let s = ToastSettings::default();
        let mut queue = Queue::default();
        queue.push(toast(Tone::Info), &s);
        queue.tick(s.short * 3, true);
        assert_eq!(shown(&queue), 1);
        assert!(queue.tick(s.short, false).is_empty(), "still fading");
        assert_eq!(queue.tick(EXIT, false).len(), 1);
        assert!(queue.entries.is_empty());
    }

    #[test]
    fn a_keyed_toast_updates_in_place() {
        let s = ToastSettings::default();
        let mut queue = Queue::default();
        let first = queue.push(toast(Tone::Info).key("plot").busy(), &s);
        queue.push(toast(Tone::Info), &s);
        let again = queue.push(toast(Tone::Success).key("plot"), &s);
        assert_eq!(first, again);
        assert_eq!(queue.entries.len(), 2);
        assert_eq!(queue.entries[0].toast.tone, Tone::Success);
        assert_eq!(queue.entries[0].total, Some(s.short));
    }

    #[test]
    fn older_toasts_fold_into_a_stack() {
        let s = ToastSettings::default();
        let mut queue = Queue::default();
        let ids: Vec<u64> = (0..5).map(|_| queue.push(toast(Tone::Info), &s)).collect();
        for (expanded, count, hidden) in [(false, 3, 2), (true, 5, 0)] {
            let (shown, folded) = queue.visible(s.max_visible, expanded);
            assert_eq!((shown.len(), folded), (count, hidden));
            assert_eq!(shown[0].id, ids[4], "newest first");
        }
    }
}
