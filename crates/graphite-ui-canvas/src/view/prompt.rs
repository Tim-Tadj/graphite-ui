use super::*;
use crate::typed::{Field, Parse, Pill, TypedShown};
use graphite_ui::gpui_kit::component::{Icon, Sizable, Size};
use graphite_ui::gpui_kit::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, Styled, div,
};
use graphite_ui::theme::typography;
use graphite_ui_view::{Flow, ToolEvent, ViewInput};

/// Pixels between the pointer and the pill (UI-ME-306), and the room the
/// pill wants before it flips to the pointer's other side.
const PILL_GAP: f64 = 16.;
const PILL_ROOM: DVec2 = DVec2::new(160., 56.);
/// The box a prompt is centred in.
const PROMPT_BOX: DVec2 = DVec2::new(320., 64.);

/// Where a prompt's entry sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    /// Below and right of a world point.
    Point(DVec2),
    /// Centred above the middle of a segment, as a calibration's length.
    Segment(DVec2, DVec2),
    /// Centred on a world point, as a volume's depth at its area's centre.
    Centre(DVec2),
}

/// A one-line entry the canvas holds beside a point while it takes the
/// keys: the value starts selected, so typing replaces it; Enter commits
/// what `parse` reads, Esc or a press on the canvas cancels, and text that
/// does not parse rings the entry in danger and commits nothing.
pub struct InlineEntry {
    value: SharedString,
    ghost: SharedString,
    parse: Parse,
    trailing: Option<Rc<dyn Fn() -> AnyElement>>,
    on_commit: Option<Commit>,
    on_cancel: Option<Cancel>,
}

type Commit = Rc<dyn Fn(f64, &mut App)>;
type Cancel = Rc<dyn Fn(&mut App)>;

impl InlineEntry {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            ghost: SharedString::default(),
            parse: crate::typed::plain_number(),
            trailing: None,
            on_commit: None,
            on_cancel: None,
        }
    }
    /// A unit shown faintly after the text, not part of it.
    pub fn ghost_suffix(mut self, unit: impl Into<SharedString>) -> Self {
        self.ghost = unit.into();
        self
    }
    /// Reads the text; plain numbers by default.
    pub fn parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'static) -> Self {
        self.parse = Arc::new(parse);
        self
    }
    /// Builds an element shown after the entry each frame, such as a unit chip.
    pub fn trailing<E: IntoElement>(mut self, element: impl Fn() -> E + 'static) -> Self {
        self.trailing = Some(Rc::new(move || element().into_any_element()));
        self
    }
    /// Takes the parsed value, once the canvas's update is done.
    pub fn on_commit(mut self, commit: impl Fn(f64, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(commit));
        self
    }
    pub fn on_cancel(mut self, cancel: impl Fn(&mut App) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(cancel));
        self
    }
}

/// An open prompt and what has been typed into it.
pub(super) struct Prompt {
    anchor: Anchor,
    entry: InlineEntry,
    text: String,
    selected: bool,
    pub(super) error: bool,
}

/// Where the pill hangs from and which way it goes: right and down. It
/// stays off the last segment's side, then flips to keep in the view; a
/// free end outside the view (a typed length past its edge) holds it at
/// the edge.
pub(super) fn pill_side(at: DVec2, from: Option<DVec2>, size: DVec2) -> (DVec2, bool, bool) {
    let away = from.map_or(DVec2::ONE, |from| at - from);
    let at = at.clamp(DVec2::ZERO, size.max(DVec2::ZERO));
    let mut right = away.x >= 0.;
    let mut down = away.y >= 0.;
    if right && at.x + PILL_GAP + PILL_ROOM.x > size.x {
        right = false;
    } else if !right && at.x - PILL_GAP - PILL_ROOM.x < 0. {
        right = true;
    }
    if down && at.y + PILL_GAP + PILL_ROOM.y > size.y {
        down = false;
    } else if !down && at.y - PILL_GAP - PILL_ROOM.y < 0. {
        down = true;
    }
    (at, right, down)
}

/// Text with a caret after it while it is the part being typed, then its
/// unit, faint.
fn field(text: &str, unit: &str, caret: bool, selected: bool, palette: &Palette) -> Div {
    let line = px(typography().small_line);
    let mut typed = div().child(text.to_owned());
    if selected && !text.is_empty() {
        typed = typed.bg(palette.accent.opacity(palette.alpha.mark));
    }
    let mut row = div().flex().items_center().child(typed);
    if caret {
        row = row.child(div().w(px(1.)).h(line).bg(palette.text));
    }
    if !unit.is_empty() {
        row = row.child(
            div()
                .pl(px(1.))
                .text_color(palette.faint)
                .child(unit.to_owned()),
        );
    }
    row
}

/// The pill's frame: a hairline box that rings accent while an entry
/// takes the keys and danger while its text does not parse.
fn shell(entry: bool, error: bool, palette: &Palette) -> Div {
    let m = theme::metrics();
    let t = typography();
    let border = match (entry, error) {
        (_, true) => palette.danger.solid,
        (true, false) => palette.accent,
        _ => palette.border,
    };
    div()
        .occlude()
        .flex()
        .flex_col()
        .gap(px(m.s2))
        .px(px(m.s8))
        .py(px(m.s4))
        .rounded(px(m.radius))
        .border_1()
        .border_color(border)
        .bg(palette.surface)
        .text_size(px(t.small))
        .line_height(px(t.small_line))
        .text_color(palette.text)
        .whitespace_nowrap()
}

fn typed_row(entry: &TypedShown, palette: &Palette) -> Div {
    let length = entry.field == Field::Length;
    let mut row = div().flex().items_center().child(field(
        &entry.length,
        &entry.unit,
        length,
        false,
        palette,
    ));
    if let Some(angle) = &entry.angle {
        let separator = div().px(px(2.)).text_color(palette.muted).child("<");
        row = row
            .child(separator)
            .child(field(angle, "°", !length, false, palette));
    }
    row
}

impl CanvasView {
    /// Opens `entry` at `anchor`, replacing (and cancelling) any prompt
    /// already open; it takes typed text and Enter, Backspace and Esc
    /// before the tools and shortcuts until it commits or cancels. Keys
    /// reach it while the canvas holds focus, and losing focus cancels it.
    pub fn prompt_at(&mut self, anchor: Anchor, entry: InlineEntry, cx: &mut Context<Self>) {
        self.cancel_prompt(cx);
        let text = entry.value.to_string();
        self.prompt = Some(Prompt {
            anchor,
            entry,
            text,
            selected: true,
            error: false,
        });
        cx.notify();
    }
    /// The text of the open prompt.
    pub fn prompting(&self) -> Option<&str> {
        self.prompt.as_ref().map(|p| p.text.as_str())
    }
    /// Closes the open prompt and calls its `on_cancel`; `false` when none was open.
    pub fn cancel_prompt(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(prompt) = self.prompt.take() else {
            return false;
        };
        if let Some(cancel) = prompt.entry.on_cancel {
            cx.defer(move |cx| cancel(cx));
        }
        cx.notify();
        true
    }
    /// Commits the open prompt's value; `false` when none is open or its
    /// text does not parse, which then shows as an error.
    pub fn commit_prompt(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(prompt) = &mut self.prompt else {
            return false;
        };
        let Some(value) = (prompt.entry.parse)(&prompt.text) else {
            prompt.error = true;
            cx.notify();
            return false;
        };
        if let Some(commit) = self.prompt.take().and_then(|p| p.entry.on_commit) {
            cx.defer(move |cx| commit(value, cx));
        }
        cx.notify();
        true
    }
    /// Typed text for the open prompt, or else the tools; `false` when
    /// neither took it, so that its key goes on as a key.
    pub(super) fn type_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if let Some(prompt) = &mut self.prompt {
            if std::mem::take(&mut prompt.selected) {
                prompt.text.clear();
            }
            prompt.text.push_str(text);
            prompt.error = false;
            cx.notify();
            return true;
        }
        let event = ToolEvent {
            world: None,
            input: ViewInput::Text(text.to_owned().into()),
            time: self.now(),
        };
        let taken = self.tools.dispatch(&event, &mut self.state) != Flow::Pass;
        self.flush(cx);
        taken
    }
    /// Enter, Esc, Backspace or Tab for the open prompt; `false` for
    /// another key or when none is open.
    pub(super) fn prompt_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(prompt) = &mut self.prompt else {
            return false;
        };
        match key {
            "enter" => _ = self.commit_prompt(cx),
            "escape" => _ = self.cancel_prompt(cx),
            "backspace" if prompt.text.is_empty() => _ = self.cancel_prompt(cx),
            "backspace" => {
                if std::mem::take(&mut prompt.selected) {
                    prompt.text.clear();
                } else {
                    prompt.text.pop();
                }
                prompt.error = false;
                cx.notify();
            }
            "tab" => {}
            _ => return false,
        }
        true
    }
    /// Holds segments horizontal or vertical in every drawing and measure
    /// tool where no snap or typed angle holds them (F8).
    pub fn set_ortho_lock(&mut self, on: bool, cx: &mut Context<Self>) {
        self.state.ortho_lock = on;
        cx.notify();
    }
    /// Polar tracking steps in degrees, such as `[15.]` or `[30., 45.]`;
    /// empty turns it off.
    pub fn set_polar_angles(&mut self, degrees: &[f32], cx: &mut Context<Self>) {
        self.state.polar_angles = degrees.to_vec();
        cx.notify();
    }

    /// The tool's readout beside the pointer, its first line the typed
    /// entry while one is open.
    pub(super) fn pill_element(&self) -> Option<AnyElement> {
        let Pill {
            at,
            from,
            lines,
            entry,
        } = self.state.pill.as_ref()?;
        let palette = &self.palette;
        let m = theme::metrics();
        let size = self.state.size;
        let at = self.state.to_screen(*at);
        let from = from.map(|p| self.state.to_screen(p));
        let mut pill = shell(
            entry.is_some(),
            entry.as_ref().is_some_and(|e| e.error),
            palette,
        );
        let skip = usize::from(entry.is_some());
        if let Some(entry) = entry {
            pill = pill.child(typed_row(entry, palette));
        }
        for line in lines.iter().skip(skip) {
            let mut row = div().flex().items_center().gap(px(m.s4));
            if let Some(glyph) = &line.glyph {
                let icon = Icon::default()
                    .path(glyph.clone())
                    .with_size(Size::Size(px(m.icon_sm)));
                row = row.child(div().text_color(palette.muted).child(icon));
            }
            pill = pill.child(row.child(line.text.clone()));
        }
        let (at, right, down) = pill_side(at, from, size);
        let gap = PILL_GAP as f32;
        let mut placed = div().absolute();
        placed = if right {
            placed.left(px(at.x as f32 + gap))
        } else {
            placed.right(px((size.x - at.x) as f32 + gap))
        };
        placed = if down {
            placed.top(px(at.y as f32 + gap))
        } else {
            placed.bottom(px((size.y - at.y) as f32 + gap))
        };
        Some(placed.child(pill).into_any_element())
    }

    /// The open prompt at its anchor, following the view.
    pub(super) fn prompt_element(&self) -> Option<AnyElement> {
        let prompt = self.prompt.as_ref()?;
        let palette = &self.palette;
        let m = theme::metrics();
        let mut row = div().flex().items_center().gap(px(m.s4)).child(field(
            &prompt.text,
            &prompt.entry.ghost,
            !prompt.selected,
            prompt.selected,
            palette,
        ));
        if let Some(trailing) = &prompt.entry.trailing {
            row = row.child(trailing());
        }
        let entry = shell(true, prompt.error, palette).child(row);
        let screen = |p: DVec2| self.state.to_screen(p);
        // An anchor near or past an edge keeps the entry in the view.
        let size = self.state.size;
        let inside =
            |corner: DVec2, room: DVec2| corner.clamp(DVec2::ZERO, (size - room).max(DVec2::ZERO));
        let (corner, align) = match prompt.anchor {
            Anchor::Point(p) => {
                let at = inside(screen(p) + DVec2::splat(m.s8 as f64), PILL_ROOM);
                return Some(
                    div()
                        .absolute()
                        .left(px(at.x as f32))
                        .top(px(at.y as f32))
                        .child(entry)
                        .into_any_element(),
                );
            }
            Anchor::Segment(a, b) => {
                let mid = (screen(a) + screen(b)) / 2.;
                (mid - DVec2::new(PROMPT_BOX.x / 2., PROMPT_BOX.y), true)
            }
            Anchor::Centre(p) => (screen(p) - PROMPT_BOX / 2., false),
        };
        let corner = inside(corner, PROMPT_BOX);
        let frame = div()
            .absolute()
            .left(px(corner.x as f32))
            .top(px(corner.y as f32))
            .w(px(PROMPT_BOX.x as f32))
            .h(px(PROMPT_BOX.y as f32))
            .flex()
            .justify_center();
        let frame = if align {
            frame.items_end().pb(px(m.s4))
        } else {
            frame.items_center()
        };
        Some(frame.child(entry).into_any_element())
    }
}
