//! Containers that act on keys stand aside while a text field inside them has
//! the focus: a key they stop never reaches the field as text.
use crate::TEXT_INPUT;
use gpui_kit::{App, InteractiveElement, KeyDownEvent, Window};

fn is_typing(window: &Window) -> bool {
    let contexts = window.context_stack();
    contexts.iter().any(|context| context.contains(TEXT_INPUT))
}

pub(crate) trait ContainerKeys: InteractiveElement {
    /// `on_key_down` for an element that can hold a text field.
    fn on_container_key(self, f: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_key_down(move |event, window, cx| {
            if !is_typing(window) {
                f(event, window, cx);
            }
        })
    }
}

impl<E: InteractiveElement> ContainerKeys for E {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{ThumbnailGrid, ThumbnailGridState, ThumbnailItem};
    use crate::selection::RowSelection;
    use crate::testing::open_view;
    use crate::{
        Cell, Column, Group, List, ListRow, Table, TableRow, TableState, Tree, TreeItem, TreeRow,
        TreeState, text_field,
    };
    use gpui_kit::component::input::InputState;
    use gpui_kit::{
        AnyElement, AppContext, Context, Div, Entity, Focusable, IntoElement, ParentElement,
        Render, Styled, TestAppContext, div, px,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    type Build = Box<dyn Fn(Entity<InputState>) -> AnyElement>;
    type Container = fn(&mut Window, &mut App) -> Build;

    struct Host {
        field: Entity<InputState>,
        build: Build,
        passed: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let passed = self.passed.clone();
            div()
                .size_full()
                .flex()
                .flex_col()
                .on_key_down(move |event, _, _| {
                    passed.borrow_mut().push(event.keystroke.key.clone());
                })
                .child((self.build)(self.field.clone()))
        }
    }

    fn shown(field: &Entity<InputState>) -> Div {
        div().w(px(200.)).child(text_field(field))
    }

    fn table(window: &mut Window, cx: &mut App, grouped: bool) -> Build {
        let state = cx.new(|cx| TableState::new(window, cx));
        Box::new(move |field| {
            let table = Table::new("table", &state)
                .columns([Column::new("reply", "Reply").flex()])
                .rows([0, 1], move |rows, _, _| {
                    let row = |at| match at {
                        0 => TableRow::new().cell(Cell::element(shown(&field))),
                        _ => TableRow::new().cell(Cell::text("Reply")),
                    };
                    rows.map(row).collect()
                });
            match grouped {
                true => table.group_by([Group::new("page", "Page 1", 2)]),
                false => table,
            }
            .into_any_element()
        })
    }

    const CONTAINERS: [(&str, Container); 5] = [
        ("table", |window, cx| table(window, cx, false)),
        ("grouped table", |window, cx| table(window, cx, true)),
        ("tree", |window, cx| {
            let state = cx.new(|cx| TreeState::new(window, cx));
            state.update(cx, |tree, cx| {
                tree.set_items([TreeItem::new(0, "Is layer")], cx)
            });
            Box::new(move |field| {
                Tree::new("tree", &state)
                    .checkable()
                    .renamable()
                    .rows(move |_, _, _| TreeRow::new().leading(shown(&field)))
                    .into_any_element()
            })
        }),
        ("list", |_, cx| {
            let focus = cx.focus_handle();
            let selection = Rc::new(RefCell::new(RowSelection::default()));
            Box::new(move |field| {
                let selection = selection.clone();
                List::new("list")
                    .focus(&focus)
                    .on_key(move |event, _, cx| {
                        if selection
                            .borrow_mut()
                            .key_down(event, &[0, 1], cx)
                            .is_some()
                        {
                            cx.stop_propagation();
                        }
                    })
                    .child(ListRow::new("row", "Sheet").child(shown(&field)))
                    .into_any_element()
            })
        }),
        ("thumbnail grid", |_, cx| {
            let state = cx.new(ThumbnailGridState::new);
            Box::new(move |field| {
                ThumbnailGrid::new("grid", &state, 1, move |_| {
                    ThumbnailItem::pending().overlay(shown(&field))
                })
                .into_any_element()
            })
        }),
    ];

    #[gpui_kit::test]
    fn a_field_in_a_container_gets_every_key(cx: &mut TestAppContext) {
        let steps = [
            ("shift-i s space 2 space m , space o k * ?", "Is 2 m, ok*?"),
            ("left backspace", "Is 2 m, ok?"),
            ("home delete shift-end backspace", ""),
            ("a space b ctrl-a ctrl-x", ""),
            ("ctrl-v", "a b"),
            ("ctrl-z", ""),
        ];
        let unused_by_the_field = ["left", "right", "backspace", "enter", "f2", "escape"];
        let mut wrong = Vec::new();
        for (name, container) in CONTAINERS {
            let mut window = open_view(cx, move |window, cx| Host {
                field: cx.new(|cx| InputState::new(window, cx)),
                build: container(window, cx),
                passed: Rc::default(),
            });
            let (field, passed) = window.update_view(|host, window, cx| {
                host.field.focus_handle(cx).focus(window, cx);
                (host.field.clone(), host.passed.clone())
            });
            window.settle();
            for (keys, expected) in steps {
                window.press(keys);
                let got = window.update(|_, cx| field.read(cx).value().to_string());
                if got != expected {
                    wrong.push(format!("{name}: {keys}: {got:?}, not {expected:?}"));
                }
            }
            window.update(|window, cx| field.update(cx, |f, cx| f.set_value("", window, cx)));
            passed.take();
            window.press(&unused_by_the_field.join(" "));
            if *passed.borrow() != unused_by_the_field {
                wrong.push(format!("{name}: passed on only {:?}", passed.borrow()));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
