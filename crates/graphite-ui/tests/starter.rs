//! The starter example opens, runs its commands, toasts, and keeps its layout
//! across a restart.
#[allow(dead_code)]
#[path = "../examples/starter.rs"]
mod starter;

use graphite_ui::gpui_kit::{self, Role, TestAppContext};
use graphite_ui::testing::{self, By};
use graphite_ui::toast_layer;
use starter::Starter;

fn tab(name: &str) -> By {
    By::role(Role::Button, name)
}

#[gpui_kit::test]
fn the_starter_saves_and_restores_its_layout(cx: &mut TestAppContext) {
    let path =
        std::env::temp_dir().join(format!("graphite-starter-test-{}.json", std::process::id()));
    std::fs::remove_file(&path).ok();

    let first = path.clone();
    let mut window =
        testing::open_view(cx, move |window, cx| Starter::new(first, None, window, cx));
    assert!(window.find(tab("Notes")).is_some());
    assert!(window.find(tab("Document 1")).is_some());
    assert!(window.find(tab("Document 2")).is_none());

    assert!(window.command("file.new"));
    window.click(tab("Document 2"));
    assert!(window.command("file.save"));
    let toasts = window.update(|window, cx| toast_layer(window, cx).map(|l| l.read(cx).len()));
    assert_eq!(toasts, Some(1));

    let saved = starter::load(&path).expect("the layout was saved");
    std::fs::remove_file(&path).ok();
    let mut restored = testing::open_view(cx, move |window, cx| {
        Starter::new(path, Some(saved), window, cx)
    });
    for name in ["Notes", "Document 1", "Document 2"] {
        assert!(restored.find(tab(name)).is_some(), "{name} came back");
    }
}
