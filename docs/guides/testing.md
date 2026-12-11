# Testing your application

The `test-support` feature adds `graphite_ui::testing`: open a view or an
element in a themed headless window, drive it as a person would, and read what
it shows to accessibility. It builds on GPUI's test context, so nothing needs a
display or a GPU.

```toml
[dev-dependencies]
graphite-ui = { git = "https://github.com/Tim-Tadj/graphite-ui", features = ["test-support"] }
```

Run tests with `#[gpui_kit::test]`, not `#[test]`: it supplies the
`TestAppContext`. The starter's own test,
[`tests/starter.rs`](../../crates/graphite-ui/tests/starter.rs), is a complete
example.

| To | Use |
| --- | --- |
| Open a view you wrote | `testing::open_view(cx, \|window, cx\| MyView::new(window, cx))` |
| Open one component or a snippet | `testing::open_element(cx, \|_, _\| Button::new("go", "Go"))` |
| Find an element | `By::id("go")`, `By::name("Save")`, `By::role(Role::Button, "Save")` |
| Click, double-click, right-click, hover | `click`, `double_click`, `right_click`, `hover`; `click_with` holds Ctrl or Shift |
| Turn the wheel | `scroll(by, ScrollDelta::Pixels(point(px(0.), px(-80.))))` |
| Press keys, type | `press("ctrl-s")`, `press("down down enter")`, `type_text("abc")` after clicking the field |
| Run a command | `command("file.save")` runs its handler; `dispatch_command` sends it to the focused view |
| Move the clock | `advance(Duration::from_secs(1))` so timers, toasts and animations fire |
| Read the result | `find`, `find_all`, `snapshots`, `texts`, then `update_view` for your own state |

Both openers wrap the window in Kit's `Root`, so dialogs, sheets, toasts and
tool windows work, and call `graphite_ui::init` with the light theme once per
test app. The feature turns on GPUI's and Kit's own test support, which builds
some twenty-five crates more (`proptest` among them) in test builds only, and
makes Cargo write the unbuilt `gpui-fast` into `Cargo.lock`, which holds
`taffy` at 0.15.0. A headless window gets no frame callbacks: wait for a
canvas's size with `CanvasEvent::Resized`, not `on_next_frame`.

## A test

```rust
use graphite_ui::testing::{self, By};
use graphite_ui::gpui_kit::{self, TestAppContext};

#[gpui_kit::test]
fn save_asks_for_a_name(cx: &mut TestAppContext) {
    let mut window = testing::open_view(cx, |window, cx| Editor::new(window, cx));
    window.click(By::name("Title"));
    window.type_text("Plan");
    window.press("ctrl-s");
    assert!(window.update_view(|editor, _, _| editor.saved));
}
```

`find` returns `None` for no match and panics for several; the click helpers
panic with every observed element path when the target is absent or ambiguous,
so a typo is easy to see.

## What an element reports

`ElementSnapshot` carries the role, accessible name (`label`), value, checked,
selected, expanded and disabled state, focus and bounds that screen readers
read. Assert on those rather than on pixels:

```rust
let save = window.find(By::role(Role::Button, "Save")).unwrap();
assert_eq!(save.disabled(), Some(false));
```

Only elements built from Kit, `Button`, `row` and `choice` register for
observation; a bare `div` with a click handler is invisible to `By::name` and
`By::role`, which is also what the [accessibility check](../contributing.md)
relies on. Give such an element an id and use `By::id`.

## Pictures

`capture()` returns an `RgbaImage` only when the window has a renderer, and the
test app has none, so it returns an error saying so. What is possible here:

- `painted_quads()` counts the rectangles of the last frame, enough to show
  that something drew.
- `texts()` lists the text that Kit's text components painted; plain GPUI text
  is not in it, so read a name or value from `find` instead.
- `scripts/capture-gallery.ps1` takes real light and dark pictures of a gallery
  page on Windows, see [contributing](../contributing.md).
