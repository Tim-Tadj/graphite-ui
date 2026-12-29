//! Toasts: a per-window stack drawn by a root plugin above the app and its
//! dialogs, with tone timers, keyed updates, progress and a history.
use super::{Sheet, open_sheet};
use crate::button::{Button, IconButton};
use crate::icons::{Glyph, icon};
use crate::motion;
use crate::status::{count_badge, progress_bar, spinner, tone_glyph};
use crate::strings::Text;
use crate::text;
use crate::theme::{self, Tone, palette};
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, Global, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Task, WeakFocusHandle, Window, deferred, div, px, relative,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(33);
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
            top_inset: theme::metrics().top_bar + theme::metrics().page_bar + theme::metrics().s12,
            bottom_inset: theme::metrics().status_bar + theme::metrics().s12,
            side_inset: theme::metrics().s16,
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
        Self::new(Tone::Neutral, message, "").action(Text::Undo.get(), f)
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

    /// Show it in `window`. [`crate::init`] registers the layer it needs.
    pub fn show(self, window: &mut Window, cx: &mut App) {
        if let Some(layer) = toast_layer(window, cx) {
            layer.update(cx, |layer, cx| layer.push(self, window, cx));
        }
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
            Sheet::new(Text::Notifications.get())
                .subtitle(format!("{} earlier", history.len()))
                .children(history.into_iter().map(record_row))
                .when(empty, |sheet| {
                    sheet.child(text::hint(Text::NothingYet.get()))
                })
                .action(
                    Button::new("notifications-clear", Text::Clear.get())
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
            IconButton::new(
                "notification-center",
                Glyph::Bell,
                Text::Notifications.get(),
            )
            .on_click(|_, window, cx| open_notification_center(window, cx)),
        )
        .when(unread > 0, |this| {
            this.child(
                count_badge(unread.to_string())
                    .absolute()
                    .top(px(-theme::metrics().s4))
                    .right(px(-theme::metrics().s4))
                    .bg(palette().accent)
                    .text_color(palette().on_accent),
            )
        })
}

fn record_row(record: ToastRecord) -> AnyElement {
    text::row()
        .items_start()
        .gap(px(theme::metrics().s8))
        .child(
            div().flex_none().pt(px(theme::metrics().s2)).child(
                icon(tone_glyph(record.tone), theme::metrics().icon_sm)
                    .text_color(tone_color(record.tone)),
            ),
        )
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
    fn tick(&mut self, dt: Duration, paused: bool, exit: Duration) -> Vec<Entry> {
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
            .partition(|e| e.leaving.is_some_and(|gone| gone >= exit));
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
    /// What last had the focus outside the stack.
    outside: Option<WeakFocusHandle>,
    /// The always-drawn fallback holder: a toast close lands here when the
    /// last real focus is gone, so the window is never left with no focus.
    /// Its element wraps the whole window content (see `decorate`), which
    /// also makes it the ancestor every drawn check walks up to.
    root_focus: FocusHandle,
    /// Who held the focus before the current press, for `decorate`.
    before_press: Rc<RefCell<Option<FocusHandle>>>,
    hovered: bool,
    history: Vec<ToastRecord>,
    unread: usize,
    clock: Option<Task<()>>,
}

impl RootPlugin for ToastLayer {
    fn decorate(
        &self,
        surface: AnyElement,
        _: &Root,
        _: &mut Window,
        _: &mut App,
    ) -> impl IntoElement {
        let before_press = self.before_press.clone();
        let recorded = self.before_press.clone();
        let root = self.root_focus.clone();
        div()
            .id("toast-root")
            .track_focus(&self.root_focus)
            // The wrapper is an ancestor of every press: remember who held
            // the focus before it, and give it back if the wrapper took it.
            .capture_any_mouse_down(move |_, window, cx| {
                *recorded.borrow_mut() = window.focused(cx);
            })
            .on_mouse_up(gpui_kit::MouseButton::Left, move |_, window, cx| {
                if window.focused(cx).is_some_and(|f| f == root)
                    && let Some(prev) = before_press
                        .borrow()
                        .clone()
                        .filter(|prev| root.contains(prev, window))
                {
                    prev.focus(window, cx);
                }
            })
            .size_full()
            .child(surface)
            .into_any_element()
    }
}

impl ToastLayer {
    pub(crate) fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            queue: Queue::default(),
            focus: HashMap::new(),
            outside: None,
            root_focus: cx.focus_handle(),
            before_press: Rc::new(RefCell::new(None)),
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

    /// Remember what holds the focus outside the stack, when anything does:
    /// a moment with no focus must not erase the last real holder.
    fn capture_outside(&mut self, window: &Window, cx: &App) {
        if self.focused_toast(window, cx).is_some() {
            return;
        }
        let Some(focused) = window.focused(cx) else {
            return;
        };
        if focused == self.root_focus {
            return;
        }
        self.outside = Some(focused.downgrade());
    }

    fn push(&mut self, toast: Toast, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_outside(window, cx);
        let settings = ToastSettings::get(cx);
        self.queue.push(toast, &settings);
        self.return_focus(false, window, cx);
        self.run_clock(window, cx);
        cx.notify();
    }

    fn dismiss(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue.dismiss(id) {
            self.return_focus(true, window, cx);
            self.run_clock(window, cx);
            cx.notify();
        }
    }

    fn focused_toast(&self, window: &Window, cx: &App) -> Option<u64> {
        let mut toasts = self.focus.iter();
        let (id, _) = toasts.find(|(_, focus)| focus.contains_focused(window, cx))?;
        Some(*id)
    }

    /// After a toast closes, the focus must land somewhere drawn: a focus
    /// nothing draws takes no keys, so shortcuts would be dead. This runs on
    /// every close route, including closes where no toast ever held the
    /// focus (a mouse click never puts it there), and it never takes the
    /// focus from a live element outside the stack.
    fn return_focus(&mut self, closed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focused) = window.focused(cx) {
            if focused == self.root_focus {
                return;
            }
            match self.focused_toast(window, cx) {
                Some(id) => {
                    let max = ToastSettings::get(cx).max_visible;
                    let (shown, _) = self.queue.visible(max, self.hovered);
                    if shown.iter().any(|e| e.id == id && e.leaving.is_none()) {
                        return;
                    }
                }
                // An element outside the stack holds the focus, drawn or
                // not yet drawn (focused this update): never take it away.
                None => return,
            }
        } else if !closed {
            return;
        }
        self.restore(window, cx);
    }

    /// Whether the handle's element was drawn in the most recently rendered
    /// frame: the root wrapper is an ancestor of everything drawn, so a
    /// handle it does not contain was not drawn. Alive is not drawn: an
    /// element can keep its handle while no longer rendering.
    fn drawn(&self, handle: &FocusHandle, window: &Window) -> bool {
        self.root_focus.contains(handle, window)
    }

    /// Hand the focus to the last real holder when it is still drawn, else
    /// walk the tab stops to the first drawn element outside the stack,
    /// else to the root fallback. A stop inside the app's own scope runs
    /// its shortcuts; the root wrapper, outside every scope, is last.
    fn restore(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(candidate) = self.outside.as_ref().and_then(WeakFocusHandle::upgrade)
            && self.drawn(&candidate, window)
        {
            candidate.focus(window, cx);
            return;
        }
        let mut first: Option<WeakFocusHandle> = None;
        loop {
            window.focus_next(cx);
            let Some(focused) = window.focused(cx) else {
                break;
            };
            if focused != self.root_focus && self.focused_toast(window, cx).is_none() {
                return;
            }
            let held = focused.downgrade();
            if first == Some(held.clone()) {
                break;
            }
            first = first.or(Some(held));
        }
        self.root_focus.focus(window, cx);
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
        let exit = motion::exit_step(cx).duration;
        let leaving: Vec<u64> = self
            .queue
            .entries
            .iter()
            .filter(|e| e.leaving.is_some())
            .map(|e| e.id)
            .collect();
        let gone = self.queue.tick(dt, paused, exit);
        let started_leaving = self
            .queue
            .entries
            .iter()
            .any(|e| e.leaving.is_some() && !leaving.contains(&e.id));
        self.return_focus(started_leaving || !gone.is_empty(), window, cx);
        for entry in gone {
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
            _ => icon(tone_glyph(toast.tone), theme::metrics().icon)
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
            .gap(px(theme::metrics().s4))
            .when(!inline, |this| this.pt(px(theme::metrics().s4)))
            .children(actions);
        let actions = has_actions.then_some(actions);
        let (below, beside) = if inline {
            (None, actions)
        } else {
            (actions, None)
        };
        let placement = settings.placement;
        let card = div()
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
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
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
            .rounded(px(theme::metrics().panel_radius))
            .shadow_md()
            .focus_visible(|style| style.border_color(p.accent))
            .child(
                div()
                    .flex_none()
                    .w(px(theme::metrics().toast_edge))
                    .bg(accent),
            )
            .child(
                text::row()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(theme::metrics().s8))
                    .pl(px(theme::metrics().s12 - theme::metrics().toast_edge))
                    .pr(px(theme::metrics().s4))
                    .py(px(theme::metrics().s8))
                    .child(div().flex_none().pt(px(theme::metrics().s2)).child(lead))
                    .child(
                        text::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::metrics().s2))
                            .pt(px(theme::metrics().s2))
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
                                    this.child(div().pt(px(theme::metrics().s4)).child(
                                        progress_bar(
                                            ("toast-progress", id as usize),
                                            toast.title.clone(),
                                            fraction,
                                            Tone::Neutral,
                                        ),
                                    ))
                                },
                            )
                            .children(below),
                    )
                    .children(beside)
                    .child(
                        IconButton::new(
                            ("toast-close", id as usize),
                            Glyph::Close,
                            Text::Dismiss.get(),
                        )
                        .small()
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.dismiss(id, window, cx)),
                        ),
                    ),
            )
            .when_some(countdown, |this, left| {
                this.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .h(px(theme::metrics().toast_countdown))
                        .w(relative(left))
                        .bg(accent.opacity(theme::palette().alpha.countdown)),
                )
            });
        let travel = if placement.is_top() {
            -theme::metrics().toast_travel
        } else {
            theme::metrics().toast_travel
        };
        let id = id as usize;
        if leaving {
            motion::dismiss(card, ("toast-out", id), travel, cx)
        } else {
            motion::present(card, ("toast-in", id), travel, cx)
        }
    }
}

impl Render for ToastLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.capture_outside(window, cx);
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
                .h(px(theme::metrics().control_sm))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .rounded(px(theme::metrics().panel_radius))
                .child(text::small(Text::ToastMore.fill(&[("count", &hidden)])))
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
            .gap(px(theme::metrics().s8))
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.hovered = *hovered;
                this.return_focus(false, window, cx);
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
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::menu::{Menu, MenuItem, context_menu};
    use crate::testing::{self, By, TestWindow};
    use gpui_kit::{TestAppContext, TestSupportExt};
    use std::cell::RefCell;

    const EXIT: Duration = Duration::from_millis(120);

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
            (toast(Tone::Info).duration(None), s.long, false),
            (toast(Tone::Danger).duration(Some(s.short)), s.short, true),
        ];
        for (at, (toast, after, gone)) in cases.into_iter().enumerate() {
            let mut queue = Queue::default();
            queue.push(toast, &s);
            queue.tick(after, false, EXIT);
            assert_eq!(shown(&queue) == 0, gone, "case {at}");
        }
    }

    #[test]
    fn a_paused_toast_keeps_its_time_and_leaves_after_exit() {
        let s = ToastSettings::default();
        let mut queue = Queue::default();
        queue.push(toast(Tone::Info), &s);
        queue.tick(s.short * 3, true, EXIT);
        assert_eq!(shown(&queue), 1);
        assert!(queue.tick(s.short, false, EXIT).is_empty(), "still fading");
        assert_eq!(queue.tick(EXIT, false, EXIT).len(), 1);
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

    /// Two places for the focus; each writes the keys it is sent.
    struct Host {
        page: Option<FocusHandle>,
        /// False keeps the page handle but draws nothing for it.
        page_shown: bool,
        other: FocusHandle,
        keys: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let places = [
                ("page", self.page.clone().filter(|_| self.page_shown)),
                ("other", Some(self.other.clone())),
            ];
            let row = text::row().id("places").key_context("command_scope");
            let row = context_menu(row, |_, _| Menu::new().item(MenuItem::new("Copy")));
            row.children(places.into_iter().filter_map(|(name, focus)| {
                let keys = self.keys.clone();
                let place = div()
                    .id(name)
                    .size(px(40.))
                    .track_focus(&focus?)
                    .test_support();
                Some(place.on_key_down(move |_, _, _| keys.borrow_mut().push(name)))
            }))
        }
    }

    type Win = TestWindow<Host>;
    /// Its name, what closes the toast, and the place that gets the keys then.
    type Closing = (&'static str, fn(&mut Win), Option<&'static str>);

    fn show(win: &mut Win, title: &'static str) {
        let other = win.update_view(|host, _, _| host.other.clone());
        win.update(|window, cx| {
            Toast::new(Tone::Info, title, "")
                .key(title)
                .action("Undo", |_, _| {})
                .action("Go", move |window, cx| other.focus(window, cx))
                .show(window, cx)
        });
        win.settle();
    }

    fn show_three(win: &mut Win) {
        for title in ["two", "three", "four"] {
            show(win, title);
        }
    }

    fn focus(win: &mut Win, title: &'static str) {
        win.update(|window, cx| {
            let layer = toast_layer(window, cx).expect("a layer").read(cx);
            let id = layer.queue.find(title).expect("a toast");
            layer.focus[&id].clone().focus(window, cx);
        });
        win.settle();
    }

    fn dismiss(win: &mut Win, title: &'static str) {
        win.update(|window, cx| dismiss_toast(title, window, cx));
    }

    fn on_root(win: &mut Win) -> bool {
        win.update(|window, cx| {
            let layer = toast_layer(window, cx).expect("a layer").read(cx);
            window.focused(cx) == Some(layer.root_focus.clone())
        })
    }

    fn run_cases(cx: &mut TestAppContext, cases: &[Closing]) {
        for &(case, close, after) in cases {
            let mut win = testing::open_view(cx, |_, cx| Host {
                page: Some(cx.focus_handle()),
                page_shown: true,
                other: cx.focus_handle(),
                keys: Rc::default(),
            });
            win.update(|window, _| window.activate_window());
            win.click("page");
            show(&mut win, "one");
            close(&mut win);
            for when in ["at once", "once it is gone"] {
                let held = win.update(|window, cx| window.focused(cx));
                assert!(held.is_some(), "{case}, {when}: the focus is held");
                let keys = win.update_view(|host, _, _| host.keys.clone());
                keys.take();
                win.press("a");
                assert_eq!(keys.take().last().copied(), after, "{case}, {when}");
                win.advance(EXIT * 2);
            }
        }
    }

    #[gpui_kit::test]
    fn a_closed_toast_returns_the_focus(cx: &mut TestAppContext) {
        let page = Some("page");
        let other = Some("other");
        let cases: [Closing; 13] = [
            ("dismiss", |win| win.click(By::name("Dismiss")), page),
            (
                "dismiss with a menu open",
                |win| {
                    win.right_click("page");
                    win.click(By::name("Dismiss"));
                },
                page,
            ),
            ("action", |win| win.click(By::name("Undo")), page),
            (
                "action that moves the focus",
                |win| win.click(By::name("Go")),
                other,
            ),
            (
                "escape",
                |win| {
                    focus(win, "one");
                    win.press("escape");
                },
                page,
            ),
            (
                "dismiss_toast",
                |win| {
                    focus(win, "one");
                    dismiss(win, "one");
                },
                page,
            ),
            (
                "timeout",
                |win| {
                    // The timer runs while a button of the toast has the focus.
                    win.press("tab tab");
                    win.advance(ToastSettings::default().short + TICK);
                },
                page,
            ),
            (
                "pushed out by newer ones",
                |win| {
                    focus(win, "one");
                    win.hover("page");
                    show_three(win);
                },
                page,
            ),
            (
                "folded when the pointer leaves",
                |win| {
                    show_three(win);
                    // A card hides the stack from the pointer; the gap does not.
                    let [upper, lower] = [3_usize, 4].map(|id| {
                        let button = win.find(By::id(("toast-close", id)));
                        button.expect("a toast").bounds().center()
                    });
                    win.click_at(upper + (lower - upper) / 2.);
                    focus(win, "one");
                    win.hover("page");
                },
                page,
            ),
            (
                "opened after a move of the focus",
                |win| {
                    win.click("other");
                    focus(win, "one");
                    win.press("escape");
                },
                other,
            ),
            (
                "the focus is elsewhere",
                |win| {
                    focus(win, "one");
                    win.click("other");
                    dismiss(win, "one");
                },
                other,
            ),
            (
                "one after the other",
                |win| {
                    show(win, "two");
                    focus(win, "one");
                    focus(win, "two");
                    dismiss(win, "one");
                    win.press("escape");
                },
                page,
            ),
            (
                "the focus is in another toast",
                |win| {
                    show(win, "two");
                    focus(win, "two");
                    dismiss(win, "one");
                },
                None,
            ),
        ];
        run_cases(cx, &cases);
    }

    #[gpui_kit::test]
    fn a_closed_toast_keeps_a_live_focus(cx: &mut TestAppContext) {
        let page = Some("page");
        let other = Some("other");
        let cases: [Closing; 8] = [
            (
                "blurred while it is up",
                |win| {
                    focus(win, "one");
                    win.update(|window, cx| window.blur(cx));
                    win.settle();
                    focus(win, "one");
                    win.press("escape");
                },
                page,
            ),
            (
                "its place is gone",
                |win| {
                    focus(win, "one");
                    win.update_view(|host, _, cx| {
                        host.page = None;
                        host.other = host.other.clone().tab_stop(true);
                        cx.notify();
                    });
                    win.press("escape");
                },
                other,
            ),
            (
                "blurred then Dismiss",
                |win| {
                    win.update(|window, cx| window.blur(cx));
                    win.settle();
                    win.click(By::name("Dismiss"));
                },
                page,
            ),
            (
                "blurred then action",
                |win| {
                    win.update(|window, cx| window.blur(cx));
                    win.settle();
                    win.click(By::name("Undo"));
                },
                page,
            ),
            (
                "blurred then timeout",
                |win| {
                    win.update(|window, cx| window.blur(cx));
                    win.settle();
                    win.advance(ToastSettings::default().short + TICK);
                },
                page,
            ),
            (
                "holder removed, focus outside",
                |win| {
                    win.update_view(|host, _, cx| {
                        host.page = None;
                        host.other = host.other.clone().tab_stop(true);
                        cx.notify();
                    });
                    win.settle();
                    win.click(By::name("Dismiss"));
                },
                other,
            ),
            (
                "holder undrawn but kept",
                |win| {
                    focus(win, "one");
                    win.update_view(|host, _, cx| {
                        host.page_shown = false;
                        host.other = host.other.clone().tab_stop(true);
                        cx.notify();
                    });
                    win.press("escape");
                },
                other,
            ),
            (
                "a press on a blank area",
                |win| {
                    let at = win
                        .find(By::id("page"))
                        .expect("the page")
                        .bounds()
                        .bottom_left();
                    win.click_at(at + gpui_kit::point(px(0.), px(40.)));
                },
                page,
            ),
        ];
        run_cases(cx, &cases);
    }

    #[gpui_kit::test]
    fn a_closed_toast_lands_on_the_root_when_nothing_was_focused(cx: &mut TestAppContext) {
        let mut win = testing::open_view(cx, |_, cx| Host {
            page: Some(cx.focus_handle()),
            page_shown: true,
            other: cx.focus_handle(),
            keys: Rc::default(),
        });
        win.update(|window, _| window.activate_window());
        show(&mut win, "one");
        win.click(By::name("Dismiss"));
        win.settle();
        assert!(on_root(&mut win), "the root holds the focus");
    }

    #[gpui_kit::test]
    fn a_toast_shown_in_the_update_that_focuses_keeps_that_focus(cx: &mut TestAppContext) {
        let mut win = testing::open_view(cx, |_, cx| Host {
            page: Some(cx.focus_handle()),
            page_shown: true,
            other: cx.focus_handle(),
            keys: Rc::default(),
        });
        win.update(|window, _| window.activate_window());
        win.click("page");
        win.update_view(|host, window, cx| {
            window.focus(&host.other, cx);
            Toast::new(Tone::Info, "one", "").show(window, cx);
        });
        win.settle();
        win.advance(TICK);
        let keys = win.update_view(|host, _, _| host.keys.clone());
        keys.take();
        win.press("a");
        assert_eq!(keys.take().last().copied(), Some("other"));
    }

    #[gpui_kit::test]
    fn a_toast_closed_in_the_update_that_focuses_keeps_that_focus(cx: &mut TestAppContext) {
        let mut win = testing::open_view(cx, |_, cx| Host {
            page: Some(cx.focus_handle()),
            page_shown: true,
            other: cx.focus_handle(),
            keys: Rc::default(),
        });
        win.update(|window, _| window.activate_window());
        win.click("page");
        show(&mut win, "one");
        win.update_view(|host, window, cx| {
            window.focus(&host.other, cx);
            dismiss_toast("one", window, cx);
        });
        win.settle();
        let keys = win.update_view(|host, _, _| host.keys.clone());
        keys.take();
        win.press("a");
        assert_eq!(keys.take().last().copied(), Some("other"));
    }
}
