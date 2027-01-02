//! A component library on GPUI Kit. Pages compose these and never set raw
//! colours, font sizes, radii or control heights themselves.
mod avatar;
mod backstage;
mod breakpoint;
mod button;
mod carousel;
mod chip;
mod choice;
mod clipboard;
mod colour_picker;
mod command;
mod command_button;
mod commands;
mod description;
mod desktop;
mod display;
mod drop;
mod expansion;
mod field;
mod filter_bar;
mod form;
mod form_model;
#[cfg(feature = "gallery")]
pub mod gallery;
mod gauge;
mod geo;
mod history;
mod hover_card;
mod icons;
mod ids;
mod json_view;
mod kept;
mod keymap;
mod list;
mod load;
mod log;
mod markdown;
mod media;
mod menu;
pub mod motion;
mod number;
mod overlay;
mod panel;
mod paths;
#[cfg(feature = "phosphor")]
mod phosphor;
#[cfg(feature = "phosphor-bold")]
mod phosphor_bold;
#[cfg(feature = "phosphor-duotone")]
mod phosphor_duotone;
#[cfg(feature = "phosphor-fill")]
mod phosphor_fill;
#[cfg(feature = "phosphor-light")]
mod phosphor_light;
#[cfg(feature = "phosphor-thin")]
mod phosphor_thin;
mod ramp;
mod rating;
mod ribbon;
mod row;
mod ruler;
mod scroll;
mod section;
mod select;
mod selection;
mod settings;
mod shell;
mod shortcut_editor;
mod shortcuts;
mod sidebar;
mod split;
mod status;
pub mod strings;
mod swatch;
mod table;
mod tags;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod text;
pub mod theme;
mod tile_grid;
mod timeline;
mod title_bar;
mod toolbar;
mod tree;
mod typing;
mod undo;
mod virtual_list;

pub use avatar::{Avatar, AvatarGroup, AvatarSize};
pub use backstage::{Backstage, BackstageItem, BackstageState, backstage_state};
pub use breakpoint::Breakpoint;
pub use button::{Button, IconButton, StatusItem, Variant};
pub use carousel::{Carousel, CarouselIndex, carousel_state};
pub use chip::{Chip, ChipPart, Dash};
pub use choice::{RadioGroup, Segmented, Stepper, Tabs};
pub use clipboard::{COPY, tsv};
pub use colour_picker::{
    ColourPicker, ColourPickerEvent, ColourPickerState, colour_picker_state, hex_string, parse_hex,
};
pub use command::{CommandPalette, PaletteCommand};
pub use commands::{
    COMMAND_SCOPE, Command, CommandState, Commands, FocusMenuBar, OpenAppMenu, RunCommand,
    TEXT_INPUT, ToggleRibbon, activate_window, command_scope,
};
pub use description::{DescriptionList, LabelSide};
pub use desktop::{add_recent_document, has_native_menus, set_native_menus};
pub use display::{KeyValue, Stat, kbd, skeleton, skeleton_line};
pub use drop::{DropState, DropZone, FileDrop};
pub use expansion::Expansion;
pub use field::{
    DateField, PathField, checkbox, color_field, color_state, date_field, date_state, input_state,
    search_field, switch, text_area, text_area_state, text_field,
};
pub use filter_bar::FilterBar;
pub use form::{FormRow, FormSection, validated};
pub use form_model::{Form, FormEvent, ValidateOn, Validator, bind_input};
pub use gauge::Gauge;
pub use geo::GeoGlyph;
pub use history::HistoryList;
pub use hover_card::HoverCard;
pub use icons::{Assets, EmbeddedAsset, Glyph, icon};
pub use json_view::{JsonPath, JsonSeg, JsonView, JsonViewState, json_path, json_state};
pub use keymap::{KeyProfile, Keymap, KeymapIssue, ProfileIssue, ProfileStore};
pub use list::{EmptyState, List, ListRow, drag_grip, list_section};
pub use load::{LoadView, Loadable};
pub use log::LogView;
pub use markdown::Markdown;
pub use media::{
    Fit, GridEvent, Image, ImageSource, ImageViewer, ImageViewerState, Nav, ThumbnailGrid,
    ThumbnailGridState, ThumbnailItem, ViewerBindings,
};
pub use menu::{ContextMenu, GalleryItem, Menu, MenuButton, MenuItem, SplitButton, context_menu};
pub use number::{
    NumberField, NumberRange, NumberState, NumberText, Slider, number_state, slider_state,
};
pub use overlay::{
    ButtonOrder, Dialog, DialogEntrance, DialogSize, DialogView, Job, MessageBox, MessageResult,
    MessageView, Sheet, Toast, ToastLayer, ToastPlacement, ToastRecord, ToastSettings, ToolWindow,
    ToolWindowLayer, Wizard, WizardView, alert, close_dialog, close_sheet, close_tool_window,
    code_editor, code_editor_state, confirm, dismiss_toast, notification_button, notify,
    open_dialog, open_notification_center, open_sheet, open_tool_window, open_wizard, popover,
    prompt, toast_job, toast_layer,
};
pub use overlay::{
    TaskCentre, TaskId, TaskInfo, TaskList, TaskProgress, TaskSettings, TaskSpec, TaskState,
    TaskStatus, cancel_task, retry_task, task_centre, task_status,
};
pub use panel::{
    ActionBar, PageBar, PanelFooter, PanelHeader, StatusBar, is_compact, page, panel, panel_body,
    panel_toolbar, workspace,
};
pub use paths::{FileTypes, PickKind, PickOptions, pick_path};
#[cfg(feature = "phosphor")]
pub use phosphor::Phosphor;
#[cfg(feature = "phosphor-bold")]
pub use phosphor_bold::PhosphorBold;
#[cfg(feature = "phosphor-duotone")]
pub use phosphor_duotone::PhosphorDuotone;
#[cfg(feature = "phosphor-fill")]
pub use phosphor_fill::PhosphorFill;
#[cfg(feature = "phosphor-light")]
pub use phosphor_light::PhosphorLight;
#[cfg(feature = "phosphor-thin")]
pub use phosphor_thin::PhosphorThin;
pub use ramp::{ColorRamp, RampEditor, RampEvent, RampState, Stop, ramp_state};
pub use rating::Rating;
pub use ribbon::{Focus, Ribbon, RibbonGroup, RibbonRow, RibbonRows, RibbonTab, RibbonTabStrip};
pub use row::{Check, CheckState};
pub use ruler::{Ruler, RulerTick};
pub use scroll::{
    ExtentHandle, Markers, RenderScrollbar, ScrollArea, ScrollFrame, ScrollbarExt, ScrollbarGutter,
    ScrollbarHook, ScrollbarParts, ScrollbarPlacement, ScrollbarStyle, ScrollbarVisibility,
    scroll_area,
};
pub use section::{Accordion, Section};
pub use select::{
    ChoiceField, ChoiceModel, Choices, ComboboxChange, ComboboxModel, SelectChange, SelectModel,
    combobox, combobox_state, select, select_state,
};
pub use selection::{RowSelection, Selection};
pub use settings::{SettingRow, SettingsSection, SettingsState, SettingsView};
pub use shell::{
    AppState, DockPlacement, DockTabs, DocumentTarget, RailPanel, Region, Shell, ShellEvent,
    ShellPanel, Slot, TabMenu, WindowState,
};
pub use shortcut_editor::{ShortcutEditor, ShortcutEditorState, ShortcutsChanged};
pub use shortcuts::{HotkeyChanged, HotkeyInput, HotkeyState, ShortcutSheet};
pub use sidebar::{Sidebar, SidebarGroup, SidebarItem};
pub use split::{Pane, PaneGroup, SplitSizes, split};
pub use status::{Badge, Banner, count_badge, progress_bar, spinner, tag, tone_glyph, tone_icon};
pub use swatch::{Swatch, SwatchGrid};
pub use table::{
    Align, Cell, CellValue, Column, Group, RowDrag, RowDrop, RowTarget, Sort, Table, TableEvent,
    TableRow, TableState,
};
pub use tags::{TagInput, TagInputState, TagsChanged, tag_input_state};
pub use text::{TextExt, divider, dot, spacer, v_divider};
pub use theme::Tone;
pub use tile_grid::{
    Corner, TileBacking, TileDrag, TileDrop, TileEvent, TileGrid, TileGridState, TilePlace,
    TileSide, TileState, reorder, tile_placeholder,
};
pub use timeline::{Timeline, TimelineEvent};
pub use title_bar::{
    AppMenuButton, CommandBox, Fold, KeyTips, MenuBar, QuickAccess, TitleBar, ask_before_close,
};
pub use toolbar::Toolbar;
pub use tree::{DropPosition, Tree, TreeEvent, TreeItem, TreeRow, TreeState};
pub use undo::{Edit, UndoEvent, UndoStack};
pub use virtual_list::{VirtualListState, VirtualRow};

pub use gpui_kit;
pub use gpui_kit::base::CheckboxState;
pub use gpui_kit::component::IconNamed;
pub use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
pub use gpui_kit::component::calendar::{Calendar, CalendarState};
/// Kit's charts, which take their series and grid colours from [`theme::set`].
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
    theme::set(theme::ThemeSpec::default(), cx);
    theme::init(cx);
    commands::init(cx);
    title_bar::init(cx);
    menu::init(cx);
    ribbon::init(cx);
    overlay::init(cx);
}

/// The names a page needs to compose components.
pub mod prelude {
    pub use crate::theme::{self, Tone, palette};
    pub use crate::{
        ActionBar, Badge, Banner, Button, Dialog, DialogSize, DialogView, EmptyState, ExtentHandle,
        FormRow, FormSection, Glyph, IconButton, IconNamed, List, ListRow, LogView, PageBar,
        PanelHeader, PathField, RowSelection, ScrollbarExt, Section, Segmented, Selection,
        SplitSizes, StatusBar, StatusItem, Tabs, TextExt, Toast, Tree, TreeEvent, TreeItem,
        TreeRow, TreeState, Variant, icon, text,
    };
}
