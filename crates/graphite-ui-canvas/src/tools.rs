use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::paint::{Paint, ShapeStyle, Stroke, Token};
use crate::state::{CanvasEvent, CanvasState, Space2d};
use glam::DVec2;
use graphite_ui_view::{
    Button, Flow, Modifiers, SelectGesture, SelectOp, Tool, ToolEvent, ViewInput,
};

struct Press {
    start: DVec2,
    modifiers: Modifiers,
    clicks: usize,
    boxing: bool,
}

/// Click to select, drag on empty space for a box, with the canvas's
/// selection policy and containment; Space held leaves the drag to panning.
#[derive(Default)]
pub struct SelectTool {
    press: Option<Press>,
    /// Pixels a press moves before it becomes a box.
    pub threshold: f64,
}

impl SelectTool {
    pub fn new() -> Self {
        Self {
            press: None,
            threshold: 3.,
        }
    }

    fn box_overlay(from: DVec2, to: DVec2, cx: &mut CanvasState) {
        let corners =
            [from, DVec2::new(to.x, from.y), to, DVec2::new(from.x, to.y)].map(|c| cx.to_world(c));
        let mut painter = Painter::new();
        let leftwards = to.x < from.x;
        let style = ShapeStyle::filled(Paint::Faded(Token::Accent, 0.12)).stroke(Stroke::hairline(
            if leftwards {
                Paint::Faded(Token::Accent, 0.6)
            } else {
                Paint::Token(Token::Accent)
            },
        ));
        painter.polygon(&corners, &style);
        cx.set_overlay(Some(painter.finish()));
    }
}

impl Tool<Space2d> for SelectTool {
    fn id(&self) -> &str {
        "canvas.select"
    }

    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                position,
                modifiers,
                clicks,
            } if !cx.is_held("space") => {
                self.press = Some(Press {
                    start: *position,
                    modifiers: *modifiers,
                    clicks: *clicks,
                    boxing: false,
                });
                Flow::Consumed
            }
            ViewInput::Move { position, .. } => {
                let Some(press) = &mut self.press else {
                    return Flow::Pass;
                };
                if !press.boxing && press.start.distance(*position) >= self.threshold.max(1.) {
                    press.boxing = cx.pick(press.start).is_none();
                }
                if press.boxing {
                    let start = press.start;
                    Self::box_overlay(start, *position, cx);
                }
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                position,
                ..
            } => {
                let Some(press) = self.press.take() else {
                    return Flow::Pass;
                };
                if press.boxing {
                    cx.set_overlay(None);
                    let gesture = SelectGesture::Box {
                        from: press.start,
                        to: *position,
                    };
                    let containment = cx.containment.resolve(&gesture);
                    let corners = [
                        press.start,
                        *position,
                        DVec2::new(press.start.x, position.y),
                        DVec2::new(position.x, press.start.y),
                    ];
                    let rect = WorldRect::from_points(corners.map(|c| cx.to_world(c)));
                    let hits = cx.region(rect, containment);
                    let op = cx.selection_policy.op(press.modifiers, &gesture);
                    cx.select(op, &hits);
                    return Flow::Consumed;
                }
                let op = cx
                    .selection_policy
                    .op(press.modifiers, &SelectGesture::Click);
                match cx.pick(press.start) {
                    Some(pick) => {
                        cx.select(op, &[pick.key()]);
                        cx.emit(if press.clicks >= 2 {
                            CanvasEvent::DoubleClicked(pick)
                        } else {
                            CanvasEvent::Clicked(pick)
                        });
                    }
                    None if op == SelectOp::Replace => {
                        cx.clear_selection();
                    }
                    None => {}
                }
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }

    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        let had = self.press.take().is_some();
        cx.set_overlay(None);
        had
    }
}
