use super::*;
use crate::camera::{Projection, StandardView};
use crate::cloud::PointCloud;
use crate::grid::Grid;
use crate::nav::Orbit;
use crate::nav::{Space3d, ToolContext, actions3d, presets3d};
use crate::plan::NodeKey;
use crate::scene::{Content, Layer, LayerId, Mesh, Scene};
use crate::scene::{MeshStyle, PointStyle};
use crate::section::Section;
use crate::snapshot::SnapshotContent;
use crate::source::{Geometry, NodeId, SourceNode};
use crate::volume::Volume;
use glam::{DVec2, DVec3, Vec2, Vec3};
use graphite_ui::gpui_kit::{Entity, MouseDownEvent, RenderImage, ScrollEvent, point, px};
use graphite_ui::gpui_kit::{
    Modifiers, MouseButton, ScrollDelta, TestAppContext, VisualTestContext,
};
use graphite_ui_view::{
    Clock, Degraded, FrameHook, Job, RenderBackend, SnapshotOptions, Tool, ViewQueries, actions,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

type Events = Rc<RefCell<Vec<ViewportEvent>>>;

/// A plate of points a unit apart around the origin, over a surface.
fn plate() -> Scene {
    let points = (-10..=10)
        .flat_map(|x| (-10..=10).map(move |y| DVec3::new(f64::from(x), f64::from(y), 0.)));
    let cloud = PointCloud::from_world(&points.collect::<Vec<_>>());
    let corner = DVec3::new(-10.5, -10.5, -0.01);
    let floor = Mesh::grid(corner, DVec2::splat(21.), [2, 2], &[0.; 4]);
    Scene::new()
        .with(Layer::points("plate", cloud, PointStyle::default()))
        .with(Layer::mesh("floor", floor, MeshStyle::default()))
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Viewport3d>, Events, &mut VisualTestContext) {
    cx.update(graphite_ui::init);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = Viewport3d::new(plate(), cx);
        let mut preset = view.preset().clone();
        preset.nav.transition_ms = 0.;
        view.set_preset(preset);
        view
    });
    let events = Events::default();
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ViewportEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    settle(cx);
    (view, events, cx)
}

#[gpui::test]
fn corner_overlays_never_overlap(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    view.update(cx, |view, cx| {
        view.update_scene(cx, |scene| {
            let height = crate::scene::ColorBy::Height {
                ramp: crate::scene::Ramp::Viridis,
                range: None,
            };
            scene.layers_mut()[0]
                .point_style_mut()
                .expect("points")
                .color = height;
        })
    });
    let names = [
        "viewport-zoom",
        "viewport-scale-bar",
        "viewport-legend",
        "viewport-stats",
    ];
    for (width, height) in [(1280., 800.), (640., 400.), (420., 300.)] {
        cx.simulate_resize(graphite_ui::gpui_kit::size(px(width), px(height)));
        settle(cx);
        let bounds = names.map(|name| cx.debug_bounds(name).expect(name));
        for (i, a) in bounds.iter().enumerate() {
            for (j, b) in bounds.iter().enumerate().skip(i + 1) {
                assert!(
                    !a.intersects(b),
                    "{} and {} at {width}x{height}: {a:?} {b:?}",
                    names[i],
                    names[j]
                );
            }
        }
    }
}

#[test]
fn frames_keep_device_resolution_up_to_the_cap() {
    for (logical, scale, max_pixels, expected) in [
        (Vec2::new(640., 400.), 2., 3_000_000, Some((1280, 800))),
        (Vec2::new(640., 400.), 1.5, 3_000_000, Some((960, 600))),
        (Vec2::new(1920., 1200.), 2., 2_304_000, Some((1920, 1200))),
        (Vec2::new(1000., 10.), 1., 100, Some((100, 1))),
        (Vec2::new(0., 400.), 1., 3_000_000, None),
        (Vec2::new(640., 400.), 1., 0, None),
    ] {
        assert_eq!(
            frame_size(logical, scale, max_pixels),
            expected,
            "{logical} at {scale}"
        );
    }
}

#[gpui::test]
fn replaced_frames_release_their_textures(cx: &mut TestAppContext) {
    let (view, events, cx) = open(cx);
    let image = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            view.shown.as_ref().expect("a frame").image.clone()
        })
    };
    let in_atlas = |image: &Arc<RenderImage>, cx: &mut VisualTestContext| {
        cx.update(|window, _| window.has_image_atlas_entry(image))
    };
    let mut images = vec![image(cx)];
    assert!(in_atlas(&images[0], cx));
    for step in 1..=6 {
        view.update(cx, |view, cx| {
            view.move_camera(cx, |camera, _| camera.eye.x += 0.1)
        });
        settle(cx);
        images.push(image(cx));
        let (old, new) = (&images[step - 1], &images[step]);
        assert_ne!(old.id, new.id, "move {step} drew a frame");
        assert!(in_atlas(new, cx) && !in_atlas(old, cx), "move {step}");
        assert_eq!(
            Arc::strong_count(old),
            1,
            "only the test holds frame {step}"
        );
    }
    assert!(view.read_with(cx, |view, _| view.retired.is_empty()));
    let presented = |event: &ViewportEvent| matches!(event, ViewportEvent::FramePresented(_));
    let frames = events
        .borrow()
        .iter()
        .filter(|event| presented(event))
        .count();
    assert_eq!(frames, 6, "one frame per move");
}

#[gpui::test]
fn no_frame_starts_while_two_are_on_their_way_back(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    for (reading, starts) in [(0, true), (1, true), (IN_FLIGHT, false)] {
        let started = view.update(cx, |view, cx| {
            view.reading += reading;
            view.move_camera(cx, |camera, _| camera.eye.y += 0.1);
            let started = view.job.is_some();
            view.reading -= reading;
            view.resume(cx);
            started
        });
        assert_eq!(started, starts, "with {reading} in flight");
        settle(cx);
        let caught_up = view.read_with(cx, |view, _| view.requested == view.revision);
        assert!(caught_up, "a held frame starts once one comes back");
    }
}

#[gpui::test]
fn the_clock_drives_frame_hooks_that_change_the_scene_and_camera(cx: &mut TestAppContext) {
    /// Hides the floor from time 2 on and lifts the eye with the time.
    struct Animate(LayerId);
    impl FrameHook<Space3d> for Animate {
        fn before_plan(&mut self, clock: &Clock, cx: &mut ToolContext) -> bool {
            let hide = clock.time() >= 2.;
            if let Some(layer) = Arc::make_mut(&mut cx.scene).get_mut(self.0) {
                layer.visible = !hide;
            }
            cx.camera.eye.z = 50. + clock.time();
            clock.is_playing()
        }
    }
    let (view, events, cx) = open(cx);
    view.update(cx, |view, cx| {
        let floor = view.scene().layers()[1].id;
        view.add_hook(Box::new(Animate(floor)), cx);
        let now = view.now();
        assert!(
            !view.animate(now, false, cx),
            "a paused clock asks no frames"
        );
        assert_eq!(view.camera().eye.z, 50.);
        for (time, visible) in [(1., true), (3., false)] {
            view.set_time(time, cx);
            view.animate(now, false, cx);
            assert_eq!(view.scene().get(floor).unwrap().visible, visible);
            assert_eq!(view.camera().eye.z, 50. + time);
        }
        view.set_rate(2., cx);
        view.play(cx);
        assert!(view.animate(now, false, cx));
        assert!(
            view.animate(now + 0.5, false, cx),
            "frames go on while playing"
        );
        assert_eq!(view.clock().time(), 4.);
        assert_eq!(view.camera().eye.z, 54.);
        view.pause(cx);
    });
    let times: Vec<f64> = (events.borrow().iter())
        .filter_map(|event| match event {
            ViewportEvent::TimeChanged(time) => Some(*time),
            _ => None,
        })
        .collect();
    assert_eq!(times, [1., 3., 3., 3., 4., 4.]);
}

#[gpui::test]
fn view_commands_ease_unless_motion_is_reduced(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    view.update(cx, |view, cx| {
        let mut preset = view.preset().clone();
        preset.nav.transition_ms = 250.;
        view.set_preset(preset);
        for reduced in [false, true] {
            view.move_camera(cx, |camera, _| camera.eye.x += 3.);
            let before = *view.camera();
            view.look(StandardView::Top, cx);
            let target = *view.transition.as_ref().expect("eases").target();
            assert_eq!(*view.camera(), before, "it starts where it was");
            let now = view.now();
            let later = if reduced { now } else { now + 0.125 };
            assert_eq!(view.animate(later, reduced, cx), !reduced);
            let moved = *view.camera() != before && *view.camera() != target;
            assert_eq!(moved, !reduced, "half way, unless reduced");
            view.animate(now + 1., reduced, cx);
            assert_eq!(*view.camera(), target);
            assert!(view.transition.is_none());
        }
    });
}

#[gpui::test]
fn snapshots_draw_at_their_size_and_list_what_they_leave_out(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    let mut options = SnapshotOptions::default();
    (options.size, options.scale, options.transparent) = (Some((300, 200)), 2., true);
    for (content, left_out) in [
        (SnapshotContent::Frame, &[][..]),
        (SnapshotContent::Composited, &["stats", "zoom_control"][..]),
    ] {
        let job = view.update(cx, |view, cx| view.snapshot(&options, content, cx));
        let taken = Rc::new(RefCell::new(None));
        let into = taken.clone();
        cx.update(|_, cx| {
            cx.spawn(async move |_| *into.borrow_mut() = job.await)
                .detach()
        });
        cx.run_until_parked();
        let snapshot = taken.borrow_mut().take().expect("a snapshot");
        assert_eq!(snapshot.image.dimensions(), (600, 400));
        assert_eq!(snapshot.left_out, left_out, "{content:?}");
        assert_eq!(
            snapshot.image.get_pixel(0, 0)[3],
            0,
            "the background is clear"
        );
    }
}

#[gpui::test]
fn a_replaced_cloud_leaves_the_gpu(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    let old = view.read_with(cx, |view, _| match &view.scene().layers()[0].content {
        Content::Points { cloud, .. } => Arc::downgrade(cloud.chunks()[0].shared_positions()),
        _ => unreachable!("the plate is points"),
    });
    // The weak handle keeps the address from being reused by new data.
    let key = old.as_ptr().cast::<u8>() as usize;
    let on_gpu = view.read_with(cx, |view, _| {
        matches!(view.backend(), Some(RenderBackend::Gpu { .. }))
    });
    assert_eq!(crate::gpu::cached(key), on_gpu, "uploaded while shown");
    view.update(cx, |view, cx| view.set_scene(plate(), cx));
    settle(cx);
    assert_eq!(old.strong_count(), 0, "nothing holds the old cloud");
    assert!(!crate::gpu::cached(key), "its upload is evicted");
}

#[gpui::test]
fn pointer_wheel_and_keys_drive_the_camera(cx: &mut TestAppContext) {
    let (view, events, cx) = open(cx);
    let camera = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| *view.camera());
    let on_screen = |world: DVec3, cx: &mut VisualTestContext| {
        let at = view.read_with(cx, |view, _| view.screen_position(world).expect("in view"));
        DVec2::new(f32::from(at.x).into(), f32::from(at.y).into())
    };
    let under = |at: DVec2, cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| view.queries().point_at(at).expect("plate"))
    };
    let middle = view.read_with(cx, |view, _| view.size() / 2.);
    let none = Modifiers::default();
    let start = middle + DVec2::new(-60., 40.);
    let at = |p: DVec2| point(px(p.x as f32), px(p.y as f32));
    let (from, to) = (at(start), at(start + DVec2::new(50., -20.)));
    let drag = |button, modifiers, cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(from, button, modifiers);
        cx.simulate_mouse_move(to, button, modifiers);
        cx.simulate_mouse_up(to, button, modifiers);
        settle(cx);
    };

    let orbit = Orbit::default();
    let (fitted, pivot) = (camera(cx), under(start, cx));
    drag(MouseButton::Left, none, cx);
    let ((heading, elevation), turned) = (orbit.angles(&fitted), orbit.angles(&camera(cx)));
    let rate = orbit.options.radians_per_pixel;
    assert!((turned.0 - (heading - 50. * rate)).abs() < 1e-9);
    assert!((turned.1 - (elevation - 20. * rate)).abs() < 1e-9);
    assert!(
        on_screen(pivot, cx).distance(start) < 0.5,
        "it turns about the press"
    );

    for button in [MouseButton::Right, MouseButton::Middle] {
        let (before, grabbed) = (camera(cx), under(start, cx));
        drag(button, none, cx);
        let after = camera(cx);
        assert_eq!(after.orientation, before.orientation, "{button:?} pans");
        let travel = on_screen(grabbed, cx) - start;
        assert!(
            travel.distance(DVec2::new(50., -20.)) < 0.5,
            "{button:?} moved {travel}"
        );
    }

    cx.simulate_keystrokes("7 f");
    settle(cx);
    assert!(
        camera(cx).forward().distance(DVec3::NEG_Z) < 1e-9,
        "7 looks down"
    );
    assert!(on_screen(DVec3::ZERO, cx).distance(middle) < 0.5, "F fits");
    cx.simulate_keystrokes("5");
    assert_eq!(camera(cx).projection, Projection::Orthographic);
    cx.simulate_keystrokes("5 1");
    assert_eq!(camera(cx).projection, Projection::Perspective);
    assert!(
        camera(cx).forward().distance(DVec3::Y) < 1e-9,
        "1 looks north"
    );
    cx.simulate_keystrokes("7 f");
    settle(cx);

    let corner = DVec3::new(4., 3., 0.);
    let at = on_screen(corner, cx);
    let position = point(px(at.x as f32), px(at.y as f32));
    let distance = camera(cx).depth(corner);
    events.borrow_mut().clear();
    cx.simulate_mouse_move(position, None, none);
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..ScrollEvent::default()
    });
    settle(cx);
    assert!((camera(cx).depth(corner) - distance / 1.2).abs() < 1e-6);
    let slip = on_screen(corner, cx).distance(at);
    assert!(slip < 1., "the point under the cursor moved {slip} px");

    let held = on_screen(corner, cx);
    let held = point(px(held.x as f32), px(held.y as f32));
    cx.simulate_click(held, none);
    let layer = view.read_with(cx, |view, _| view.scene().layers()[0].id);
    let pick = Pick {
        layer,
        node: None,
        instance: None,
        element: Element::Point(14 * 21 + 13),
        id: None,
        position: corner,
        normal: None,
    };
    let found = |wanted: &ViewportEvent| events.borrow().contains(wanted);
    assert!(
        found(&ViewportEvent::Hovered(Some(pick))),
        "{:?}",
        events.borrow()
    );
    assert!(found(&ViewportEvent::Picked(pick)));

    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: held,
        modifiers: none,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(held, MouseButton::Left, none);
    settle(cx);
    assert!(
        on_screen(corner, cx).distance(middle) < 0.5,
        "a double click centres"
    );
}

#[gpui::test]
fn tools_measure_on_snapped_points_and_select_by_region_and_click(cx: &mut TestAppContext) {
    use crate::measure::{MeasureKind, MeasureTool};
    use crate::selection::SelectTool;
    let (view, events, cx) = open(cx);
    view.update(cx, |view, cx| {
        view.look(StandardView::Top, cx);
        view.fit(cx);
    });
    settle(cx);
    let none = Modifiers::default();
    let screen = |world: DVec3, nudge: f32, cx: &mut VisualTestContext| {
        let at = view.read_with(cx, |view, _| view.screen_position(world).expect("in view"));
        point(at.x + px(nudge), at.y + px(nudge))
    };
    let set_tool = |tool: Box<dyn Tool<Space3d>>, cx: &mut VisualTestContext| {
        view.update(cx, |view, _| {
            let (tools, tool_cx) = view.tools_mut();
            tools.set_tool(tool, tool_cx);
        })
    };

    set_tool(Box::new(MeasureTool::new(MeasureKind::Distance)), cx);
    let (a, b) = (DVec3::ZERO, DVec3::new(3., 4., 0.));
    for corner in [a, b] {
        let near = screen(corner, 2., cx);
        cx.simulate_mouse_move(near, None, none);
        cx.simulate_click(near, none);
    }
    let measured: Vec<_> = (events.borrow().iter())
        .filter_map(|event| match event {
            ViewportEvent::Measured(m) => Some(m.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(measured.len(), 1, "two clicks measure once");
    assert_eq!(
        measured[0].points,
        [a, b],
        "the clicks snapped to the points"
    );
    assert_eq!(measured[0].length(), 5.);

    set_tool(Box::new(SelectTool::new()), cx);
    view.update(cx, |view, cx| {
        view.update_options(cx, |o| {
            o.occlusion = crate::selection::Occlusion::VisibleOnly
        })
    });
    settle(cx);
    let (low, high) = (DVec3::new(-2.5, -2.5, 0.), DVec3::new(2.5, 2.5, 0.));
    let (from, to) = (screen(low, 0., cx), screen(high, 0., cx));
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    settle(cx);
    let plate = view.read_with(cx, |view, _| view.scene().layers()[0].id);
    let selected = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let set = view.selection();
            (set.elements(plate).map_or(0, |r| r.len()), set.len())
        })
    };
    assert_eq!(selected(cx), (25, 25), "a window holds 5 by 5 points");
    let corner = view.read_with(cx, |view, _| view.selected_center);
    assert_eq!(
        corner,
        Some(DVec3::ZERO),
        "the selection's middle is a pivot"
    );

    for (step, expected) in [(1, (25, 25)), (2, (0, 0))] {
        view.update(cx, |view, cx| view.run_command(actions::CANCEL, cx));
        assert_eq!(
            selected(cx),
            expected,
            "cancel {step}: the tool, then the selection"
        );
    }
    let at = screen(DVec3::new(1., 1., 0.), 0., cx);
    cx.simulate_click(at, none);
    assert_eq!(selected(cx), (1, 1), "a click selects what it hits");
    let changes = (events.borrow().iter())
        .filter(|event| matches!(event, ViewportEvent::SelectionChanged(_)))
        .count();
    assert_eq!(changes, 3);
}

use crate::source::GeometrySource;
use glam::DVec4;
use graphite_ui::gpui_kit::BackgroundExecutor;

/// A source of one solid whose `section` answers exactly, fails or is
/// not offered.
/// A one-node source that counts its loads, changes from time 5 and
/// locates id 7 far from its root.
#[derive(Debug, Default)]
struct Timed {
    loads: std::sync::atomic::AtomicUsize,
}

impl GeometrySource for Timed {
    fn root(&self) -> SourceNode {
        SourceNode {
            id: NodeId(0),
            bounds: crate::scene::Aabb::from_points([DVec3::ZERO, DVec3::ONE]),
            error: 0.,
            refine: crate::source::Refine::Replace,
        }
    }
    fn children(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
        Job::spawn(executor, |_| Some(Vec::new()))
    }
    fn load(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
        self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mesh = Mesh::grid(DVec3::ZERO, DVec2::ONE, [2, 2], &[0.; 4]);
        Job::spawn(executor, move |_| Some(Geometry::Mesh(Arc::new(mesh))))
    }
    fn locate(&self, id: u64, executor: &BackgroundExecutor) -> Job<Option<crate::scene::Aabb>> {
        let at = DVec3::new(100., 100., 0.);
        let found = (id == 7).then(|| crate::scene::Aabb::from_points([at - 1., at + 1.]));
        Job::spawn(executor, move |_| Some(found))
    }
    fn set_time(&self, time: f64) -> Vec<NodeId> {
        if time >= 5. {
            vec![NodeId(0)]
        } else {
            Vec::new()
        }
    }
}

#[gpui::test]
fn sources_reload_what_the_clock_changes_and_fit_what_they_locate(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let (view, _, cx) = open(cx);
    let source = Arc::new(Timed::default());
    let id = view.update(cx, |view, cx| {
        let mut id = LayerId::default();
        view.update_scene(cx, |scene| {
            id = scene.push(Layer::source("timed", source.clone(), Default::default()));
        });
        id
    });
    // Time, then the loads so far.
    for (time, loads) in [(None, 1), (Some(1.), 1), (Some(5.), 2), (Some(5.), 2)] {
        if let Some(time) = time {
            view.update(cx, |view, cx| view.set_time(time, cx));
        }
        settle(cx);
        assert_eq!(source.loads.load(Ordering::SeqCst), loads, "{time:?}");
    }
    view.update(cx, |view, cx| view.fit_located(id, 7, cx));
    settle(cx);
    view.read_with(cx, |view, _| {
        let at = view
            .screen_position(DVec3::new(100., 100., 0.))
            .expect("in view");
        let at = DVec2::new(f64::from(f32::from(at.x)), f64::from(f32::from(at.y)));
        let centre = view.size() / 2.;
        assert!(at.distance(centre) < 1., "{at} is not centred at {centre}");
    });
}

#[gpui::test]
fn a_new_scene_never_draws_the_nodes_of_the_last(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    let sourced = |x: f64| {
        let floor = Mesh::grid(DVec3::new(x, 0., 0.), DVec2::splat(1.), [2, 2], &[0.; 4]);
        let source = crate::source::MemorySource::new(Geometry::Mesh(Arc::new(floor)));
        Scene::new().with(Layer::source(
            "streamed",
            Arc::new(source),
            Default::default(),
        ))
    };
    let (a, b) = (sourced(0.), sourced(2.));
    let key = NodeKey {
        layer: b.layers()[0].id,
        node: NodeId(0),
    };
    let at = |view: &Viewport3d| view.nodes.get(&key).map(|g| g.bounds().min.x);
    view.update(cx, |view, cx| view.set_scene(a, cx));
    settle(cx);
    view.read_with(cx, |view, _| assert_eq!(at(view), Some(0.)));
    view.update(cx, |view, cx| view.set_scene(b, cx));
    view.read_with(cx, |view, _| {
        assert_eq!(at(view), None, "the last scene's node")
    });
    settle(cx);
    view.read_with(cx, |view, _| assert_eq!(at(view), Some(2.)));
}

#[derive(Debug)]
struct Sectioned {
    solid: Arc<crate::solid::Solid>,
    answer: Option<bool>,
}

impl GeometrySource for Sectioned {
    fn root(&self) -> SourceNode {
        let bounds = self.solid.mesh().bounds();
        SourceNode {
            id: NodeId(0),
            bounds,
            error: 0.,
            refine: crate::source::Refine::Replace,
        }
    }
    fn children(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
        Job::spawn(executor, |_| Some(Vec::new()))
    }
    fn load(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
        let solid = Geometry::Solid(self.solid.clone());
        Job::spawn(executor, move |_| Some(solid))
    }
    fn section(&self, _: DVec4, executor: &BackgroundExecutor) -> Option<Job<Vec<Vec<DVec3>>>> {
        let exact = self.answer?;
        let square = [(-4., -4.), (4., -4.), (4., 4.), (-4., 4.)]
            .map(|(x, y)| DVec3::new(x, y, 3.))
            .to_vec();
        Some(Job::spawn(executor, move |_| exact.then(|| vec![square])))
    }
}

#[gpui::test]
fn sections_cap_solids_that_picks_name(cx: &mut TestAppContext) {
    use crate::scene::SourceStyle;
    use crate::solid::{CapStyle, Solid, SolidStyle};
    let (view, _, cx) = open(cx);
    let block = crate::solid::tests::cube(DVec3::new(-4., -4., 1.), DVec3::new(4., 4., 5.));
    let solid = Arc::new(Solid::new(block).expect("closed"));
    let style = SolidStyle::new(MeshStyle::default(), CapStyle::new([200, 60, 60]));
    let sourced = |answer| {
        let source = Arc::new(Sectioned {
            solid: solid.clone(),
            answer,
        });
        Layer::source("block", source, SourceStyle::default())
    };
    // Content; then whether the cap is exact and whether it failed.
    for (case, layer, exact, failed) in [
        (
            "solid",
            Layer::solid("block", solid.clone(), style),
            false,
            false,
        ),
        ("exact source", sourced(Some(true)), true, false),
        ("failing source", sourced(Some(false)), false, true),
        ("source without sections", sourced(None), false, false),
    ] {
        let id = view.update(cx, |view, cx| {
            let mut id = LayerId::default();
            view.update_scene(cx, |scene| {
                *scene = plate();
                id = scene.push(layer);
                scene.set_sections([Section::plane(DVec3::Z * 3., -DVec3::Z)]);
            });
            view.look(StandardView::Top, cx);
            view.fit(cx);
            id
        });
        for _ in 0..4 {
            settle(cx);
        }
        view.read_with(cx, |view, _| {
            let pending = view.quality().0.iter().any(|d| d.layer == "block");
            assert_eq!(pending, failed, "{case}: only a failure is reported");
            let cap = view.drawn_caps.first().expect(case);
            assert_eq!((cap.exact, cap.failed), (exact, failed), "{case}");
            let at = view.screen_position(DVec3::new(1., 1., 3.));
            let pick = view.pick_at(at.expect("in view"));
            let element = pick.filter(|p| p.layer == id).map(|p| p.element);
            assert!(
                matches!(element, Some(Element::Cap { section: 0, .. })),
                "{case}: {pick:?}"
            );
            let normal = pick.and_then(|p| p.normal).expect(case);
            assert!((normal.z.abs() - 1.).abs() < 1e-9, "{case}: {normal}");
        });
    }
}

#[gpui::test]
fn volumes_load_their_isosurfaces_and_pick_their_grid_points(cx: &mut TestAppContext) {
    use crate::volume::{Slice, TransferFunction, VolumeData, VolumeStyle, iso_node};
    let (view, _, cx) = open(cx);
    let n = 17;
    let values: Vec<f32> = (0..n * n * n)
        .map(|i| Vec3::new((i % n) as f32, (i / n % n) as f32, (i / n / n) as f32))
        .map(|p| p.distance(Vec3::splat(8.)))
        .collect();
    let volume = Arc::new(
        Volume::new([n; 3], Vec3::ONE, VolumeData::F32(values.into()))
            .with_origin(DVec3::new(-8., -8., 2.)),
    );
    let opaque =
        TransferFunction::new(crate::scene::Ramp::Gray, [(0., 1.), (0.35, 1.), (0.36, 0.)]);
    let centre = |z: usize| Element::Voxel(8 + n * (8 + n * z));
    // Style, the point picked from above, and what is found there.
    for (style, top, found) in [
        (
            VolumeStyle::Iso {
                values: vec![6.],
                surface: MeshStyle::default(),
            },
            16.,
            &[Element::Triangle(0)][..],
        ),
        (
            VolumeStyle::Slices {
                slices: vec![Slice::axis(2, 10.)],
                ramp: crate::scene::Ramp::Gray,
                range: None,
            },
            10.,
            &[centre(8)],
        ),
        (
            VolumeStyle::RayMarch(opaque),
            15.,
            &[centre(12), centre(13)],
        ),
    ] {
        let case = format!("{style:?}");
        let id = view.update(cx, |view, cx| {
            let mut id = LayerId::default();
            view.update_scene(cx, |scene| {
                *scene = plate();
                id = scene.push(Layer::volume("ball", volume.clone(), style.clone()));
            });
            view.look(StandardView::Top, cx);
            view.fit(cx);
            id
        });
        for _ in 0..4 {
            settle(cx);
        }
        view.read_with(cx, |view, _| {
            let pending = |d: &graphite_ui_view::Degradation| d.what == Degraded::Pending;
            assert!(!view.quality().0.iter().any(pending), "{case}");
            let at = view
                .screen_position(DVec3::new(0., 0., top))
                .expect("in view");
            let pick = view.pick_at(at).filter(|p| p.layer == id).expect(&case);
            let element = match pick.element {
                Element::Triangle(_) => Element::Triangle(0),
                other => other,
            };
            assert!(found.contains(&element), "{case}: {pick:?}");
            if let VolumeStyle::Iso { .. } = style {
                assert_eq!(pick.node, Some(iso_node(6., 0)), "{case}");
            }
        });
    }
}

#[gpui::test]
fn keys_motion_bookmarks_and_the_grid_reach_the_camera(cx: &mut TestAppContext) {
    let (view, _, cx) = open(cx);
    view.update(cx, |view, cx| {
        let saved = view.bookmark("start");
        let layer = view.scene().layers()[1].id;

        let mut game = presets3d::game();
        game.nav.transition_ms = 0.;
        view.set_preset(game);
        let before = *view.camera();
        let forward = actions3d::MOVE_FORWARD;
        assert!(view.hold("w", forward, true, cx));
        let now = view.now();
        assert!(view.animate(now, false, cx) && view.animate(now + 0.5, false, cx));
        let ahead = |view: &Viewport3d| (view.camera().eye - before.eye).dot(before.forward());
        assert!(ahead(view) > 0., "W walks forward");
        view.hold("w", forward, false, cx);
        assert!(!view.animate(now + 1., false, cx), "and stops on release");
        let walked = ahead(view);
        assert!(view.run_command(forward, cx));
        assert!(ahead(view) > walked, "the command steps once");

        view.set_preset(presets3d::cad());
        let turned = *view.camera();
        view.motion(MotionInput::Axes([0., 0., 0., 0., 40., 0.]), cx);
        assert_ne!(
            view.camera().orientation,
            turned.orientation,
            "a twist orbits"
        );

        view.update_scene(cx, |scene| scene.get_mut(layer).unwrap().visible = false);
        view.set_time(30., cx);
        view.apply_bookmark(&saved, cx);
        view.animate(view.now() + 1., false, cx);
        assert_eq!(*view.camera(), saved.camera);
        assert!(view.scene().get(layer).unwrap().visible);
        assert_eq!(view.clock().time(), 0., "the bookmark's time");

        view.look_from(DVec3::Z, cx);
        view.animate(view.now() + 1., false, cx);
        assert!(view.camera().forward().distance(DVec3::NEG_Z) < 1e-9);

        let camera = *view.camera();
        let shown = view.drawn_scene(&camera, view.size()).layers().len();
        view.update_options(cx, |options| options.grid = Some(Grid::default()));
        let drawn = view.drawn_scene(&camera, view.size());
        let grid = &drawn.layers()[shown..];
        assert_eq!(grid.len(), 2, "two levels of grid");
        assert!(grid.iter().all(|layer| layer.reference && !layer.pickable));
        assert_eq!(
            drawn.bounds(),
            view.scene().bounds(),
            "the grid is not fitted"
        );
    });
}
