//! A component library on GPUI Kit. Pages compose these and never set raw
//! colours, font sizes, radii or control heights themselves.
mod button;
mod choice;
mod command;
mod display;
mod expansion;
mod field;
mod form;
#[cfg(feature = "gallery")]
pub mod gallery;
mod icons;
mod list;
mod log;
mod menu;
mod number;
mod overlay;
mod panel;
mod row;
mod section;
mod selection;
mod split;
mod status;
mod table;
mod tags;
pub mod text;
pub mod theme;
mod toolbar;
mod tree;

pub use button::{Button, IconButton, Variant};
pub use choice::{RadioGroup, Segmented, Stepper, Tabs};
pub use command::{CommandPalette, PaletteCommand};
pub use display::{KeyValue, Stat, kbd, skeleton, skeleton_line};
pub use expansion::Expansion;
pub use field::{
    ComboboxChange, ComboboxModel, DateField, PathField, SelectChange, SelectModel, checkbox,
    color_field, color_state, combobox, combobox_state, date_field, date_state, input_state,
    search_field, select, select_state, switch, text_area, text_area_state, text_field,
};
pub use form::{FormRow, FormSection, validated};
pub use icons::{Assets, EmbeddedAsset, Glyph, icon};
pub use list::{EmptyState, List, ListRow, drag_grip, list_section, scroll_area};
pub use log::LogView;
pub use menu::{Menu, MenuButton, MenuItem, SplitButton, context_menu};
pub use number::{NumberField, NumberRange, Slider, number_state, slider_state};
pub use overlay::{
    Confirm, Dialog, DialogSize, DialogView, Sheet, Toast, close_sheet, code_editor,
    code_editor_state, dismiss_toast, notify, open_dialog, open_sheet, popover,
};
pub use panel::{
    ActionBar, PageBar, PanelHeader, StatusBar, is_compact, page, panel, panel_body, panel_toolbar,
    workspace,
};
pub use row::{Check, CheckState};
pub use section::{Accordion, Section};
pub use selection::{RowSelection, Selection};
pub use split::{SplitSizes, split};
pub use status::{Badge, Banner, count_badge, progress_bar, spinner, tag, tone_glyph, tone_icon};
pub use table::{Align, Cell, CellValue, Column, Sort, Table, TableEvent, TableRow, TableState};
pub use tags::{TagInput, TagInputState, TagsChanged, tag_input_state};
pub use text::{TextExt, divider, dot, spacer, v_divider};
pub use theme::Tone;
pub use toolbar::Toolbar;
pub use tree::{DropPosition, Tree, TreeEvent, TreeItem, TreeRow, TreeState};

pub use gpui_kit;
pub use gpui_kit::base::CheckboxState;
pub use gpui_kit::component::IconNamed;
pub use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
pub use gpui_kit::component::calendar::{Calendar, CalendarState};
/// Kit's charts, which take their series and grid colours from [`theme::apply`].
pub use gpui_kit::component::chart;
pub use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
pub use gpui_kit::component::date_picker::{DatePickerEvent, DatePickerState};
pub use gpui_kit::component::input::{
    EditorState, Escape, InputEvent, InputHighlighter, InputState, TextareaState,
};
pub use gpui_kit::component::pagination::Pagination;
pub use gpui_kit::component::resizable::ResizableState;
pub use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};

/// Initialize the Kit; call it once before opening a window.
pub fn init(cx: &mut gpui_kit::App) {
    gpui_kit::init(cx);
}

/// The names a page needs to compose components.
pub mod prelude {
    pub use crate::theme::{self, Tone, palette};
    pub use crate::{
        ActionBar, Badge, Banner, Button, Dialog, DialogSize, DialogView, EmptyState, FormRow,
        FormSection, Glyph, IconButton, IconNamed, List, ListRow, LogView, PageBar, PanelHeader,
        PathField, RowSelection, Section, Segmented, Selection, SplitSizes, StatusBar, Tabs,
        TextExt, Toast, Tree, TreeEvent, TreeItem, TreeRow, TreeState, Variant, icon, text,
    };
}
