// ABOUTME: GPUI-native picker component for fuzzy searching and selection
// ABOUTME: Uses proper GPUI uniform_list for scrollable content like Zed

#![allow(clippy::type_complexity)]
use crate::actions::picker::{
    ConfirmSelection, DismissPicker, SelectFirst, SelectLast, SelectNext, SelectPrev, TogglePreview,
};
use crate::common::{FocusableModal, ModalStyle};
use crate::{InputSize, InputVariant, StateView, TextInput, TextInputEvent};
use crate::{VcsIcon, icon as svg};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext as _, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, KeyBinding, ListAlignment, ListOffset, ListState, MouseButton,
    ParentElement, Pixels, Render, Result, SharedString, Size, StatefulInteractiveElement, Styled,
    Task, UniformListScrollHandle, div, list, px, uniform_list,
};
use gpui::{Context, ScrollStrategy, Window};
use helix_view::DocumentId;
use nucleo::Nucleo;
use nucleotide_logging::warn;
use nucleotide_types::VcsStatus;
use std::{collections::HashMap, ops::Range, path::PathBuf, sync::Arc};

pub(crate) const PICKER_CONTEXT: &str = "Picker";
pub const PICKER_PREVIEW_MAX_BYTES: usize = 10 * 1024;
const CODE_ACTION_ROW_HEIGHT: Pixels = px(28.0);
const CODE_ACTION_HEADER_HEIGHT: Pixels = px(30.0);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, Some(PICKER_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(PICKER_CONTEXT)),
        KeyBinding::new("ctrl-p", SelectPrev, Some(PICKER_CONTEXT)),
        KeyBinding::new("ctrl-n", SelectNext, Some(PICKER_CONTEXT)),
        KeyBinding::new("enter", ConfirmSelection, Some(PICKER_CONTEXT)),
        KeyBinding::new("escape", DismissPicker, Some(PICKER_CONTEXT)),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-p"
            } else {
                "ctrl-shift-p"
            },
            TogglePreview,
            Some(PICKER_CONTEXT),
        ),
        KeyBinding::new("home", SelectFirst, Some(PICKER_CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(PICKER_CONTEXT)),
    ]);
}

type PreviewText = (String, Option<PathBuf>);
type PreviewTextTask = Task<Option<PreviewText>>;

#[derive(Clone, Debug)]
pub enum ColumnData {
    BufferColumns {
        id: String,
        flags: String,
        path: String,
    },
    Diagnostic {
        severity: helix_core::diagnostic::Severity,
        icon_path: String,
        path: String,
        line: usize,
        column: usize,
        message: String,
        source: Option<String>,
        code: Option<String>,
        tags: Vec<helix_core::diagnostic::DiagnosticTag>,
    },
    /// Command palette row: the item label is the command name, matched alone.
    Command { bindings: String, doc: String },
    /// Code action row, listed under a header for its group.
    CodeAction {
        group: CodeActionGroup,
        preferred: bool,
    },
}

/// The header code actions are listed under: the problem they fix, or their kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeActionGroup {
    /// The text a diagnostic covers, such as a misspelled word, or a kind such as "Refactor".
    pub title: String,
    /// The diagnostic's message, when the group is a diagnostic.
    pub detail: Option<String>,
    pub severity: Option<helix_core::diagnostic::Severity>,
    /// The language server that offered the actions.
    pub server: String,
}

impl std::hash::Hash for CodeActionGroup {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.title.hash(state);
        self.detail.hash(state);
        self.severity.map(|severity| severity as u8).hash(state);
        self.server.hash(state);
    }
}

#[derive(Clone, Debug)]
pub struct PickerItem {
    pub label: SharedString,
    pub sublabel: Option<SharedString>,
    pub data: Arc<dyn std::any::Any + Send + Sync>,
    /// Optional file path for VCS status lookup and icon rendering
    pub file_path: Option<std::path::PathBuf>,
    /// Optional VCS status for this item
    pub vcs_status: Option<VcsStatus>,
    /// Optional structured column data for table-like display
    pub columns: Option<ColumnData>,
}

impl PickerItem {
    /// Create a new PickerItem for a file with path information
    pub fn from_file_path(
        label: impl Into<SharedString>,
        file_path: std::path::PathBuf,
        data: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self {
            label: label.into(),
            sublabel: None,
            data,
            file_path: Some(file_path),
            vcs_status: None,
            columns: None,
        }
    }

    /// Create a new PickerItem for a file with path and VCS status
    pub fn from_file_path_with_vcs(
        label: impl Into<SharedString>,
        file_path: std::path::PathBuf,
        vcs_status: Option<VcsStatus>,
        data: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self {
            label: label.into(),
            sublabel: None,
            data,
            file_path: Some(file_path),
            vcs_status,
            columns: None,
        }
    }

    /// Create a new PickerItem with sublabel and file path
    pub fn with_sublabel_and_path(
        label: impl Into<SharedString>,
        sublabel: impl Into<SharedString>,
        file_path: std::path::PathBuf,
        data: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self {
            label: label.into(),
            sublabel: Some(sublabel.into()),
            data,
            file_path: Some(file_path),
            vcs_status: None,
            columns: None,
        }
    }

    /// Create a new PickerItem with buffer columns for table display
    pub fn with_buffer_columns(
        id: impl Into<String>,
        flags: impl Into<String>,
        path: impl Into<String>,
        data: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        let path_str = path.into();
        Self {
            label: path_str.clone().into(), // Use path as fallback label
            sublabel: None,
            data,
            file_path: None, // Buffer items don't need file path for icons
            vcs_status: None,
            columns: Some(ColumnData::BufferColumns {
                id: id.into(),
                flags: flags.into(),
                path: path_str,
            }),
        }
    }
}

// Type aliases for callbacks
type PickerSelectCallback = Box<dyn FnMut(&PickerItem, &mut Context<PickerView>) + 'static>;
type PickerCancelCallback = Box<dyn FnMut(&mut Context<PickerView>) + 'static>;

fn str_prefix_at_byte_limit(value: &str, max_bytes: usize) -> &str {
    let limit = max_bytes.min(value.len());
    if value.is_char_boundary(limit) {
        return &value[..limit];
    }

    let boundary = value
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index < limit)
        .last()
        .unwrap_or(0);
    &value[..boundary]
}

fn diagnostic_message_summary(message: &str) -> &str {
    message.trim().lines().next().unwrap_or("")
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum GroupedRow {
    FileHeader {
        path: String,
    },
    /// `show_server` is false when the previous header names the same server.
    CodeActionHeader {
        group: CodeActionGroup,
        show_server: bool,
    },
    Item {
        filtered_index: usize,
    },
}

pub struct PickerView {
    // Core picker state
    query: SharedString,
    query_input: Entity<TextInput>,
    items: Vec<PickerItem>,
    filtered_indices: Vec<u32>,
    selected_index: usize,
    title: Option<SharedString>,
    diagnostic_filter: Option<helix_core::diagnostic::Severity>,
    grouped_rows: Vec<GroupedRow>,
    grouped_list_state: ListState,

    // Fuzzy matcher
    matcher: Option<Nucleo<PickerItem>>,

    // UI state
    focus_handle: FocusHandle,
    list_scroll_handle: UniformListScrollHandle,

    // Preview state
    show_preview: bool,
    preview_content: Option<String>,
    preview_content_path: Option<PathBuf>,
    preview_loading: bool,
    preview_doc_id: Option<DocumentId>,
    preview_view_id: Option<helix_view::ViewId>,
    // Optional hooks for preview integration with core/editor
    open_preview_cb: Option<
        Box<
            dyn for<'a> Fn(
                &std::path::Path,
                &mut Context<PickerView>,
            ) -> Option<(DocumentId, helix_view::ViewId)>,
        >,
    >,
    close_preview_cb:
        Option<Box<dyn for<'a> Fn(DocumentId, helix_view::ViewId, &mut Context<PickerView>)>>,
    preview_element_cb: Option<
        Box<
            dyn for<'a> Fn(
                DocumentId,
                helix_view::ViewId,
                &mut Context<PickerView>,
            ) -> gpui::AnyElement,
        >,
    >,
    preview_text_renderer_cb: Option<
        Box<
            dyn for<'a> Fn(
                &str,
                Option<&std::path::Path>,
                &mut Context<PickerView>,
            ) -> gpui::AnyElement,
        >,
    >,
    // Optional provider to fetch preview text for non-file items (e.g., buffers)
    preview_text_provider_cb:
        Option<Box<dyn for<'a> Fn(&PickerItem, &mut Context<PickerView>) -> Option<PreviewText>>>,
    preview_text_task_provider_cb: Option<
        Box<dyn for<'a> Fn(&PickerItem, &mut Context<PickerView>) -> Option<PreviewTextTask>>,
    >,
    initial_preview_loaded: bool,
    preview_task: Option<Task<()>>,

    // Callbacks
    on_select: Option<PickerSelectCallback>,
    on_cancel: Option<PickerCancelCallback>,

    // Styling
    style: PickerStyle,

    // Cached dimensions to prevent resizing on key presses
    cached_dimensions: Option<CachedDimensions>,

    // Optional capability bridge for preview operations
    capability: Option<
        std::sync::Arc<std::sync::RwLock<dyn nucleotide_core::PickerCapability + Send + Sync>>,
    >,
}

#[derive(Clone, Copy, Debug)]
struct CachedDimensions {
    window_size: Size<Pixels>,
    total_width: Pixels,
    max_height: Pixels,
    list_width: Pixels,
    preview_width: Pixels,
    show_preview: bool,
}

#[derive(Clone)]
pub struct PickerStyle {
    pub modal_style: ModalStyle,
    pub preview_background: Hsla,
    pub preview_text: Hsla,
    pub cursor: Hsla,
}

impl Default for PickerStyle {
    fn default() -> Self {
        let dt = crate::DesignTokens::dark();
        Self {
            modal_style: ModalStyle::default(),
            preview_background: dt.editor.background,
            preview_text: dt.editor.text_primary,
            cursor: dt.editor.cursor_normal,
        }
    }
}

impl PickerStyle {
    /// Create PickerStyle from helix theme using appropriate theme keys
    pub fn from_theme(theme: &helix_view::Theme) -> Self {
        use crate::theme_utils::color_to_hsla;
        let modal_style = ModalStyle::from_theme(theme);
        let preview_background = theme
            .get("ui.background.separator")
            .bg
            .and_then(color_to_hsla)
            .or_else(|| theme.get("ui.background").bg.and_then(color_to_hsla))
            .unwrap_or(modal_style.background);
        let cursor = theme
            .get("ui.cursor")
            .fg
            .and_then(color_to_hsla)
            .or_else(|| theme.get("ui.cursor.primary").fg.and_then(color_to_hsla))
            .or_else(|| theme.get("ui.cursor").bg.and_then(color_to_hsla))
            .unwrap_or(modal_style.text);
        let preview_text = modal_style.text;
        Self {
            modal_style,
            preview_background,
            preview_text,
            cursor,
        }
    }
}

impl PickerView {
    fn ui_font(cx: &mut Context<Self>) -> gpui::Font {
        let ui_font = cx.global::<nucleotide_types::UiFontConfig>();
        gpui::Font {
            family: ui_font.family.clone().into(),
            features: gpui::FontFeatures::default(),
            weight: ui_font.weight.into(),
            style: gpui::FontStyle::Normal,
            fallbacks: None,
        }
    }

    fn ui_font_family(cx: &mut Context<Self>) -> SharedString {
        cx.global::<nucleotide_types::UiFontConfig>()
            .family
            .clone()
            .into()
    }

    fn new_query_input(cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| {
            TextInput::new("picker-query-input", cx)
                .variant(InputVariant::Default)
                .size(InputSize::Small)
                .placeholder("Search")
        });
        cx.subscribe(&input, Self::handle_query_input_event)
            .detach();
        input
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        if let Some(coord) = cx.try_global::<crate::FocusCoordinator>() {
            coord.set_picker_focus(focus_handle.clone());
        }
        let query_input = Self::new_query_input(cx);

        Self {
            query: SharedString::default(),
            query_input,
            items: Vec::new(),
            filtered_indices: Vec::new(),
            selected_index: 0,
            title: None,
            diagnostic_filter: None,
            grouped_rows: Vec::new(),
            grouped_list_state: ListState::new(0, ListAlignment::Top, px(128.0)),
            matcher: None,
            focus_handle,
            list_scroll_handle: UniformListScrollHandle::new(),
            show_preview: true,
            preview_content: None,
            preview_content_path: None,
            preview_loading: false,
            preview_doc_id: None,
            preview_view_id: None,
            open_preview_cb: None,
            close_preview_cb: None,
            preview_element_cb: None,
            preview_text_renderer_cb: None,
            preview_text_provider_cb: None,
            preview_text_task_provider_cb: None,
            initial_preview_loaded: false,
            preview_task: None,
            on_select: None,
            on_cancel: None,
            style: PickerStyle::default(),
            cached_dimensions: None,
            capability: None,
        }
    }

    /// Create a new PickerView with theme-based styling
    pub fn new_with_theme(theme: &helix_view::Theme, cx: &mut Context<Self>) -> Self {
        let style = PickerStyle::from_theme(theme);

        let focus_handle = cx.focus_handle();
        if let Some(coord) = cx.try_global::<crate::FocusCoordinator>() {
            coord.set_picker_focus(focus_handle.clone());
        }
        let query_input = Self::new_query_input(cx);

        Self {
            query: SharedString::default(),
            query_input,
            items: Vec::new(),
            filtered_indices: Vec::new(),
            selected_index: 0,
            title: None,
            diagnostic_filter: None,
            grouped_rows: Vec::new(),
            grouped_list_state: ListState::new(0, ListAlignment::Top, px(128.0)),
            matcher: None,
            focus_handle,
            list_scroll_handle: UniformListScrollHandle::new(),
            show_preview: true,
            preview_content: None,
            preview_content_path: None,
            preview_loading: false,
            preview_doc_id: None,
            preview_view_id: None,
            open_preview_cb: None,
            close_preview_cb: None,
            preview_element_cb: None,
            preview_text_renderer_cb: None,
            preview_text_provider_cb: None,
            preview_text_task_provider_cb: None,
            initial_preview_loaded: false,
            preview_task: None,
            on_select: None,
            on_cancel: None,
            style,
            cached_dimensions: None,
            capability: None,
        }
    }

    /// Attach a capability implementation to drive preview open/close/render without direct core access
    pub fn with_capability(
        mut self,
        capability: std::sync::Arc<
            std::sync::RwLock<dyn nucleotide_core::PickerCapability + Send + Sync>,
        >,
    ) -> Self {
        self.capability = Some(capability);
        self
    }

    /// Provide a function that opens a preview document and returns (doc_id, view_id)
    pub fn with_preview_open_fn(
        mut self,
        f: impl for<'a> Fn(
            &std::path::Path,
            &mut Context<PickerView>,
        ) -> Option<(DocumentId, helix_view::ViewId)>
        + 'static,
    ) -> Self {
        self.open_preview_cb = Some(Box::new(f));
        self
    }

    /// Provide a function that closes a previously opened preview document
    pub fn with_preview_close_fn(
        mut self,
        f: impl for<'a> Fn(DocumentId, helix_view::ViewId, &mut Context<PickerView>) + 'static,
    ) -> Self {
        self.close_preview_cb = Some(Box::new(f));
        self
    }

    /// Provide a function that renders the preview element for a given (doc_id, view_id)
    pub fn with_preview_element_fn(
        mut self,
        f: impl for<'a> Fn(DocumentId, helix_view::ViewId, &mut Context<PickerView>) -> gpui::AnyElement
        + 'static,
    ) -> Self {
        self.preview_element_cb = Some(Box::new(f));
        self
    }

    /// Provide a function that renders a lightweight preview from raw text and optional path
    pub fn with_preview_text_renderer_fn(
        mut self,
        f: impl for<'a> Fn(&str, Option<&std::path::Path>, &mut Context<PickerView>) -> gpui::AnyElement
        + 'static,
    ) -> Self {
        self.preview_text_renderer_cb = Some(Box::new(f));
        self
    }

    /// Provide a function that fetches preview text for non-file items (e.g., buffers)
    pub fn with_preview_text_provider_fn(
        mut self,
        f: impl for<'a> Fn(&PickerItem, &mut Context<PickerView>) -> Option<PreviewText> + 'static,
    ) -> Self {
        self.preview_text_provider_cb = Some(Box::new(f));
        self
    }

    /// Provide a function that asynchronously fetches preview text for items.
    pub fn with_preview_text_task_provider_fn(
        mut self,
        f: impl for<'a> Fn(&PickerItem, &mut Context<PickerView>) -> Option<PreviewTextTask> + 'static,
    ) -> Self {
        self.preview_text_task_provider_cb = Some(Box::new(f));
        self
    }

    pub fn with_items(mut self, items: Vec<PickerItem>) -> Self {
        self.items = items;
        // Reasonable assumption: pickers won't have more than u32::MAX items
        let item_count = u32::try_from(self.items.len()).unwrap_or(u32::MAX);
        self.filtered_indices = (0..item_count).collect();
        // Reset matcher when items change
        self.matcher = None;
        // Reset initial preview flag so preview loads for new items
        self.initial_preview_loaded = false;
        // Clear any existing preview document IDs (cleanup happens elsewhere)
        self.preview_doc_id = None;
        self.preview_view_id = None;
        self.preview_content = None;
        self.preview_content_path = None;
        self.preview_task = None;
        self.preview_loading = false;
        // VCS status will be fetched from global service as needed
        if self.is_grouped_picker() {
            self.group_filtered_items();
        }
        self.rebuild_grouped_rows();
        self
    }

    pub fn with_title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_style(mut self, style: PickerStyle) -> Self {
        self.style = style;
        self
    }

    pub fn with_preview(mut self, show_preview: bool) -> Self {
        self.show_preview = show_preview;
        self
    }

    pub fn on_select(
        mut self,
        callback: impl FnMut(&PickerItem, &mut Context<Self>) + 'static,
    ) -> Self {
        self.on_select = Some(Box::new(callback));
        self
    }

    pub fn on_cancel(mut self, callback: impl FnMut(&mut Context<Self>) + 'static) -> Self {
        self.on_cancel = Some(Box::new(callback));
        self
    }

    pub fn set_query(&mut self, query: impl Into<SharedString>, cx: &mut Context<Self>) {
        let query = query.into();
        self.query_input.update(cx, |input, cx| {
            input.set_value_silent(query.clone(), cx);
        });
        self.apply_query(query, cx);
    }

    pub fn query(&self) -> SharedString {
        self.query.clone()
    }

    /// Position of the selection among the items matching the query.
    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn set_selected_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.filtered_indices.is_empty() {
            return;
        }
        self.selected_index = index.min(self.filtered_indices.len() - 1);
        self.scroll_to_selected_item();
        self.load_preview_for_selected_item(cx);
        cx.notify();
    }

    fn handle_query_input_event(
        &mut self,
        _input: Entity<TextInput>,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed(query) => {
                self.apply_query(query.clone(), cx);
            }
            TextInputEvent::Submitted(_) => self.confirm_selection(cx),
            TextInputEvent::Cancelled => {
                if self.query.is_empty() {
                    self.cancel(cx);
                } else {
                    self.set_query("", cx);
                }
            }
        }
    }

    fn apply_query(&mut self, query: SharedString, cx: &mut Context<Self>) {
        self.query = query;
        self.filter_items(cx);
        self.selected_index = 0;
        // Scroll to top when query changes
        self.scroll_to_first_item();
        self.load_preview_for_selected_item(cx);
        cx.notify();
    }

    fn filter_items(&mut self, _cx: &mut Context<Self>) {
        let query = self.query.to_string();
        let mut scored_items = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                self.diagnostic_filter.is_none_or(|filter| {
                    matches!(
                        &item.columns,
                        Some(ColumnData::Diagnostic { severity, .. }) if *severity == filter
                    )
                })
            })
            .filter_map(|(idx, item)| {
                if query.is_empty() {
                    Some((idx, usize::MAX))
                } else {
                    let search_text = Self::item_search_text(item);
                    Self::fuzzy_score(&query, &search_text).map(|score| (idx, score))
                }
            })
            .collect::<Vec<_>>();

        if !query.is_empty() {
            scored_items.sort_by(|(a_idx, a_score), (b_idx, b_score)| {
                b_score.cmp(a_score).then_with(|| {
                    self.items[*a_idx]
                        .label
                        .as_ref()
                        .cmp(self.items[*b_idx].label.as_ref())
                })
            });
        }

        self.filtered_indices = scored_items
            .into_iter()
            .filter_map(|(idx, _)| u32::try_from(idx).ok())
            .collect();

        if self.is_grouped_picker() {
            self.group_filtered_items();
        }
        self.rebuild_grouped_rows();
    }

    /// The header a grouped picker lists the item under.
    fn group_header(item: &PickerItem) -> Option<GroupedRow> {
        match item.columns.as_ref()? {
            ColumnData::Diagnostic { path, .. } => {
                Some(GroupedRow::FileHeader { path: path.clone() })
            }
            ColumnData::CodeAction { group, .. } => Some(GroupedRow::CodeActionHeader {
                group: group.clone(),
                show_server: true,
            }),
            _ => None,
        }
    }

    /// Lists items under group headers, each group where its first item ranks.
    fn group_filtered_items(&mut self) {
        let mut group_indices = HashMap::<GroupedRow, usize>::new();
        let mut groups = Vec::<Vec<u32>>::new();

        for index in self.filtered_indices.iter().copied() {
            let Some(header) = self.items.get(index as usize).and_then(Self::group_header) else {
                continue;
            };
            let group_index = *group_indices.entry(header).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[group_index].push(index);
        }

        self.filtered_indices = groups.into_iter().flatten().collect();
    }

    fn rebuild_grouped_rows(&mut self) {
        self.grouped_rows.clear();
        if !self.is_grouped_picker() {
            self.grouped_list_state.reset(0);
            return;
        }

        let mut previous_header: Option<GroupedRow> = None;
        let mut previous_server: Option<String> = None;
        for (filtered_index, item_index) in self.filtered_indices.iter().copied().enumerate() {
            let Some(header) = self
                .items
                .get(item_index as usize)
                .and_then(Self::group_header)
            else {
                continue;
            };

            if previous_header.as_ref() != Some(&header) {
                previous_header = Some(header.clone());
                let header = match header {
                    GroupedRow::CodeActionHeader { group, .. } => {
                        let show_server = previous_server.as_ref() != Some(&group.server);
                        previous_server = Some(group.server.clone());
                        GroupedRow::CodeActionHeader { group, show_server }
                    }
                    header => header,
                };
                self.grouped_rows.push(header);
            }
            self.grouped_rows.push(GroupedRow::Item { filtered_index });
        }
        self.grouped_list_state.reset(self.grouped_rows.len());
    }

    fn selected_grouped_row_index(&self) -> Option<usize> {
        self.grouped_rows
            .iter()
            .position(|row| matches!(row, GroupedRow::Item { filtered_index } if *filtered_index == self.selected_index))
    }

    fn scroll_to_selected_item(&self) {
        if self.is_grouped_picker() {
            if let Some(display_index) = self.selected_grouped_row_index() {
                if self
                    .grouped_list_state
                    .bounds_for_item(display_index)
                    .is_some()
                {
                    self.grouped_list_state.scroll_to_reveal_item(display_index);
                } else {
                    self.grouped_list_state.scroll_to(ListOffset {
                        item_ix: display_index,
                        offset_in_item: px(0.0),
                    });
                }
            }
        } else {
            self.list_scroll_handle
                .scroll_to_item(self.selected_index, ScrollStrategy::Top);
        }
    }

    fn scroll_to_first_item(&self) {
        if self.is_grouped_picker() {
            self.grouped_list_state.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
        } else {
            self.list_scroll_handle
                .scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn item_search_text(item: &PickerItem) -> String {
        let mut text = item.label.to_string();

        if let Some(sublabel) = &item.sublabel {
            text.push(' ');
            text.push_str(sublabel.as_ref());
        }

        if let Some(columns) = &item.columns {
            match columns {
                ColumnData::BufferColumns { id, flags, path } => {
                    text.push(' ');
                    text.push_str(id);
                    text.push(' ');
                    text.push_str(flags);
                    text.push(' ');
                    text.push_str(path);
                }
                ColumnData::Diagnostic {
                    severity,
                    path,
                    line,
                    column,
                    message,
                    source,
                    code,
                    tags,
                    ..
                } => {
                    text.push(' ');
                    text.push_str(Self::diagnostic_severity_label(*severity));
                    text.push(' ');
                    text.push_str(path);
                    text.push(':');
                    text.push_str(&line.to_string());
                    text.push(':');
                    text.push_str(&column.to_string());
                    text.push(' ');
                    text.push_str(message);
                    if let Some(source) = source {
                        text.push(' ');
                        text.push_str(source);
                    }
                    if let Some(code) = code {
                        text.push(' ');
                        text.push_str(code);
                    }
                    for tag in tags {
                        text.push(' ');
                        text.push_str(Self::diagnostic_tag_label(tag));
                    }
                }
                ColumnData::Command { .. } => {}
                ColumnData::CodeAction { group, .. } => {
                    text.push(' ');
                    text.push_str(&group.title);
                    if let Some(detail) = &group.detail {
                        text.push(' ');
                        text.push_str(detail);
                    }
                    text.push(' ');
                    text.push_str(&group.server);
                }
            }
        }

        text
    }

    fn diagnostic_severity_label(severity: helix_core::diagnostic::Severity) -> &'static str {
        match severity {
            helix_core::diagnostic::Severity::Error => "error",
            helix_core::diagnostic::Severity::Warning => "warning",
            helix_core::diagnostic::Severity::Info => "info",
            helix_core::diagnostic::Severity::Hint => "hint",
        }
    }

    fn diagnostic_severity_color(
        tokens: &crate::tokens::DesignTokens,
        severity: helix_core::diagnostic::Severity,
    ) -> Hsla {
        match severity {
            helix_core::diagnostic::Severity::Error => tokens.editor.diagnostic_error,
            helix_core::diagnostic::Severity::Warning => tokens.editor.diagnostic_warning,
            helix_core::diagnostic::Severity::Info => tokens.editor.diagnostic_info,
            helix_core::diagnostic::Severity::Hint => tokens.editor.diagnostic_hint,
        }
    }

    fn diagnostic_tag_label(tag: &helix_core::diagnostic::DiagnosticTag) -> &'static str {
        match tag {
            helix_core::diagnostic::DiagnosticTag::Unnecessary => "Unnecessary",
            helix_core::diagnostic::DiagnosticTag::Deprecated => "Deprecated",
        }
    }

    /// Whether the picker lists its items under group headers.
    fn is_grouped_picker(&self) -> bool {
        !self.items.is_empty()
            && self
                .items
                .iter()
                .all(|item| Self::group_header(item).is_some())
    }

    fn is_code_action_picker(&self) -> bool {
        self.items
            .first()
            .is_some_and(|item| matches!(item.columns, Some(ColumnData::CodeAction { .. })))
    }

    fn is_diagnostic_picker(&self) -> bool {
        !self.items.is_empty()
            && self
                .items
                .iter()
                .all(|item| matches!(item.columns, Some(ColumnData::Diagnostic { .. })))
    }

    fn diagnostic_count(&self, severity: Option<helix_core::diagnostic::Severity>) -> usize {
        self.items
            .iter()
            .filter(|item| {
                matches!(
                    &item.columns,
                    Some(ColumnData::Diagnostic { severity: item_severity, .. })
                        if severity.is_none_or(|severity| severity == *item_severity)
                )
            })
            .count()
    }

    fn set_diagnostic_filter(
        &mut self,
        severity: Option<helix_core::diagnostic::Severity>,
        cx: &mut Context<Self>,
    ) {
        self.diagnostic_filter = severity;
        self.filter_items(cx);
        self.selected_index = 0;
        self.scroll_to_first_item();
        self.load_preview_for_selected_item(cx);
        cx.notify();
    }

    fn diagnostic_filter_chip(
        &self,
        severity: Option<helix_core::diagnostic::Severity>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.diagnostic_filter == severity;
        let count = self.diagnostic_count(severity);
        let tokens = cx.global::<crate::Theme>().tokens;
        let border = self.style.modal_style.border;
        let prompt_text = self.style.modal_style.prompt_text;
        let selected_background = self.style.modal_style.selected_background;

        div()
            .id(match severity {
                None => "diagnostic-filter-all",
                Some(helix_core::diagnostic::Severity::Error) => "diagnostic-filter-error",
                Some(helix_core::diagnostic::Severity::Warning) => "diagnostic-filter-warning",
                Some(helix_core::diagnostic::Severity::Info) => "diagnostic-filter-info",
                Some(helix_core::diagnostic::Severity::Hint) => "diagnostic-filter-hint",
            })
            .debug_selector(move || match severity {
                None => "diagnostic-filter-all".into(),
                Some(helix_core::diagnostic::Severity::Error) => "diagnostic-filter-error".into(),
                Some(helix_core::diagnostic::Severity::Warning) => {
                    "diagnostic-filter-warning".into()
                }
                Some(helix_core::diagnostic::Severity::Info) => "diagnostic-filter-info".into(),
                Some(helix_core::diagnostic::Severity::Hint) => "diagnostic-filter-hint".into(),
            })
            .h(tokens.sizes.button_height_sm)
            .px(tokens.sizes.space_2)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(tokens.sizes.space_1)
            .rounded(tokens.sizes.radius_sm)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .text_size(tokens.sizes.text_sm)
            .text_color(prompt_text)
            .when(selected, |this| {
                this.bg(selected_background)
                    .text_color(self.style.modal_style.selected_text)
            })
            .when(!selected, |this| {
                let hover_bg = tokens.chrome.surface_hover;
                this.hover(move |style| style.bg(hover_bg))
            })
            .when_some(severity, |this, severity| {
                this.child(
                    svg()
                        .path(match severity {
                            helix_core::diagnostic::Severity::Error => "icons/circle-x.svg",
                            helix_core::diagnostic::Severity::Warning => "icons/triangle-alert.svg",
                            helix_core::diagnostic::Severity::Info => "icons/info.svg",
                            helix_core::diagnostic::Severity::Hint => "icons/lightbulb.svg",
                        })
                        .size(px(13.0))
                        .text_color(Self::diagnostic_severity_color(&tokens, severity)),
                )
            })
            .when(severity.is_none(), |this| this.child("All"))
            .child(count.to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _event, _window, cx| {
                    this.set_diagnostic_filter(severity, cx);
                    cx.stop_propagation();
                }),
            )
    }

    fn row_height_for_item(item: &PickerItem) -> Pixels {
        match &item.columns {
            Some(ColumnData::Diagnostic { .. }) => px(52.0),
            Some(ColumnData::CodeAction { .. }) => CODE_ACTION_ROW_HEIGHT,
            _ => px(32.0),
        }
    }

    fn fuzzy_score(query: &str, candidate: &str) -> Option<usize> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Some(usize::MAX);
        }

        let candidate = candidate.to_lowercase();
        if let Some(position) = candidate.find(&query) {
            return Some(10_000usize.saturating_sub(candidate[..position].chars().count()));
        }

        let mut score = 0usize;
        let mut candidate_chars = candidate.chars().enumerate();
        let mut last_match = None;

        for query_char in query.chars().filter(|ch| !ch.is_whitespace()) {
            let (match_idx, _) = candidate_chars.find(|(_, ch)| *ch == query_char)?;

            score += 100;
            if let Some(previous_idx) = last_match {
                if match_idx == previous_idx + 1 {
                    score += 50;
                } else {
                    score = score.saturating_sub(match_idx.saturating_sub(previous_idx).min(50));
                }
            } else {
                score = score.saturating_sub(match_idx.min(50));
            }

            last_match = Some(match_idx);
        }

        Some(score)
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered_indices.is_empty() {
            return;
        }

        let _old_index = self.selected_index;
        let new_index = if delta > 0 {
            let delta_usize = usize::try_from(delta).unwrap_or(0);
            (self.selected_index + delta_usize).min(self.filtered_indices.len() - 1)
        } else {
            let delta_usize = usize::try_from(-delta).unwrap_or(0);
            self.selected_index.saturating_sub(delta_usize)
        };

        self.selected_index = new_index;

        self.scroll_to_selected_item();

        // Load preview for newly selected item
        self.load_preview_for_selected_item(cx);

        cx.notify();
    }

    fn confirm_selection(&mut self, cx: &mut Context<Self>) {
        // Clean up preview document before confirming selection
        self.cleanup_preview_document(cx);

        if let Some(idx) = self.filtered_indices.get(self.selected_index)
            && let Some(item) = self.items.get(*idx as usize)
            && let Some(on_select) = &mut self.on_select
        {
            on_select(item, cx);
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        // Clean up preview document before cancelling
        self.cleanup_preview_document(cx);

        if let Some(on_cancel) = &mut self.on_cancel {
            on_cancel(cx);
        }
    }

    fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.show_preview = !self.show_preview;
        self.cached_dimensions = None;

        if self.show_preview {
            self.load_preview_for_selected_item(cx);
        } else {
            self.cleanup_preview_document(cx);
            self.preview_content = None;
            self.preview_content_path = None;
            self.preview_loading = false;
        }

        cx.notify();
    }

    fn calculate_dimensions(&self, window_size: Size<Pixels>) -> CachedDimensions {
        let min_width_for_preview = 800.0;
        let window_width = f32::from(window_size.width) as f64;
        let window_height = window_size.height;

        let show_preview = self.show_preview && window_width > min_width_for_preview;

        // Calculate fixed dimensions to prevent size changes
        let total_width = if self.is_diagnostic_picker() {
            px(900.0)
        } else if self.is_code_action_picker() {
            px(600.0)
        } else {
            px(800.0)
        }
        .min((window_size.width - px(32.0)).max(px(0.0)));

        // Calculate height based on items with max 60% of window
        let items_height = if self.is_grouped_picker() {
            self.grouped_rows
                .iter()
                .take(24)
                .map(|row| match row {
                    GroupedRow::FileHeader { .. } => px(28.0),
                    GroupedRow::CodeActionHeader { .. } => CODE_ACTION_HEADER_HEIGHT,
                    GroupedRow::Item { filtered_index } => self
                        .filtered_indices
                        .get(*filtered_index)
                        .and_then(|index| self.items.get(*index as usize))
                        .map_or(px(32.0), Self::row_height_for_item),
                })
                .fold(px(0.0), |height, row_height| height + row_height)
        } else {
            let item_count = if self.filtered_indices.is_empty() && self.query.is_empty() {
                self.items.len()
            } else {
                self.filtered_indices.len()
            };
            px(32.0) * item_count.min(20) as f32
        };
        let header_footer_height = px(80.0); // Space for search bar, footer, etc.
        let content_height = items_height + header_footer_height;

        // Limit to 60% of window height
        let max_allowed_height = window_height * 0.6;
        let max_height = content_height.min(max_allowed_height).max(px(200.0)); // Min height of 200px

        let (list_width, preview_width) = Self::split_widths_for_preview(show_preview, total_width);

        CachedDimensions {
            window_size,
            total_width,
            max_height,
            list_width,
            preview_width,
            show_preview,
        }
    }

    fn split_widths_for_preview(show_preview: bool, total_width: Pixels) -> (Pixels, Pixels) {
        if show_preview {
            (px(400.0), total_width - px(400.0))
        } else {
            (total_width, px(0.0))
        }
    }

    fn should_truncate_row_text(show_preview: bool) -> bool {
        show_preview
    }

    fn load_preview_for_selected_item(&mut self, cx: &mut Context<Self>) {
        // A selection change owns a new preview, including when it has no result.
        // Dropping the old task cancels its foreground completion.
        self.cleanup_preview_document(cx);
        self.preview_content = None;
        if !self.show_preview {
            return;
        }

        let Some(selected_idx) = self.filtered_indices.get(self.selected_index).copied() else {
            self.preview_content = None;
            self.preview_content_path = None;
            return;
        };

        let Some(item) = self.items.get(selected_idx as usize).cloned() else {
            self.preview_content = None;
            self.preview_content_path = None;
            return;
        };

        // Try to extract path from item data
        // Handle buffer picker items (DocumentId, Option<PathBuf>) first
        if let Some((_doc_id, _path_opt)) = item
            .data
            .downcast_ref::<(helix_view::DocumentId, Option<std::path::PathBuf>)>()
        {
            // For buffer picker items, always use the existing document content
            // Don't create a new document for preview
            // Try provider to fetch buffer content
            if let Some(provider) = &self.preview_text_provider_cb
                && let Some((text, path)) = provider(&item, cx)
            {
                self.preview_loading = false;
                self.preview_content = Some(text);
                self.preview_content_path = path;
                cx.notify();
            }
        }
        // Try standalone PathBuf (for file picker)
        else if let Some(path_buf) = item.data.downcast_ref::<std::path::PathBuf>().cloned() {
            if let Some(provider) = &self.preview_text_provider_cb
                && let Some((text, path)) = provider(&item, cx)
            {
                self.preview_loading = false;
                self.preview_content = Some(text);
                self.preview_content_path = path;
                cx.notify();
                return;
            }

            if self.start_preview_text_task_for_item(item.clone(), selected_idx, cx) {
                return;
            }

            self.load_file_preview(path_buf, cx);
        } else {
            // Debug: check what type we actually have
            warn!(
                type_id = ?item.data.type_id(),
                "Preview not available for item with type_id"
            );
            // Try provider as a last resort for non-file items
            if let Some(provider) = &self.preview_text_provider_cb
                && let Some((text, path)) = provider(&item, cx)
            {
                self.preview_loading = false;
                self.preview_content = Some(text);
                self.preview_content_path = path;
                cx.notify();
                return;
            }
            if self.start_preview_text_task_for_item(item, selected_idx, cx) {
                return;
            }
            self.preview_content = Some("Preview not available".to_string());
            self.preview_content_path = None;
            cx.notify();
        }
    }

    fn start_preview_text_task_for_item(
        &mut self,
        item: PickerItem,
        selected_idx: u32,
        cx: &mut Context<Self>,
    ) -> bool {
        let task = self
            .preview_text_task_provider_cb
            .as_ref()
            .and_then(|provider| provider(&item, cx));
        let Some(task) = task else {
            return false;
        };

        self.cleanup_preview_document(cx);

        let expected_label = item.label.clone();
        let expected_file_path = item.file_path.clone();

        self.preview_loading = true;
        self.preview_content = Some("Loading...".to_string());
        self.preview_content_path = expected_file_path.clone();
        cx.notify();

        self.preview_task = Some(cx.spawn(async move |view_weak, cx| {
            let result = task.await;

            _ = view_weak.update(cx, |this, cx| {
                let selected_item_still_current = this
                    .filtered_indices
                    .get(this.selected_index)
                    .copied()
                    .and_then(|current_idx| {
                        this.items.get(current_idx as usize).map(|item| {
                            current_idx == selected_idx
                                && item.label == expected_label
                                && item.file_path == expected_file_path
                        })
                    })
                    .unwrap_or(false);

                this.preview_loading = false;
                if !selected_item_still_current {
                    cx.notify();
                    return;
                }

                match result {
                    Some((text, path)) => {
                        this.preview_content = Some(text);
                        this.preview_content_path = path.or(expected_file_path);
                    }
                    None => {
                        this.preview_content = Some("Preview not available".to_string());
                        this.preview_content_path = expected_file_path;
                    }
                }
                cx.notify();
            });
        }));

        true
    }

    fn load_file_preview(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        // Clean up previous preview document if any
        self.cleanup_preview_document(cx);

        self.preview_loading = true;
        self.preview_content = Some("Loading...".to_string());
        self.preview_content_path = Some(path.clone());
        cx.notify();

        // Capability-driven open is not used in this minimal integration; rely on callbacks
        // When spawning from Context<T>, the closure gets WeakEntity<T> as first param
        let preview_path = path.clone();
        let read = cx.background_executor().spawn(async move {
            use std::io::Read;

            let is_dir = path.is_dir();
            let content = if is_dir {
                // Load directory listing
                match std::fs::read_dir(&path) {
                    Ok(entries) => {
                        let mut content = format!("Directory: {}\n\n", path.display());
                        let mut items: Vec<_> =
                            entries.collect::<Result<Vec<_>, _>>().unwrap_or_default();
                        items.sort_by(|a, b| {
                            let a_is_dir = a.file_type().map(|t| t.is_dir()).unwrap_or(false);
                            let b_is_dir = b.file_type().map(|t| t.is_dir()).unwrap_or(false);
                            match (a_is_dir, b_is_dir) {
                                (true, false) => std::cmp::Ordering::Less,
                                (false, true) => std::cmp::Ordering::Greater,
                                _ => a.file_name().cmp(&b.file_name()),
                            }
                        });

                        for entry in items.iter().take(100) {
                            let name = entry.file_name();
                            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                            content.push_str(&format!(
                                "{}{}\n",
                                if is_dir { "📁 " } else { "📄 " },
                                name.to_string_lossy()
                            ));
                        }
                        if items.len() > 100 {
                            content
                                .push_str(&format!("\n... and {} more items\n", items.len() - 100));
                        }
                        content
                    }
                    Err(e) => format!("Error reading directory: {e}"),
                }
            } else {
                // Read only a bounded prefix, with one lookahead byte for truncation.
                let read = std::fs::File::open(&path).and_then(|file| {
                    let size = file.metadata()?.len();
                    let mut bytes = Vec::new();
                    file.take(PICKER_PREVIEW_MAX_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)?;
                    let truncated = bytes.len() > PICKER_PREVIEW_MAX_BYTES;
                    bytes.truncate(PICKER_PREVIEW_MAX_BYTES);
                    let text = match std::str::from_utf8(&bytes) {
                        Ok(text) => text,
                        Err(err) if truncated && err.error_len().is_none() => {
                            std::str::from_utf8(&bytes[..err.valid_up_to()]).unwrap()
                        }
                        Err(err) => return Err(std::io::Error::other(err)),
                    };
                    Ok((text.to_owned(), truncated, size))
                });
                match read {
                    Ok((content, truncated, size)) => {
                        if truncated {
                            format!(
                                "{}\n\n[File truncated - showing first 10KB of {}KB total]",
                                content,
                                size / 1024
                            )
                        } else {
                            content
                        }
                    }
                    Err(_) => {
                        // Try to read as binary and show info
                        match std::fs::metadata(&path) {
                            Ok(meta) => format!(
                                "Binary file: {}\nSize: {} bytes\nModified: {:?}",
                                path.display(),
                                meta.len(),
                                meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                            ),
                            Err(e) => format!("Error reading file: {e}"),
                        }
                    }
                }
            };
            (content, is_dir)
        });
        self.preview_task = Some(cx.spawn(async move |view_weak, cx| {
            let (content, is_dir) = read.await;

            _ = view_weak.update(cx, |this, cx| {
                // For directories, just show the content as before
                if is_dir {
                    this.preview_loading = false;
                    this.preview_content = Some(content);
                    this.preview_content_path = Some(preview_path.clone());
                    cx.notify();
                    return;
                }

                // If we didn't manage to open via capability earlier, try legacy callback
                if this.preview_text_renderer_cb.is_none()
                    && (this.preview_doc_id.is_none() || this.preview_view_id.is_none())
                    && let Some(open_preview) = &this.open_preview_cb
                    && let Some((doc_id, view_id)) = open_preview(&preview_path, cx)
                {
                    this.preview_doc_id = Some(doc_id);
                    this.preview_view_id = Some(view_id);
                }

                // Always store the loaded preview text so the text renderer can use it
                this.preview_content = Some(content);
                this.preview_content_path = Some(preview_path);

                // Display the plain text or syntax-rendered preview regardless of capability
                // (Rich document rendering can be added in a future step.)
                this.preview_loading = false;
                cx.notify();
            });
        }));

        // (Non-file provider handled in load_preview_for_selected_item)
    }

    /// Clean up preview document - public method for external cleanup
    pub fn cleanup(&mut self, cx: &mut Context<Self>) {
        self.cleanup_preview_document(cx);
    }

    fn cleanup_preview_document(&mut self, cx: &mut Context<Self>) {
        // Cancel any pending preview task
        self.preview_task = None;
        self.preview_loading = false;
        self.preview_content_path = None;

        // Only clean up if we have both doc_id and view_id
        // (view_id indicates we created a new document for preview)
        if let (Some(doc_id), Some(view_id)) = (self.preview_doc_id, self.preview_view_id) {
            // Use provided callback for closing
            if let Some(close_preview) = &self.close_preview_cb {
                (close_preview)(doc_id, view_id, cx);
            }

            // Clear IDs
            self.preview_doc_id = None;
            self.preview_view_id = None;
        } else {
            // If we only have doc_id (no view_id), it means we're showing an existing buffer
            // Just clear the reference, don't close the document
            self.preview_doc_id = None;
        }
    }
}

impl Focusable for PickerView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for PickerView {}

impl Drop for PickerView {
    fn drop(&mut self) {
        // Clean up preview document when picker is closed
        // Note: We can't use update() in drop, so cleanup happens via cleanup_preview_document
        // when the picker is dismissed or a new file is selected
    }
}

impl FocusableModal for PickerView {}

impl PickerView {
    fn render_diagnostic_file_header(
        &self,
        path: String,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let sizes = cx.global::<crate::Theme>().tokens.sizes;
        div()
            .debug_selector(|| "diagnostic-file-header".into())
            .h(sizes.button_height_sm)
            .w_full()
            .px(sizes.space_4)
            .flex()
            .items_center()
            .flex_shrink_0()
            .border_b_1()
            .border_color(self.style.modal_style.border)
            .truncate()
            .font_family(Self::ui_font_family(cx))
            .text_size(sizes.text_xs)
            .text_color(self.style.modal_style.prompt_text)
            .child(path)
            .into_any_element()
    }

    fn render_code_action_header(
        &self,
        group: &CodeActionGroup,
        show_server: bool,
        divider: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let tokens = cx.global::<crate::Theme>().tokens;
        let muted = self.style.modal_style.prompt_text;
        div()
            .debug_selector(|| "code-action-group-header".into())
            .h(CODE_ACTION_HEADER_HEIGHT)
            .when(divider, |this| {
                this.border_t_1()
                    .border_color(self.style.modal_style.border)
            })
            .w_full()
            .px(tokens.sizes.space_3)
            .pt(tokens.sizes.space_1)
            .flex()
            .items_center()
            .gap(tokens.sizes.space_2)
            .flex_shrink_0()
            .font_family(Self::ui_font_family(cx))
            .text_size(tokens.sizes.text_xs)
            .text_color(muted)
            .when_some(group.severity, |this, severity| {
                this.child(
                    div()
                        .size(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(Self::diagnostic_severity_color(&tokens, severity)),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(self.style.modal_style.text)
                    // A diagnostic's covered text comes from the document.
                    .when(group.detail.is_some(), |this| {
                        this.font_family(
                            cx.global::<nucleotide_types::FontSettings>()
                                .fixed_font
                                .family
                                .clone(),
                        )
                    })
                    .child(group.title.clone()),
            )
            .when_some(group.detail.clone(), |this, detail| {
                this.child(div().flex_1().min_w(px(0.0)).truncate().child(detail))
            })
            .when(group.detail.is_none(), |this| this.child(div().flex_1()))
            .when(show_server, |this| {
                this.child(div().flex_shrink_0().child(group.server.clone()))
            })
            .into_any_element()
    }

    fn render_code_action_item(
        &self,
        item: &PickerItem,
        filtered_index: usize,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(ColumnData::CodeAction { preferred, .. }) = item.columns.as_ref() else {
            return div().into_any_element();
        };
        let preferred = *preferred;
        let tokens = cx.global::<crate::Theme>().tokens;
        let text_color = if is_selected {
            self.style.modal_style.selected_text
        } else {
            self.style.modal_style.text
        };

        div()
            .id(("code-action-item", filtered_index))
            .debug_selector(move || format!("code-action-row-{filtered_index}"))
            .h(CODE_ACTION_ROW_HEIGHT)
            .w_full()
            .pl(tokens.sizes.space_6)
            .pr(tokens.sizes.space_3)
            .flex()
            .items_center()
            .gap(tokens.sizes.space_2)
            .cursor_pointer()
            .font_family(Self::ui_font_family(cx))
            .text_size(tokens.sizes.text_sm)
            .text_color(text_color)
            .when(is_selected, |this| {
                this.bg(self.style.modal_style.selected_background)
            })
            .when(!is_selected, |this| {
                let hover_bg = tokens.chrome.surface_hover;
                this.hover(move |style| style.bg(hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |picker, _event, _window, cx| {
                    picker.selected_index = filtered_index;
                    picker.confirm_selection(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(item.label.clone()),
            )
            .when(preferred, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .text_size(tokens.sizes.text_xs)
                        .text_color(if is_selected {
                            text_color
                        } else {
                            self.style.modal_style.prompt_text
                        })
                        .child("preferred"),
                )
            })
            .into_any_element()
    }

    fn render_diagnostic_item(
        &self,
        item: &PickerItem,
        filtered_index: usize,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(ColumnData::Diagnostic {
            severity,
            icon_path,
            line,
            column,
            message,
            source,
            code,
            tags,
            ..
        }) = item.columns.as_ref()
        else {
            return div().into_any_element();
        };

        let tokens = cx.global::<crate::Theme>().tokens;
        let icon_color = Self::diagnostic_severity_color(&tokens, *severity);
        let primary_text = if is_selected {
            self.style.modal_style.selected_text
        } else {
            self.style.modal_style.text
        };
        let secondary_text = self.style.modal_style.prompt_text;
        let message_summary = diagnostic_message_summary(message).to_string();
        let mut metadata = format!("{line}:{column}");
        if let Some(source) = source {
            metadata.push_str("  ");
            metadata.push_str(source);
        }
        if let Some(code) = code {
            metadata.push_str("  ");
            metadata.push_str(code);
        }

        div()
            .id(("diagnostic-picker-item", filtered_index))
            .debug_selector(move || format!("diagnostic-row-{filtered_index}"))
            .relative()
            .h(px(52.0))
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .when(is_selected, |this| {
                this.bg(self.style.modal_style.selected_background)
            })
            .when(!is_selected, |this| {
                let hover_bg = tokens.chrome.surface_hover;
                this.hover(move |style| style.bg(hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |picker, _event, _window, cx| {
                    picker.selected_index = filtered_index;
                    picker.confirm_selection(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.0))
                    .bg(icon_color)
                    .debug_selector(move || format!("diagnostic-rail-{filtered_index}")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .px(tokens.sizes.space_4)
                    .flex()
                    .items_center()
                    .gap(tokens.sizes.space_3)
                    .child(
                        div()
                            .w(tokens.sizes.space_6)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(
                                svg()
                                    .path(icon_path.clone())
                                    .size(tokens.sizes.space_5)
                                    .text_color(icon_color),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(tokens.sizes.space_1)
                            .font_family(Self::ui_font_family(cx))
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(tokens.sizes.text_sm)
                                    .text_color(primary_text)
                                    .child(message_summary),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(tokens.sizes.text_xs)
                                    .text_color(secondary_text)
                                    .child(metadata),
                            ),
                    )
                    .children(tags.iter().map(|tag| {
                        div()
                            .px(tokens.sizes.space_2)
                            .py(tokens.sizes.space_1)
                            .flex_shrink_0()
                            .rounded(tokens.sizes.radius_sm)
                            .border_1()
                            .border_color(self.style.modal_style.border)
                            .text_size(tokens.sizes.text_xs)
                            .text_color(secondary_text)
                            .child(Self::diagnostic_tag_label(tag))
                    })),
            )
            .into_any_element()
    }

    fn render_picker_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Ensure text entry works as soon as the picker opens.
        let query_focus = self.query_input.read(cx).focus_handle(cx);
        self.ensure_focus(window, cx, &query_focus);

        // Load initial preview if not already loaded
        if !self.initial_preview_loaded && !self.filtered_indices.is_empty() {
            self.initial_preview_loaded = true;
            self.load_preview_for_selected_item(cx);
        }

        let font = Self::ui_font(cx);
        let window_size = window.viewport_size();

        // Check if we need to recalculate dimensions
        let dimensions = if let Some(cached) = self.cached_dimensions {
            // Only recalculate if window size changed
            if cached.window_size != window_size {
                self.calculate_dimensions(window_size)
            } else {
                cached
            }
        } else {
            self.calculate_dimensions(window_size)
        };

        // Update cache
        self.cached_dimensions = Some(dimensions);

        let total_width = dimensions.total_width;
        let max_height = dimensions.max_height;
        let list_width = dimensions.list_width;
        let preview_width = dimensions.preview_width;
        let show_preview = dimensions.show_preview;
        let truncate_row_text = Self::should_truncate_row_text(show_preview);
        let is_diagnostic_picker = self.is_diagnostic_picker();
        let is_grouped_picker = self.is_grouped_picker();
        let is_code_action_picker = self.is_code_action_picker();
        let ui_theme = cx.global::<crate::Theme>().clone();

        div()
            .flex()
            .flex_col()
            .key_context(PICKER_CONTEXT)
            .w(total_width)
            .h(max_height) // Use fixed height instead of max_h to prevent size changes
            .bg(self.style.modal_style.background)
            .border_1()
            .border_color(self.style.modal_style.border)
            .rounded(ui_theme.tokens.sizes.radius_md)
            .shadow(vec![
                ui_theme.tokens.chrome.shadow_lg.to_box_shadow(false),
                ui_theme
                    .tokens
                    .chrome
                    .inset_highlight
                    .to_box_shadow(true),
            ])
            .font(font)
            .text_size(px(cx.global::<nucleotide_types::UiFontConfig>().size))
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            // Use GPUI actions instead of direct key handling
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::SelectPrev, _window, cx| {
                    this.move_selection(-1, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::SelectNext, _window, cx| {
                    this.move_selection(1, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::SelectFirst, _window, cx| {
                    this.move_selection(-(this.selected_index as isize), cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::SelectLast, _window, cx| {
                    let last_index = this.filtered_indices.len().saturating_sub(1);
                    let delta = last_index as isize - this.selected_index as isize;
                    this.move_selection(delta, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::ConfirmSelection, _window, cx| {
                    this.confirm_selection(cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::DismissPicker, _window, cx| {
                    this.cancel(cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::actions::picker::TogglePreview, _window, cx| {
                    this.toggle_preview(cx);
                },
            ))
            .when(is_diagnostic_picker, |this| {
                this.child(
                    div()
                        .h(ui_theme.tokens.sizes.button_height_md)
                        .px(ui_theme.tokens.sizes.space_4)
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(self.style.modal_style.border)
                        .text_color(self.style.modal_style.text)
                        .child(
                            self.title
                                .clone()
                                .unwrap_or_else(|| "Diagnostics".into()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(ui_theme.tokens.sizes.space_2)
                        .px(ui_theme.tokens.sizes.space_4)
                        .h(ui_theme.tokens.sizes.button_height_lg)
                        .border_b_1()
                        .border_color(self.style.modal_style.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .items_center()
                                .child(self.query_input.clone()),
                        )
                        .child(self.diagnostic_filter_chip(None, cx))
                        .child(self.diagnostic_filter_chip(
                            Some(helix_core::diagnostic::Severity::Error),
                            cx,
                        ))
                        .child(self.diagnostic_filter_chip(
                            Some(helix_core::diagnostic::Severity::Warning),
                            cx,
                        ))
                        .child(self.diagnostic_filter_chip(
                            Some(helix_core::diagnostic::Severity::Info),
                            cx,
                        ))
                        .child(self.diagnostic_filter_chip(
                            Some(helix_core::diagnostic::Severity::Hint),
                            cx,
                        )),
                )
            })
            .when(!is_diagnostic_picker, |this| {
                this.child(
                    // Search input with result count display
                    div()
                        .flex()
                        .items_center()
                        .px(ui_theme.tokens.sizes.space_4)
                        .gap(ui_theme.tokens.sizes.space_3)
                        .h(ui_theme.tokens.sizes.space_10)
                        .border_b_1()
                        .border_color(self.style.modal_style.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .items_center()
                                .child(self.query_input.clone()),
                        )
                        .child(
                            div()
                                .text_size(cx.global::<crate::Theme>().tokens.sizes.text_sm)
                                .text_color(self.style.modal_style.prompt_text)
                                .child(if self.filtered_indices.is_empty() {
                                    "0/0".to_string()
                                } else {
                                    format!(
                                        "{}/{}",
                                        self.selected_index + 1,
                                        self.filtered_indices.len()
                                    )
                                }),
                        ),
                )
            })
            // Add column headers for buffer picker
            .when(
                self.items
                    .first()
                    .map(|item| {
                        // Check if this is a buffer picker by looking at the label format
                        let parts: Vec<&str> = item.label.split_whitespace().collect();
                        // Check if first part looks like an ID (numeric or starts with digit)
                        parts.len() >= 3 && parts[0].chars().next().is_some_and(char::is_numeric)
                    })
                    .unwrap_or(false),
                |this| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .px(ui_theme.tokens.sizes.space_4)
                            .py(ui_theme.tokens.sizes.space_1)
                            .border_b_1()
                            .border_color(self.style.modal_style.border)
                            .text_color(self.style.modal_style.prompt_text)
                            .font_family(Self::ui_font_family(cx))
                            .text_size(ui_theme.tokens.sizes.text_sm)
                            .child(
                                div()
                                    .flex()
                                    .w_full()
                                    .gap(ui_theme.tokens.sizes.space_2)
                                    .child(
                                        // ID header
                                        div().w(px(50.0)).child("id"),
                                    )
                                    .child(
                                        // Flags header
                                        div().w(px(30.0)).text_center().child("flags"),
                                    )
                                    .child(
                                        // Path header
                                        div().flex_1().min_w(px(0.0)).child("path"),
                                    ),
                            ),
                    )
                },
            )
            .child(
                // Main content area - horizontal split
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(
                        // File list using proper GPUI uniform_list
                        div()
                            .flex()
                            .flex_col()
                            .w(list_width)
                            .h_full() // Use fixed height instead of flex_1
                            .overflow_hidden() // Ensure overflow is hidden
                            .when(show_preview, |this| {
                                this.border_r_1()
                                    .border_color(self.style.modal_style.border)
                            })
                            .when(self.filtered_indices.is_empty(), |this| {
                                this.child(
                                    StateView::new("picker-no-matches", "No matches found")
                                        .detail("Try a broader search.")
                                        .icon("icons/search.svg")
                                        .compact(true),
                                )
                            })
                            .when(
                                is_grouped_picker && !self.filtered_indices.is_empty(),
                                |this| {
                                    this.child(
                                        list(
                                            self.grouped_list_state.clone(),
                                            cx.processor(
                                                move |picker,
                                                      display_index: usize,
                                                      _window,
                                                      cx| {
                                                    let Some(display_row) = picker
                                                        .grouped_rows
                                                        .get(display_index)
                                                        .cloned()
                                                    else {
                                                        return div().into_any_element();
                                                    };

                                                    match display_row {
                                                        GroupedRow::FileHeader {
                                                            path,
                                                        } => picker
                                                            .render_diagnostic_file_header(path, cx),
                                                        GroupedRow::CodeActionHeader {
                                                            group,
                                                            show_server,
                                                        } => picker.render_code_action_header(
                                                            &group,
                                                            show_server,
                                                            display_index > 0,
                                                            cx,
                                                        ),
                                                        GroupedRow::Item {
                                                            filtered_index,
                                                        } => {
                                                            let Some(item_index) = picker
                                                                .filtered_indices
                                                                .get(filtered_index)
                                                                .copied()
                                                            else {
                                                                return div().into_any_element();
                                                            };
                                                            let Some(item) =
                                                                picker.items.get(item_index as usize)
                                                            else {
                                                                return div().into_any_element();
                                                            };
                                                            let is_selected =
                                                                filtered_index
                                                                    == picker.selected_index;
                                                            if matches!(
                                                                item.columns,
                                                                Some(ColumnData::CodeAction { .. })
                                                            ) {
                                                                picker.render_code_action_item(
                                                                    item,
                                                                    filtered_index,
                                                                    is_selected,
                                                                    cx,
                                                                )
                                                            } else {
                                                                picker.render_diagnostic_item(
                                                                    item,
                                                                    filtered_index,
                                                                    is_selected,
                                                                    cx,
                                                                )
                                                            }
                                                        }
                                                    }
                                                },
                                            ),
                                        )
                                        .w_full()
                                        .h_full(),
                                    )
                                },
                            )
                            .when(
                                !is_grouped_picker && !self.filtered_indices.is_empty(),
                                |this| {
                                this.child(
                                    uniform_list(
                                        "picker-items",
                                        self.filtered_indices.len(),
                                        cx.processor(
                                            move |picker,
                                                  visible_range: Range<usize>,
                                                  _window,
                                                  cx| {
                                                visible_range
                                                    .map(|visible_idx| {
                                                        let item_idx = picker.filtered_indices
                                                            [visible_idx]
                                                            as usize;
                                                        let item = &picker.items[item_idx];
                                                        let is_selected =
                                                            visible_idx == picker.selected_index;
                                                        // Full-width wrapper for selection background
                                                        div()
                                                            .id(("picker-item", visible_idx))
                                                            .debug_selector(move || format!("picker-row-{visible_idx}"))
                                                            .w_full() // Extend to full width
                                                            .h(Self::row_height_for_item(item)) // Fixed height for items
                                                            .flex() // Make it a flex container
                                                            .items_center() // Center content vertically
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(
                                                                    move |picker,
                                                                          _event,
                                                                          _window,
                                                                          cx| {
                                                                        picker.selected_index =
                                                                            visible_idx;
                                                                        picker
                                                                            .confirm_selection(cx);
                                                                    },
                                                                ))
                                                            .when(is_selected, |this| {
                                                                this.bg(picker
                                                                    .style
                                                                    .modal_style
                                                                    .selected_background)
                                                            })
                                                            .child(
                                                                // Content wrapper with padding
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .px_3()
                                                                    .w_full()
                                                                    .min_w(px(0.0))
                                                                    .when(is_selected, |this| {
                                                                        this.text_color(
                                                                            picker
                                                                                .style
                                                                                .modal_style
                                                                                .selected_text,
                                                                        )
                                                                    })
                                                                    .when(!is_selected, |this| {
                                                                        this.text_color(
                                                                            picker.style.modal_style.text,
                                                                        )
                                                                    })
                                                            .child(
                                                                // Use structured columns if available, fallback to simple label
                                                                match &item.columns {
                                                                    Some(ColumnData::BufferColumns { id, flags, path }) => {
                                                                        // Direct column access for buffer picker
                                                                        div()
                                                                        .flex()
                                                                        .flex_1()
                                                                        .w_full()
                                                                        .min_w(px(0.0))
                                                                        .items_center()
                                                                        .gap_2()
                                                                        .font_family(Self::ui_font_family(cx))
                                                                        .child(
                                                                            // ID column
                                                                            div()
                                                                                .w(px(50.0))
                                                                                .flex()
                                                                                .items_center()
                                                                                .when(truncate_row_text, |this| {
                                                                                    this.overflow_hidden().text_ellipsis()
                                                                                })
                                                                                .child(id.clone())
                                                                        )
                                                                        .child(
                                                                            // Flags column
                                                                            div()
                                                                                .w(px(30.0))
                                                                                .flex()
                                                                                .items_center()
                                                                                .justify_center()
                                                                                .child(flags.clone())
                                                                        )
                                                                        .child(
                                                                            // Path column
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w(px(0.0))
                                                                                .flex()
                                                                                .items_center()
                                                                                .when(truncate_row_text, |this| {
                                                                                    this.overflow_hidden().text_ellipsis()
                                                                                })
                                                                                .child(path.clone())
                                                                        )
                                                                        .into_any_element()
                                                                    }
                                                                    Some(ColumnData::Command { bindings, doc }) => div()
                                                                        .flex()
                                                                        .flex_1()
                                                                        .w_full()
                                                                        .min_w(px(0.0))
                                                                        .items_center()
                                                                        .gap_3()
                                                                        .font_family(Self::ui_font_family(cx))
                                                                        .child(
                                                                            div()
                                                                                .w(px(240.0))
                                                                                .flex_shrink_0()
                                                                                .overflow_hidden()
                                                                                .text_ellipsis()
                                                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                                                .child(item.label.clone()),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .w(px(120.0))
                                                                                .flex_shrink_0()
                                                                                .overflow_hidden()
                                                                                .text_ellipsis()
                                                                                .text_size(cx.global::<crate::Theme>().tokens.sizes.text_sm)
                                                                                .text_color(picker.style.modal_style.prompt_text)
                                                                                .child(bindings.clone()),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w(px(0.0))
                                                                                .overflow_hidden()
                                                                                .text_ellipsis()
                                                                                .whitespace_nowrap()
                                                                                .text_size(cx.global::<crate::Theme>().tokens.sizes.text_sm)
                                                                                .text_color(picker.style.modal_style.prompt_text)
                                                                                .child(doc.clone()),
                                                                        )
                                                                        .into_any_element(),
                                                                    Some(ColumnData::CodeAction { .. }) => picker
                                                                        .render_code_action_item(
                                                                            item,
                                                                            visible_idx,
                                                                            is_selected,
                                                                            cx,
                                                                        ),
                                                                    Some(ColumnData::Diagnostic { .. }) => picker
                                                                        .render_diagnostic_item(
                                                                            item,
                                                                            visible_idx,
                                                                            is_selected,
                                                                            cx,
                                                                        ),
                                                                    None => {
                                                                        // File picker or other non-buffer items
                                                                        div()
                                                                            .flex()
                                                                            .flex_1()
                                                                            .w_full()
                                                                            .min_w(px(0.0))
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .when(truncate_row_text, |this| this.overflow_hidden())
                                                                            .when_some(
                                                                                item.file_path.as_ref(),
                                                                                |this, file_path| {
                                                                                    // Render VcsIcon for file items
                                                                                    this.child({
                                                                                        // Create VcsIcon with embedded VCS status and proper text color,
                                                                                        // then render with theme-aware colors using the current Theme
                                                                                        let icon = VcsIcon::from_path(file_path, false)
                                                                                            .size(16.0)
                                                                                            .text_color(picker.style.modal_style.text)
                                                                                            .vcs_status(item.vcs_status);
                                                                                        let theme = cx.global::<crate::Theme>();
                                                                                        icon.render_with_theme(theme)
                                                                                    })
                                                                                }
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex_1()
                                                                                    .min_w(px(0.0))
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .when(truncate_row_text, |this| {
                                                                                        this.overflow_hidden().text_ellipsis()
                                                                                    })
                                                                                    .font_family(Self::ui_font_family(cx))
                                                                                    .when(item.file_path.is_some(), |this| {
                                                                                        this.font_weight(gpui::FontWeight::MEDIUM)
                                                                                    })
                                                                                    .child(if item.file_path.is_some() {
                                                                                        item.label.rsplit(['/', '\\']).next().unwrap_or(&item.label).to_string()
                                                                                    } else {
                                                                                        item.label.to_string()
                                                                                    })
                                                                            )
                                                                            .when(item.file_path.is_some(), |this| {
                                                                                let parent = item.label.rsplit_once(['/', '\\']).map(|(parent, _)| parent);
                                                                                this.when_some(parent, |this, parent| {
                                                                                    this.child(
                                                                                        div()
                                                                                            .min_w(px(0.0))
                                                                                            .max_w(list_width * 0.55)
                                                                                            .overflow_hidden()
                                                                                            .text_ellipsis()
                                                                                            .text_size(cx.global::<crate::Theme>().tokens.sizes.text_sm)
                                                                                            .text_color(picker.style.modal_style.prompt_text)
                                                                                            .child(parent.to_string())
                                                                                    )
                                                                                })
                                                                            })
                                                                            .into_any_element()
                                                                    }
                                                                },
                                                            )
                                                            .when_some(
                                                                item.sublabel.as_ref(),
                                                                |this, sublabel| {
                                                                    this.child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .when(truncate_row_text, |this| {
                                                                                this.overflow_hidden().text_ellipsis()
                                                                            })
                                    .text_size(cx.global::<crate::Theme>().tokens.sizes.text_sm)
                                                                            .text_color(
                                                                                picker
                                                                                    .style
                                                                                    .modal_style
                                                                                    .prompt_text,
                                                                            )
                                                                            .child(
                                                                                sublabel.clone(),
                                                                            ),
                                                                    )
                                                                },
                                                            )
                                                            ) // Close content wrapper div
                                                    })
                                                    .collect()
                                            },
                                        ),
                                    )
                                    .w_full()
                                    .h_full() // Use fixed height instead of flex_1
                                    .track_scroll(&self.list_scroll_handle),
                                )
                            },
                            ),
                    )
                    .when(show_preview, |this| {
                        this.child(
                            // Preview panel (right side)
                            div()
                                .flex()
                                .flex_col()
                                .w(preview_width)
                                .h_full() // Use full height instead of flex_1
                                .overflow_hidden() // Ensure overflow is hidden
                                .bg(self.style.preview_background)
                                .child(
                                    // Preview content
                                    div()
                                        .h_full() // Use full height instead of flex_1
                                        .overflow_y_hidden() // Hide overflow for preview content
                                        .child({
                                            // Compute a single AnyElement for the preview area
                                            let preview_el: gpui::AnyElement = if let (Some(doc_id), Some(view_id)) =
                                                (self.preview_doc_id, self.preview_view_id)
                                            {
                                                if let Some(cap) = &self.capability {
                                                    if let Ok(cap) = cap.read() {
                                                        cap.render_preview(doc_id, view_id)
                                                    } else if let Some(renderer) = &self.preview_element_cb {
                                                        (renderer)(doc_id, view_id, cx)
                                                    } else {
                                                    div()
                                                        .px(ui_theme.tokens.sizes.space_4)
                                                        .py(ui_theme.tokens.sizes.space_2)
                                                        .text_size(ui_theme.tokens.sizes.text_sm)
                                                        .text_color(self.style.preview_text)
                                                        .font_family({
                                                            cx.global::<nucleotide_types::FontSettings>()
                                                                .fixed_font
                                                                .family
                                                                .clone()
                                                        })
                                                            .child("Preview available (no renderer)")
                                                            .into_any_element()
                                                    }
                                                } else if let Some(renderer) = &self.preview_element_cb {
                                                    (renderer)(doc_id, view_id, cx)
                                                } else {
                                                    div()
                                                        .px(ui_theme.tokens.sizes.space_4)
                                                        .py(ui_theme.tokens.sizes.space_2)
                                                        .text_size(ui_theme.tokens.sizes.text_sm)
                                                        .text_color(self.style.preview_text)
                                                                                    .font_family({
                                                                                        cx.global::<nucleotide_types::FontSettings>()
                                                                                            .fixed_font
                                                                                            .family
                                                                                            .clone()
                                                                                    })
                                                        .child("Preview available (no renderer)")
                                                        .into_any_element()
                                                }
                                            } else if !self.preview_loading && let (Some(text), Some(renderer)) = (
                                                self.preview_content.as_deref(),
                                                self.preview_text_renderer_cb.as_ref(),
                                            ) {
                                                (renderer)(
                                                    // Leave room for the file/buffer truncation notice.
                                                    str_prefix_at_byte_limit(text, PICKER_PREVIEW_MAX_BYTES + 128),
                                                    self.preview_content_path.as_deref(),
                                                    cx,
                                                )
                                            } else {
                                                // Fallback: plain text preview content
                                                div()
                                                    .px(ui_theme.tokens.sizes.space_4)
                                                    .py(ui_theme.tokens.sizes.space_2)
                                                    .text_size(ui_theme.tokens.sizes.text_sm)
                                                    .text_color(self.style.preview_text)
                                                    .font_family({
                                                        cx.global::<nucleotide_types::FontSettings>()
                                                            .fixed_font
                                                            .family
                                                            .clone()
                                                    })
                                                    .child(match &self.preview_content {
                                                        Some(content) => content.clone(),
                                                        None => "Select a file to preview".to_string(),
                                                    })
                                                    .into_any_element()
                                            };
                                            preview_el
                                        }),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_end()
                    .gap(ui_theme.tokens.sizes.space_4)
                    .px(ui_theme.tokens.sizes.space_3)
                    .py(ui_theme.tokens.sizes.space_2)
                    .border_t_1()
                    .border_color(self.style.modal_style.border)
                    .text_size(ui_theme.tokens.sizes.text_sm)
                    .text_color(self.style.modal_style.prompt_text)
                    .children([("↑ ↓", "Navigate"), ("Enter", if is_code_action_picker { "Apply" } else { "Open" }), ("Esc", "Close")].map(|(key, label)| {
                        div()
                            .flex()
                            .gap(ui_theme.tokens.sizes.space_2)
                            .child(div().text_color(self.style.modal_style.text).font_weight(gpui::FontWeight::MEDIUM).child(key))
                            .child(label)
                    })),
            )
    }
}

impl Render for PickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The picker view itself is the content that will be wrapped by Overlay
        // We only render the inner content here, not the overlay wrapper
        self.render_picker_content(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, point, size};
    use std::sync::Arc;

    fn diagnostic_item(path: &str, severity: helix_core::diagnostic::Severity) -> PickerItem {
        PickerItem {
            label: format!(
                "{} diagnostic",
                PickerView::diagnostic_severity_label(severity)
            )
            .into(),
            sublabel: None,
            data: Arc::new(()),
            file_path: None,
            vcs_status: None,
            columns: Some(ColumnData::Diagnostic {
                severity,
                icon_path: "icons/info.svg".into(),
                path: path.into(),
                line: 1,
                column: 1,
                message: "diagnostic".into(),
                source: None,
                code: None,
                tags: Vec::new(),
            }),
        }
    }

    #[test]
    fn str_prefix_at_byte_limit_uses_utf8_boundary() {
        assert_eq!(str_prefix_at_byte_limit("abcdef", 3), "abc");
        assert_eq!(str_prefix_at_byte_limit("éclair", 1), "");
        assert_eq!(str_prefix_at_byte_limit("éclair", 2), "é");
    }

    #[test]
    fn diagnostic_message_summary_uses_first_trimmed_line() {
        assert_eq!(
            diagnostic_message_summary("  cannot find value\nnot found in this scope  "),
            "cannot find value"
        );
        assert_eq!(diagnostic_message_summary("single line"), "single line");
    }

    #[test]
    fn item_search_text_includes_sublabel_and_columns() {
        let item = PickerItem {
            label: "write".into(),
            sublabel: Some("Save file | aliases: w".into()),
            data: Arc::new(()),
            file_path: None,
            vcs_status: None,
            columns: Some(ColumnData::BufferColumns {
                id: "2".into(),
                flags: "+*".into(),
                path: "src/main.rs".into(),
            }),
        };

        let search_text = PickerView::item_search_text(&item);

        assert!(search_text.contains("write"));
        assert!(search_text.contains("aliases: w"));
        assert!(search_text.contains("src/main.rs"));
    }

    #[test]
    fn item_search_text_includes_diagnostic_columns() {
        let item = PickerItem {
            label: "warning crates/app/src/lib.rs:42 unused import".into(),
            sublabel: None,
            data: Arc::new(()),
            file_path: None,
            vcs_status: None,
            columns: Some(ColumnData::Diagnostic {
                severity: helix_core::diagnostic::Severity::Warning,
                icon_path: "icons/triangle-alert.svg".into(),
                path: "crates/app/src/lib.rs".into(),
                line: 42,
                column: 7,
                message: "unused import".into(),
                source: Some("rustc".into()),
                code: Some("unused_imports".into()),
                tags: vec![helix_core::diagnostic::DiagnosticTag::Unnecessary],
            }),
        };

        let search_text = PickerView::item_search_text(&item);

        assert!(search_text.contains("warning"));
        assert!(search_text.contains("crates/app/src/lib.rs:42:7"));
        assert!(search_text.contains("unused import"));
        assert!(search_text.contains("rustc"));
        assert!(search_text.contains("unused_imports"));
        assert!(search_text.contains("Unnecessary"));
    }

    #[test]
    fn fuzzy_score_searches_ordered_characters_and_exact_substrings() {
        let exact = PickerView::fuzzy_score("write", "write Save file").expect("exact score");
        let fuzzy = PickerView::fuzzy_score("wrt", "write Save file").expect("ordered fuzzy score");

        assert!(exact > fuzzy);
        assert!(PickerView::fuzzy_score("swf", "Save workspace file").is_some());
        assert!(PickerView::fuzzy_score("fwz", "Save workspace file").is_none());
        assert_eq!(PickerView::fuzzy_score("éaz", "éabz"), Some(348));
        assert_eq!(PickerView::fuzzy_score("éaz", "ébaz"), Some(348));
        assert_eq!(PickerView::fuzzy_score("foo", "éxfoo"), Some(9_998));
    }

    #[gpui::test]
    fn diagnostic_filter_keeps_only_selected_severity(cx: &mut TestAppContext) {
        let picker = cx.new(PickerView::new);

        picker.update(cx, |picker, cx| {
            picker.items = vec![
                diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Error),
                diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Warning),
                diagnostic_item("src/lib.rs", helix_core::diagnostic::Severity::Error),
            ];

            picker.set_diagnostic_filter(Some(helix_core::diagnostic::Severity::Error), cx);

            assert_eq!(picker.filtered_indices, vec![0, 2]);
            assert_eq!(picker.diagnostic_count(None), 3);
            assert_eq!(
                picker.diagnostic_count(Some(helix_core::diagnostic::Severity::Error)),
                2
            );
        });
    }

    #[gpui::test]
    fn diagnostic_results_are_grouped_by_path(cx: &mut TestAppContext) {
        let picker = cx.new(PickerView::new);

        picker.update(cx, |picker, _| {
            picker.items = vec![
                diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Error),
                diagnostic_item("src/lib.rs", helix_core::diagnostic::Severity::Warning),
                diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Info),
            ];
            picker.filtered_indices = vec![0, 1, 2];

            picker.group_filtered_items();
            picker.rebuild_grouped_rows();

            assert_eq!(picker.filtered_indices, vec![0, 2, 1]);
            assert_eq!(
                picker.grouped_rows,
                vec![
                    GroupedRow::FileHeader {
                        path: "src/main.rs".into()
                    },
                    GroupedRow::Item { filtered_index: 0 },
                    GroupedRow::Item { filtered_index: 1 },
                    GroupedRow::FileHeader {
                        path: "src/lib.rs".into()
                    },
                    GroupedRow::Item { filtered_index: 2 },
                ]
            );
            picker.selected_index = 2;
            assert_eq!(picker.selected_grouped_row_index(), Some(4));
            picker.scroll_to_selected_item();
            assert_eq!(picker.grouped_list_state.logical_scroll_top().item_ix, 4);
        });
    }

    #[gpui::test]
    fn code_actions_are_listed_under_their_group_in_rank_order(cx: &mut TestAppContext) {
        fn group(title: &str, server: &str) -> CodeActionGroup {
            CodeActionGroup {
                title: title.into(),
                detail: None,
                severity: None,
                server: server.into(),
            }
        }
        fn action(label: &str, group: CodeActionGroup) -> PickerItem {
            PickerItem {
                label: label.to_string().into(),
                sublabel: None,
                data: Arc::new(()),
                file_path: None,
                vcs_status: None,
                columns: Some(ColumnData::CodeAction {
                    group,
                    preferred: false,
                }),
            }
        }

        let picker = cx.new(PickerView::new);
        picker.update(cx, |picker, cx| {
            let alot = group("alot", "collins-lsp");
            let refactor = group("Refactor", "rust-analyzer");
            picker.items = vec![
                action("Change to “alto”", alot.clone()),
                action("Extract into variable", refactor.clone()),
                action("Change to “allot”", alot.clone()),
            ];
            picker.filter_items(cx);

            assert_eq!(picker.filtered_indices, vec![0, 2, 1]);
            assert_eq!(
                picker.grouped_rows,
                vec![
                    GroupedRow::CodeActionHeader {
                        group: alot,
                        show_server: true,
                    },
                    GroupedRow::Item { filtered_index: 0 },
                    GroupedRow::Item { filtered_index: 1 },
                    GroupedRow::CodeActionHeader {
                        group: refactor,
                        show_server: true,
                    },
                    GroupedRow::Item { filtered_index: 2 },
                ]
            );
        });
    }

    #[gpui::test]
    fn diagnostic_filter_chips_handle_mouse_clicks_inside_overlay(cx: &mut TestAppContext) {
        struct PickerOverlayHarness {
            picker: Entity<PickerView>,
        }

        impl Render for PickerOverlayHarness {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                crate::OverlaySurface::new()
                    .top(px(0.0))
                    .on_light_dismiss(|_, _, _| {})
                    .child(self.picker.clone())
            }
        }

        cx.update(|cx| {
            crate::picker_view::init(cx);
            crate::text_input::init(cx);
            cx.set_global(crate::Theme::from_tokens(crate::DesignTokens::dark()));
            cx.set_global(crate::FocusCoordinator::default());
            cx.set_global(nucleotide_types::UiFontConfig {
                family: "Test UI Font".into(),
                size: 13.0,
                weight: nucleotide_types::FontWeight::Normal,
            });
        });

        let (harness, cx) = cx.add_window_view(|_, cx| {
            let picker = cx.new(|cx| {
                PickerView::new(cx)
                    .with_title("Diagnostics")
                    .with_preview(false)
                    .with_items(vec![
                        diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Error),
                        diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Warning),
                    ])
            });
            PickerOverlayHarness { picker }
        });
        cx.run_until_parked();

        let first_rail = cx
            .debug_bounds("diagnostic-rail-0")
            .expect("first diagnostic rail should be rendered");
        let second_rail = cx
            .debug_bounds("diagnostic-rail-1")
            .expect("second diagnostic rail should be rendered");
        assert_eq!(first_rail.size.height, second_rail.size.height);
        let file_header = cx
            .debug_bounds("diagnostic-file-header")
            .expect("diagnostic file header should be rendered");
        let first_row = cx
            .debug_bounds("diagnostic-row-0")
            .expect("first diagnostic row should be rendered");
        assert!(file_header.bottom() <= first_row.top());

        let error_bounds = cx
            .debug_bounds("diagnostic-filter-error")
            .expect("error filter chip should be rendered");
        cx.simulate_click(
            point(error_bounds.center().x, error_bounds.center().y),
            Modifiers::default(),
        );

        let picker = harness.read_with(cx, |harness, _| harness.picker.clone());
        picker.read_with(cx, |picker, _| {
            assert_eq!(
                picker.diagnostic_filter,
                Some(helix_core::diagnostic::Severity::Error)
            );
            assert_eq!(picker.filtered_indices, vec![0]);
        });
    }

    #[gpui::test]
    fn ordinary_picker_rows_confirm_clicked_item(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::Theme::from_tokens(crate::DesignTokens::dark()));
            cx.set_global(crate::FocusCoordinator::default());
            cx.set_global(nucleotide_types::UiFontConfig {
                family: "Test UI Font".into(),
                size: 13.0,
                weight: nucleotide_types::FontWeight::Normal,
            });
        });
        let selected = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let selections = selected.clone();
        let (_, cx) = cx.add_window_view(|_, cx| {
            PickerView::new(cx)
                .with_preview(false)
                .with_items(vec![
                    PickerItem::from_file_path("alpha.txt", "alpha.txt".into(), Arc::new(())),
                    PickerItem::from_file_path("beta.txt", "beta.txt".into(), Arc::new(())),
                ])
                .on_select(move |item, _| selections.borrow_mut().push(item.label.to_string()))
        });
        for width in [900.0, 700.0, 500.0] {
            cx.simulate_resize(size(px(width), px(570.0)));
            cx.run_until_parked();
            let row = cx.debug_bounds("picker-row-1").expect("second result row");
            assert!(row.left() >= px(0.0));
            assert!(row.right() <= px(width), "result row exceeds viewport");
        }
        let second_row = cx.debug_bounds("picker-row-1").expect("second result row");
        cx.simulate_click(second_row.center(), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(*selected.borrow(), vec!["beta.txt"]);
    }

    #[test]
    fn no_preview_layout_gives_full_width_to_list() {
        let total_width = px(800.0);

        let (list_width, preview_width) = PickerView::split_widths_for_preview(false, total_width);

        assert_eq!(list_width, total_width);
        assert_eq!(preview_width, px(0.0));
    }

    #[test]
    fn preview_layout_splits_width_between_list_and_preview() {
        let (list_width, preview_width) = PickerView::split_widths_for_preview(true, px(800.0));

        assert_eq!(list_width, px(400.0));
        assert_eq!(preview_width, px(400.0));
    }

    #[test]
    fn no_preview_rows_do_not_force_text_truncation() {
        assert!(!PickerView::should_truncate_row_text(false));
        assert!(PickerView::should_truncate_row_text(true));
    }

    #[gpui::test]
    fn query_input_changes_filter_items(cx: &mut TestAppContext) {
        let picker = cx.new(PickerView::new);

        picker.update(cx, |picker, _| {
            picker.items = vec![
                PickerItem {
                    label: "write".into(),
                    sublabel: None,
                    data: Arc::new(()),
                    file_path: None,
                    vcs_status: None,
                    columns: None,
                },
                PickerItem {
                    label: "quit".into(),
                    sublabel: None,
                    data: Arc::new(()),
                    file_path: None,
                    vcs_status: None,
                    columns: None,
                },
            ];
            picker.filtered_indices = vec![0, 1];
        });
        let query_input = picker.read_with(cx, |picker, _| picker.query_input.clone());

        cx.update(|cx| {
            query_input.update(cx, |input, cx| {
                input.set_value("wri", cx);
            });
        });

        picker.read_with(cx, |picker, _| {
            assert_eq!(picker.query.as_ref(), "wri");
            assert_eq!(picker.filtered_indices, vec![0]);
        });
    }

    #[gpui::test]
    fn query_input_cancel_clears_non_empty_query(cx: &mut TestAppContext) {
        let picker = cx.new(PickerView::new);
        picker.update(cx, |picker, cx| picker.set_query("abc", cx));
        let query_input = picker.read_with(cx, |picker, _| picker.query_input.clone());

        cx.update(|cx| {
            query_input.update(cx, |_, cx| {
                cx.emit(TextInputEvent::Cancelled);
            });
        });

        picker.read_with(cx, |picker, cx| {
            assert_eq!(picker.query.as_ref(), "");
            assert_eq!(picker.query_input.read(cx).value().as_ref(), "");
        });
    }

    #[gpui::test]
    fn selection_change_replaces_pending_preview_with_bounded_file_text(cx: &mut TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "nucleotide-picker-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        // The prefix ends inside a multibyte character, not at an ASCII boundary.
        let prefix = "x".repeat(PICKER_PREVIEW_MAX_BYTES - 1);
        std::fs::write(&path, format!("{prefix}é{}", "tail".repeat(10_000))).unwrap();
        let picker = cx.new(|cx| {
            PickerView::new(cx)
                .with_items(vec![
                    PickerItem::from_file_path("delayed", "delayed.txt".into(), Arc::new(())),
                    PickerItem::from_file_path("file", path.clone(), Arc::new(path.clone())),
                ])
                .with_preview_text_task_provider_fn(|item, cx| {
                    (item.label.as_ref() == "delayed")
                        .then(|| cx.spawn(async move |_, _| std::future::pending().await))
                })
                .with_preview_text_renderer_fn(|_, _, _| div().into_any_element())
                .with_preview_open_fn(|_, _| panic!("text previews must not open a full document"))
        });

        picker.update(cx, |picker, cx| picker.set_query("delayed", cx));
        assert!(picker.read_with(cx, |picker, _| picker.preview_loading));
        picker.update(cx, |picker, cx| picker.set_query("file", cx));
        cx.run_until_parked();
        picker.read_with(cx, |picker, _| {
            assert!(!picker.preview_loading);
            let content = picker.preview_content.as_deref().unwrap();
            assert!(content.starts_with(&prefix));
            assert!(content[prefix.len()..].starts_with("\n\n[File truncated"));
            assert!(!content.contains("tail"));
            assert_eq!(picker.preview_content_path.as_ref(), Some(&path));
        });

        picker.update(cx, |picker, cx| {
            picker.set_query("delayed", cx);
            picker.set_query("no matches", cx);
        });
        cx.run_until_parked();
        picker.read_with(cx, |picker, _| {
            assert!(!picker.preview_loading);
            assert!(picker.preview_content.is_none());
        });
        std::fs::remove_file(path).unwrap();
    }

    #[gpui::test]
    fn toggle_preview_updates_visibility_and_layout_cache(cx: &mut TestAppContext) {
        let picker = cx.new(PickerView::new);

        picker.update(cx, |picker, cx| {
            picker.cached_dimensions = Some(CachedDimensions {
                window_size: size(px(800.0), px(600.0)),
                total_width: px(800.0),
                max_height: px(400.0),
                list_width: px(400.0),
                preview_width: px(400.0),
                show_preview: true,
            });
            picker.preview_content = Some("stale preview".to_string());
            picker.preview_content_path = Some(PathBuf::from("stale.txt"));
            picker.preview_loading = true;

            picker.toggle_preview(cx);

            assert!(!picker.show_preview);
            assert!(picker.cached_dimensions.is_none());
            assert!(picker.preview_content.is_none());
            assert!(picker.preview_content_path.is_none());
            assert!(!picker.preview_loading);

            picker.toggle_preview(cx);

            assert!(picker.show_preview);
            assert!(picker.cached_dimensions.is_none());
        });
    }

    #[gpui::test]
    fn preview_shortcut_preserves_ctrl_p_navigation(cx: &mut TestAppContext) {
        cx.update(|cx| {
            init(cx);
            crate::text_input::init(cx);
            cx.set_global(crate::Theme::from_tokens(crate::DesignTokens::dark()));
            cx.set_global(nucleotide_types::UiFontConfig {
                family: "Test UI Font".into(),
                size: 13.0,
                weight: nucleotide_types::FontWeight::Normal,
            });
            let font = nucleotide_types::Font {
                family: "Test Editor Font".into(),
                weight: nucleotide_types::FontWeight::Normal,
                style: nucleotide_types::FontStyle::Normal,
            };
            cx.set_global(nucleotide_types::FontSettings {
                fixed_font: font.clone(),
                var_font: font,
            });
        });
        let (picker, cx) = cx.add_window_view(|_, cx| {
            PickerView::new(cx).with_preview(false).with_items(vec![
                diagnostic_item("src/main.rs", helix_core::diagnostic::Severity::Error),
                diagnostic_item("src/lib.rs", helix_core::diagnostic::Severity::Warning),
            ])
        });
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker
                    .query_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            });
        });
        cx.simulate_keystrokes("ctrl-n");
        assert_eq!(picker.read_with(cx, |picker, _| picker.selected_index), 1);
        cx.simulate_keystrokes("ctrl-p");
        assert_eq!(picker.read_with(cx, |picker, _| picker.selected_index), 0);
        assert!(!picker.read_with(cx, |picker, _| picker.show_preview));

        let preview = if cfg!(target_os = "macos") {
            "cmd-p"
        } else {
            "ctrl-shift-p"
        };
        cx.simulate_keystrokes(preview);
        assert!(picker.read_with(cx, |picker, _| picker.show_preview));
        assert_eq!(picker.read_with(cx, |picker, _| picker.selected_index), 0);
        cx.simulate_keystrokes(preview);
        assert!(!picker.read_with(cx, |picker, _| picker.show_preview));
    }
}
