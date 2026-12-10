//! Panes, the sidebar, long lists with pinned headers and window breakpoints.
use super::{GalleryPage, sample, sample_group};
use crate::theme::{self, palette};
use crate::{
    self as ui, Badge, Breakpoint, Button, Glyph, Pane, PaneGroup, ResizableState, SidebarGroup,
    SidebarItem, TextExt, Tone, VirtualListState, VirtualRow, text,
};
use gpui_kit::{
    AppContext, Axis, Context, Div, Entity, IntoElement, ParentElement, Styled, Window, div, px,
};

const SECTIONS: usize = 40;
const NAV: [(Glyph, &str); 3] = [
    (Glyph::Folder, "Drawings"),
    (Glyph::Layers, "Layers"),
    (Glyph::Terminal, "Output"),
];
/// Sheet counts down the list: one line, two lines, three lines of detail.
const DETAIL_LINES: [usize; 5] = [0, 1, 0, 2, 1];

pub struct Panes {
    group: Entity<ResizableState>,
    sizes: Vec<f32>,
    middle_hidden: bool,
    pub(super) sidebar_collapsed: bool,
    nav: usize,
    list: Entity<VirtualListState>,
}

impl Panes {
    pub fn new(cx: &mut Context<GalleryPage>) -> Self {
        let list = cx.new(|cx| {
            let mut list = VirtualListState::new("gallery-virtual-list");
            list.set_rows(rows(), cx);
            list
        });
        Self {
            group: cx.new(|_| ResizableState::default()),
            sizes: Vec::new(),
            middle_hidden: false,
            sidebar_collapsed: false,
            nav: 0,
            list,
        }
    }
}

fn rows() -> Vec<VirtualRow> {
    let m = theme::metrics();
    (0..SECTIONS)
        .flat_map(|section| {
            let header = VirtualRow::header(m.section_band, move |_, _| {
                text::row()
                    .size_full()
                    .px(px(theme::metrics().s12))
                    .border_b_1()
                    .border_color(palette().border)
                    .child(text::section_label(format!("Sheet set {}", section + 1)))
            });
            let sheets = (0..3 + section % 4).map(move |sheet| {
                let lines = DETAIL_LINES[(section + sheet) % DETAIL_LINES.len()];
                let height = m.row + m.row_two * lines as f32 / 2.;
                VirtualRow::new(height, move |_, _| {
                    let detail = (0..lines).map(|line| {
                        text::small(format!("Revision note {} for this sheet", line + 1)).muted()
                    });
                    text::column()
                        .size_full()
                        .justify_center()
                        .px(px(theme::metrics().s12))
                        .border_b_1()
                        .border_color(palette().border)
                        .child(text::body(format!("A-{section}{sheet:02} Sheet.dwg")))
                        .children(detail)
                })
            });
            std::iter::once(header).chain(sheets)
        })
        .collect()
}

fn pane(label: &'static str) -> impl IntoElement {
    ui::panel()
        .size_full()
        .items_center()
        .justify_center()
        .child(text::small(label))
}

impl GalleryPage {
    pub(super) fn panes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let page = cx.weak_entity();
        let state = &self.panes;
        let group = PaneGroup::new("gallery-panes", Axis::Horizontal, &state.group)
            .pane(Pane::new(pane("Drawings")).size(180.).min(120.).max(260.))
            .pane(
                Pane::new(pane("Preview"))
                    .size(260.)
                    .min(140.)
                    .collapsed(state.middle_hidden),
            )
            .pane(Pane::new(pane("Properties")).min(160.))
            .on_resize(move |sizes, _, cx| {
                let sizes = sizes.to_vec();
                page.update(cx, |page, cx| {
                    page.panes.sizes = sizes;
                    cx.notify();
                })
                .ok();
            });
        let saved = match state.sizes.is_empty() {
            true => "Drag a gap to see the sizes to save".to_string(),
            false => state
                .sizes
                .iter()
                .map(|s| format!("{s:.0}"))
                .collect::<Vec<_>>()
                .join(" · "),
        };
        let hidden = state.middle_hidden;
        let panes = sample_group("Three panes with bounds; the middle one collapses")
            .child(
                text::row()
                    .gap(px(theme::metrics().s8))
                    .child(
                        Button::new(
                            "panes-collapse",
                            if hidden {
                                "Show preview"
                            } else {
                                "Hide preview"
                            },
                        )
                        .small()
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.panes.middle_hidden = !page.panes.middle_hidden;
                            cx.notify();
                        })),
                    )
                    .child(text::small(saved).muted().tabular()),
            )
            .child(div().h(px(160.)).child(group));

        let groups = |window: &Window, cx: &mut Context<Self>| {
            let pages = NAV.iter().enumerate().map(|(at, (glyph, label))| {
                SidebarItem::new(*glyph, *label)
                    .active(self.panes.nav == at)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.panes.nav = at;
                        cx.notify();
                    }))
            });
            [
                SidebarGroup::new(pages).label("Project"),
                SidebarGroup::new([SidebarItem::command("gallery.dark", window, cx)]).label("View"),
            ]
        };
        let build = |id: &'static str, collapsed: bool, window: &Window, cx: &mut Context<Self>| {
            let sidebar = groups(window, cx)
                .into_iter()
                .fold(ui::Sidebar::new(id), |sidebar, group| sidebar.group(group));
            sidebar.collapsed(collapsed)
        };
        let demo = ui::panel()
            .flex_row()
            .h(px(220.))
            .child(build("gallery-sidebar", state.sidebar_collapsed, window, cx).toggle(super::frame::SIDEBAR))
            .child(
                text::column().flex_1().p(px(theme::metrics().s12)).child(text::paragraph(
                    "The toggle at the foot runs a registered command; collapsed, each icon shows its label as a tooltip.",
                )),
            );
        let rail = ui::panel().flex_row().flex_none().h(px(220.)).child(build(
            "gallery-rail",
            true,
            window,
            cx,
        ));
        let sidebar = sample_group("Expanded, with its toggle; and the icon-only rail").child(
            text::row()
                .gap(px(theme::metrics().s8))
                .items_start()
                .child(div().flex_1().child(demo))
                .child(rail),
        );

        let list = sample_group("Rows of different heights; the section header stays at the top")
            .child(ui::panel().h(px(260.)).child(state.list.clone()));

        let current = Breakpoint::of(window);
        let m = theme::metrics();
        let bounds = [
            (
                Breakpoint::Compact,
                "Compact",
                format!("under {:.0} px", m.compact_width),
            ),
            (
                Breakpoint::Medium,
                "Medium",
                format!("{:.0} to {:.0} px", m.compact_width, m.wide_width),
            ),
            (
                Breakpoint::Wide,
                "Wide",
                format!("{:.0} px and over", m.wide_width),
            ),
        ];
        let breakpoints = bounds.into_iter().fold(
            sample_group("Thresholds come from the theme metrics"),
            |group, (breakpoint, name, range)| {
                let row = text::row()
                    .gap(px(theme::metrics().s8))
                    .child(text::label(name).w(px(theme::metrics().name_column / 2.)))
                    .child(text::small(range).muted().tabular())
                    .child(text::spacer())
                    .children((breakpoint == current).then(|| Badge::new("Window", Tone::Info)));
                group.child(row)
            },
        );

        text::column()
            .gap(px(theme::metrics().s8))
            .child(sample("Panes", panes))
            .child(sample("Sidebar", sidebar))
            .child(sample("Virtual list", list))
            .child(sample("Breakpoints", breakpoints))
    }
}
