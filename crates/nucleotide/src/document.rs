use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, Bounds, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, TextStyle, Window, div, px,
};
// Import helix's syntax highlighting system
use helix_view::{DocumentId, ViewId};
use nucleotide_events::run::ResolvedTask;
use nucleotide_types::scrollbar::SCROLLBAR_THICKNESS;
use nucleotide_ui::ThemedContext as UIThemedContext;
use nucleotide_ui::scrollbar::{Scrollbar, ScrollbarState};
use nucleotide_ui::theme_manager::HelixThemedContext;
use nucleotide_ui::{
    BreadcrumbSegment, Breadcrumbs, Button, ButtonSize, ButtonVariant, FileIcon, MarkdownStyle,
    PopupMenu, PopupMenuItem, Tooltipped, markdown_extended,
};
use nucleotide_workspace::{WorkspaceBackendHandle, WorkspaceIdentity};

mod diff_peek;
mod hover_card;
mod native_input;
mod outline;

use crate::{Core, Input, InputEvent};
use nucleotide_editor::{
    DiagnosticSeverityIconColors, EDITOR_MINIMUM_VIEWPORT_COLUMNS, EditorCursorReveal,
    EditorLayout, EditorPointerSelectionPhase, EditorSurfacePointerEvent, EditorViewLayoutSnapshot,
    EditorViewState, NativeEditorFramePaintParams, NativeEditorFramePalette,
    NativeEditorFramePrepareParams, NativeEditorFrameThemeStyles, NativeEditorPreparedFrame,
    NativeEditorView, ViewportScrollUpdate, diagnostic_scrollbar_markers,
    diagnostic_severity_by_line, log_pointer_selection_outcome, paint_native_editor_frame,
    prepare_native_editor_frame, run_gutter_extra_columns,
};

fn handle_editor_pointer_selection(
    core: &Entity<Core>,
    view_id: ViewId,
    editor_state: &EditorViewState,
    phase: EditorPointerSelectionPhase,
    event: EditorSurfacePointerEvent,
    cx: &mut App,
) -> bool {
    let outcome = core.update(cx, |core, cx| {
        let outcome = editor_state.handle_pointer_selection_for_view_outcome(
            &mut core.editor,
            view_id,
            phase,
            event,
        )?;

        if outcome.changed() {
            cx.notify();
        }

        Some(outcome)
    });

    if let Some(outcome) = outcome {
        let changed = outcome.changed();
        log_pointer_selection_outcome(outcome);
        changed
    } else {
        false
    }
}

fn focus_editor_view(core: &Entity<Core>, view_id: ViewId, cx: &mut App) {
    core.update(cx, |core, cx| {
        if core.editor.tree.try_get(view_id).is_none() {
            return;
        }

        if core.editor.tree.focus != view_id {
            core.editor.focus(view_id);
        }

        cx.emit(crate::Update::ViewFocused { view_id });
        cx.notify();
    });
}

/// A click elsewhere abandons a half-typed key sequence such as `space`, so
/// the next key is not read as its continuation and its key hints close.
fn cancel_pending_keys(core: &Entity<Core>, cx: &mut App) {
    core.update(cx, |core, cx| {
        let had_key_hints = core.editor.autoinfo.is_some();
        core.editor_input.cancel_pending_keys(&mut core.editor);
        if had_key_hints {
            cx.emit(crate::Update::Redraw);
        }
    });
}

/// A heading to scroll to once a linked Markdown file opens in this view.
struct PendingMarkdownAnchor {
    /// The document the link was clicked in, shown until the target opens.
    source_doc: DocumentId,
    path: PathBuf,
    anchor: String,
}

/// Follow a link clicked in this view's rendered Markdown.
fn open_markdown_link(
    view: &gpui::WeakEntity<DocumentView>,
    core: &Entity<Core>,
    view_id: ViewId,
    url: &str,
    cx: &mut App,
) {
    use crate::markdown_links::{MarkdownLinkTarget, resolve_markdown_link};

    // Read the path at click time so a renamed document resolves from its new home.
    let (source_doc, markdown_path) = {
        let core = core.read(cx);
        let Some(view) = core.editor.tree.try_get(view_id) else {
            return;
        };
        let path = core
            .editor
            .documents
            .get(&view.doc)
            .and_then(|doc| doc.path().map(Path::to_path_buf));
        (view.doc, path)
    };
    match resolve_markdown_link(url, markdown_path.as_deref()) {
        MarkdownLinkTarget::File { path, line, anchor } => {
            // The target opens in this view, which scrolls once it renders it.
            if let Some(anchor) = anchor.filter(|_| is_markdown_document_path(&path)) {
                let pending = PendingMarkdownAnchor {
                    source_doc,
                    path: path.clone(),
                    anchor,
                };
                let _ = view.update(cx, |view, cx| {
                    view.pending_markdown_anchor = Some(pending);
                    cx.notify();
                });
            }
            core.update(cx, |_core, cx| {
                cx.emit(crate::Update::Workspace(
                    crate::types::WorkspaceEvent::OpenFileRequested { path, line },
                ));
            });
        }
        MarkdownLinkTarget::External(url) => cx.open_url(&url),
        // The preview scrolls to headings it has; anything left names none.
        MarkdownLinkTarget::Fragment(fragment) => {
            nucleotide_logging::debug!(fragment = %fragment, "No heading for Markdown link");
        }
        MarkdownLinkTarget::Unsupported => {
            nucleotide_logging::warn!(url = %url, "Cannot open Markdown link");
        }
    }
}

fn report_markdown_link_hover(core: &Entity<Core>, uri: Option<&str>, cx: &mut App) {
    let uri = uri.map(str::to_owned);
    core.update(cx, |_core, cx| {
        cx.emit(crate::Update::Ui(
            crate::types::UiEvent::MarkdownLinkHovered { uri },
        ));
    });
}

fn request_file_picker(core: &Entity<Core>, cx: &mut App) {
    core.update(cx, |_core, cx| cx.emit(crate::Update::ShowFilePicker));
}

/// The dropdown open under one breadcrumb segment.
struct BreadcrumbMenu {
    segment: usize,
    menu: Entity<PopupMenu>,
    _dismiss: Subscription,
}

/// The entries of `dir`, folders first, each sorted by name.
fn directory_entries(dir: &Path) -> Vec<(PathBuf, bool)> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = read_dir
        .filter_map(Result::ok)
        .map(|entry| {
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            (entry.path(), is_dir)
        })
        .collect();
    entries.sort_by_cached_key(|(path, is_dir)| {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase());
        (!is_dir, name)
    });
    entries
}

fn should_show_empty_scratch_state(has_path: bool, text_len: usize) -> bool {
    !has_path && text_len == 0
}

fn run_gutter_task(core: &Entity<Core>, view_id: ViewId, task: ResolvedTask, cx: &mut App) {
    core.update(cx, |core, cx| {
        if core.editor.tree.try_get(view_id).is_none() {
            return;
        }

        if core.editor.tree.focus != view_id {
            core.editor.focus(view_id);
        }

        cx.emit(crate::Update::ViewFocused { view_id });
        cx.emit(crate::Update::RunTask(task));
        cx.notify();
    });
}

pub struct DocumentView {
    core: Entity<Core>,
    input: Option<Entity<Input>>,
    view_id: ViewId,
    style: TextStyle,
    focus: FocusHandle,
    // Active Helix split for painting; keyboard ownership is queried from `focus`.
    is_focused: bool,
    editor_state: EditorViewState,
    markdown_modes: BTreeMap<DocumentId, MarkdownDisplayMode>,
    markdown_scroll_handle: gpui::ScrollHandle,
    markdown_scrollbar_state: ScrollbarState,
    markdown_snapshot_cache: Option<MarkdownSnapshotCache>,
    runnable_tasks_cache: Option<RunnableTasksCache>,
    runnable_tasks_pending: Option<RunnableTasksPending>,
    native_input: native_input::NativeInput,
    diff_peek: Option<diff_peek::DiffPeek>,
    /// Primary cursor line when the panel last changed, so only cursor moves retarget it.
    diff_peek_cursor_line: Option<usize>,
    /// Whether this view last reported a hovered Markdown link, so it can clear
    /// the status bar when the preview it came from stops rendering.
    markdown_link_hovered: Rc<Cell<bool>>,
    /// Set by a link to a heading in another Markdown file until that file shows here.
    pending_markdown_anchor: Option<PendingMarkdownAnchor>,
    /// Handed to the preview, which scrolls to the heading and clears it.
    markdown_anchor_request: Rc<RefCell<Option<String>>>,
    hover: hover_card::HoverState,
    /// Window bounds of the pinned sticky scroll rows in the last frame, if any.
    sticky_scroll_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    breadcrumb_menu: Option<BreadcrumbMenu>,
}

impl DocumentView {
    pub fn new(
        core: Entity<Core>,
        input: Option<Entity<Input>>,
        view_id: ViewId,
        style: TextStyle,
        focus: &FocusHandle,
        is_focused: bool,
    ) -> Self {
        // Create viewport with placeholder document metrics (updated during render/paint).
        let line_height = px(20.0); // Default, will be updated
        let editor_state = EditorViewState::new(line_height, px(8.0));
        let markdown_scroll_handle = gpui::ScrollHandle::new();
        let markdown_scrollbar_state = ScrollbarState::new(markdown_scroll_handle.clone());

        Self {
            core,
            input,
            view_id,
            style,
            focus: focus.clone(),
            is_focused,
            editor_state,
            markdown_modes: BTreeMap::new(),
            markdown_scroll_handle,
            markdown_scrollbar_state,
            markdown_snapshot_cache: None,
            runnable_tasks_cache: None,
            runnable_tasks_pending: None,
            native_input: native_input::NativeInput::default(),
            diff_peek: None,
            diff_peek_cursor_line: None,
            markdown_link_hovered: Rc::default(),
            pending_markdown_anchor: None,
            markdown_anchor_request: Rc::default(),
            hover: Default::default(),
            sticky_scroll_bounds: Rc::default(),
            breadcrumb_menu: None,
        }
    }

    /// `:peek-diff-change`: toggles the panel for the change under the primary cursor.
    pub fn toggle_diff_peek_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.cursor_line(cx) else {
            return;
        };
        if !self.toggle_diff_peek(line, cx) {
            self.core.update(cx, |core, cx| {
                core.editor.set_error("There is no change under the cursor");
                cx.notify();
            });
        }
    }

    /// Opens the inline diff panel for the change marked on `line`, or closes it when
    /// that change is already open. Returns false when `line` has no change.
    fn toggle_diff_peek(&mut self, line: usize, cx: &mut Context<Self>) -> bool {
        let peek = {
            let core = self.core.read(cx);
            core.editor
                .tree
                .try_get(self.view_id)
                .and_then(|view| core.editor.documents.get(&view.doc))
                .and_then(|doc| diff_peek::DiffPeek::at_line(doc, line))
        };
        let Some(peek) = peek else {
            return false;
        };
        let peek = (self.diff_peek.as_ref() != Some(&peek)).then_some(peek);
        self.set_diff_peek(peek, cx);
        true
    }

    fn cursor_line(&self, cx: &App) -> Option<usize> {
        let core = self.core.read(cx);
        let view = core.editor.tree.try_get(self.view_id)?;
        let doc = core.editor.documents.get(&view.doc)?;
        Some(
            doc.selection(self.view_id)
                .primary()
                .cursor_line(doc.text().slice(..)),
        )
    }

    fn set_diff_peek(&mut self, peek: Option<diff_peek::DiffPeek>, cx: &mut Context<Self>) {
        self.diff_peek_cursor_line = peek.as_ref().and(self.cursor_line(cx));
        let view_id = self.view_id;
        let reservation = peek.as_ref().map(diff_peek::DiffPeek::reservation);
        self.core.update(cx, |core, cx| {
            if core.editor.tree.try_get(view_id).is_some() {
                core.editor.tree.get_mut(view_id).reserved_rows = reservation;
                cx.notify();
            }
        });
        self.diff_peek = peek;
        cx.notify();
    }

    /// Keeps the open panel in step with the editor: it closes once its document is
    /// edited or replaced in this view, and moves to another change when the cursor
    /// does, such as with `]g` / `[g`.
    fn sync_diff_peek(&mut self, cx: &mut Context<Self>) {
        let Some(peek) = &self.diff_peek else {
            return;
        };
        let cursor_line = self.cursor_line(cx);
        let next = {
            let core = self.core.read(cx);
            let doc = core
                .editor
                .tree
                .try_get(self.view_id)
                .and_then(|view| core.editor.documents.get(&view.doc))
                .filter(|doc| peek.is_current_for(doc));
            match (doc, cursor_line) {
                (None, _) => Some(None),
                (Some(doc), Some(line)) if self.diff_peek_cursor_line != Some(line) => {
                    diff_peek::DiffPeek::at_line(doc, line)
                        .filter(|next| next.hunk_index != peek.hunk_index)
                        .map(Some)
                }
                _ => None,
            }
        };
        self.diff_peek_cursor_line = cursor_line;
        if let Some(next) = next {
            self.set_diff_peek(next, cx);
        }
    }

    fn close_diff_peek(&mut self, cx: &mut Context<Self>) {
        self.set_diff_peek(None, cx);
    }

    fn show_previous_diff_change(&mut self, cx: &mut Context<Self>) {
        self.step_diff_peek(false, cx);
    }

    fn show_next_diff_change(&mut self, cx: &mut Context<Self>) {
        self.step_diff_peek(true, cx);
    }

    /// Moves the panel and the cursor to the neighbouring change, like `]g` / `[g`.
    fn step_diff_peek(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(current) = &self.diff_peek else {
            return;
        };
        let index = if forward {
            current.hunk_index + 1
        } else {
            let Some(index) = current.hunk_index.checked_sub(1) else {
                return;
            };
            index
        };
        let (doc_id, view_id) = (current.doc_id, self.view_id);
        let peek = self.core.update(cx, |core, _cx| {
            let doc = core.editor.documents.get_mut(&doc_id)?;
            let peek = diff_peek::DiffPeek::for_hunk(doc, index)?;
            let cursor = doc.text().line_to_char(peek.after.start);
            doc.set_selection(view_id, helix_core::Selection::point(cursor));
            Some(peek)
        });
        if let Some(peek) = peek {
            self.set_diff_peek(Some(peek), cx);
            self.request_cursor_reveal();
        }
    }

    fn revert_diff_peek(&mut self, cx: &mut Context<Self>) {
        let Some(peek) = self.diff_peek.take() else {
            return;
        };
        let view_id = self.view_id;
        self.core.update(cx, |core, cx| {
            if core.editor.tree.try_get(view_id).is_none() {
                return;
            }
            if core.editor.tree.focus != view_id {
                core.editor.focus(view_id);
            }
            let view = core.editor.tree.get_mut(view_id);
            view.reserved_rows = None;
            let Some(doc) = core.editor.documents.get_mut(&peek.doc_id) else {
                return;
            };
            let Some(transaction) = peek.revert_transaction(doc) else {
                core.editor
                    .set_error("The change moved; reopen it from the gutter");
                return;
            };
            doc.apply(&transaction, view_id);
            doc.append_changes_to_history(view);
            core.editor.set_status("Reset 1 change");
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                core.reconcile_vcs_after_diff_reset(cx, &handle);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn copy_diff_peek_original(&mut self, cx: &mut Context<Self>) {
        if let Some(peek) = &self.diff_peek {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(peek.original_text()));
        }
    }

    /// GPUI owns keyboard focus; entering a surface activates that Helix split.
    pub fn observe_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_focus(&self.focus, window, |view, _window, cx| {
            if view.core.read(cx).editor.tree.focus != view.view_id
                || (view.core.read(cx).editor.is_hosted()
                    && view.core.read(cx).editor.hosted_active_slot() != Some(view.view_id))
            {
                focus_editor_view(&view.core, view.view_id, cx);
            }
            cx.notify();
        })
        .detach();
        cx.on_blur(&self.focus, window, |view, _window, cx| {
            cancel_pending_keys(&view.core, cx);
            view.cancel_native_composition(cx);
            view.dismiss_hover_card(cx);
            view.editor_state.clear_pointer_selection();
            cx.notify();
        })
        .detach();
        cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.cancel_native_composition(cx);
                view.dismiss_hover_card(cx);
                view.editor_state.clear_pointer_selection();
            }
        })
        .detach();
    }

    pub fn set_focused(&mut self, is_focused: bool) -> bool {
        let changed = self.is_focused != is_focused;
        self.is_focused = is_focused;
        changed
    }

    pub fn update_text_style(&mut self, style: TextStyle) -> bool {
        if self.style == style {
            return false;
        }

        let metrics_changed = text_style_metrics_changed(&self.style, &style);
        let shape_changed = text_style_shape_changed(&self.style, &style);

        if metrics_changed {
            self.editor_state.update_line_height_from_text_style(&style);
        }

        self.style = style;

        if shape_changed {
            self.editor_state.clear_shaped_lines_cache();
        }

        true
    }

    pub fn clear_shaped_lines_cache(&self) {
        self.editor_state.clear_shaped_lines_cache();
    }

    pub fn invalidate_document_lines(
        &self,
        document_id: DocumentId,
        old_lines: std::ops::Range<usize>,
        new_lines: std::ops::Range<usize>,
    ) {
        self.editor_state
            .invalidate_document_lines(document_id, old_lines, new_lines);
    }

    pub fn invalidate_document_annotations(&self, document_id: DocumentId) {
        self.editor_state
            .invalidate_document_annotations(document_id);
    }

    pub fn request_cursor_reveal(&self) {
        self.editor_state
            .request_cursor_reveal(EditorCursorReveal::Scrolloff);
    }

    pub fn request_cursor_center(&self) {
        self.editor_state
            .request_cursor_reveal(EditorCursorReveal::Center);
    }

    pub fn clear_cursor_reveal_request(&self) {
        self.editor_state.clear_cursor_reveal_request();
    }

    pub fn apply_viewport_scroll(
        &self,
        request: nucleotide_editor::EditorViewportScrollRequest,
    ) -> ViewportScrollUpdate {
        self.editor_state.apply_viewport_scroll(request)
    }

    pub fn visible_visual_rows(&self) -> usize {
        self.editor_state.visible_visual_rows()
    }

    pub fn top_visual_row(&self) -> usize {
        self.editor_state.top_visual_row()
    }

    pub fn content_visual_rows(&self) -> usize {
        self.editor_state.content_visual_rows()
    }

    pub fn layout_snapshot(&self) -> EditorViewLayoutSnapshot {
        self.editor_state.layout_snapshot()
    }

    fn markdown_mode_for(&self, doc_id: DocumentId) -> MarkdownDisplayMode {
        self.markdown_modes
            .get(&doc_id)
            .copied()
            .unwrap_or_default()
    }

    fn set_markdown_mode(&mut self, doc_id: DocumentId, mode: MarkdownDisplayMode) -> bool {
        let current = self.markdown_mode_for(doc_id);
        if current == mode {
            return false;
        }

        if mode == MarkdownDisplayMode::default() {
            self.markdown_modes.remove(&doc_id);
            self.markdown_snapshot_cache = None;
        } else {
            self.markdown_modes.insert(doc_id, mode);
        }

        true
    }

    /// Once a linked file shows in this view, preview it and scroll to its heading.
    fn apply_pending_markdown_anchor(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_markdown_anchor.as_ref() else {
            return;
        };
        let (doc_id, path) = {
            let core = self.core.read(cx);
            let Some(view) = core.editor.tree.try_get(self.view_id) else {
                return;
            };
            let path = core
                .editor
                .documents
                .get(&view.doc)
                .and_then(|doc| doc.path().map(Path::to_path_buf));
            (view.doc, path)
        };
        if path.is_some_and(|path| same_file(&path, &pending.path)) {
            let anchor = self.pending_markdown_anchor.take().map(|p| p.anchor);
            self.set_markdown_mode(doc_id, MarkdownDisplayMode::Rendered);
            *self.markdown_anchor_request.borrow_mut() = anchor;
        } else if doc_id != pending.source_doc {
            // Something else opened here instead, such as when the target was missing.
            self.pending_markdown_anchor = None;
        }
    }

    fn markdown_document_snapshot(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<MarkdownDocumentSnapshot> {
        let (doc_id, version, source) = {
            let core = self.core.read(cx);
            let view = core.editor.tree.try_get(self.view_id)?;
            let doc = core.editor.documents.get(&view.doc)?;
            if !doc.path().is_some_and(is_markdown_document_path) {
                self.markdown_snapshot_cache = None;
                return None;
            }

            if let Some(cache) = self.markdown_snapshot_cache.as_ref()
                && cache.doc_id == view.doc
                && cache.version == doc.version()
            {
                return Some(cache.snapshot.clone());
            }

            (
                view.doc,
                doc.version(),
                SharedString::from(String::from(doc.text().slice(..))),
            )
        };

        let snapshot = MarkdownDocumentSnapshot { doc_id, source };
        self.markdown_snapshot_cache = Some(MarkdownSnapshotCache {
            doc_id,
            version,
            snapshot: snapshot.clone(),
        });

        Some(snapshot)
    }

    /// Gutter run buttons for the document, discovered in the background.
    ///
    /// Until discovery for the current version finishes, this returns the tasks found for an
    /// earlier version of the same document, so typing never waits on a rescan.
    fn runnable_tasks_by_line(&mut self, cx: &mut Context<Self>) -> RunnableTasksByLine {
        let Some(snapshot) = runnable_document_snapshot(&self.core, self.view_id, cx) else {
            self.runnable_tasks_cache = None;
            self.runnable_tasks_pending = None;
            return RunnableTasksByLine::default();
        };

        if let Some(cache) = self
            .runnable_tasks_cache
            .as_ref()
            .filter(|cache| cache.matches_snapshot(&snapshot))
        {
            return cache.tasks_by_line.clone();
        }

        let cached_tasks =
            cached_runnable_tasks_for_document(self.runnable_tasks_cache.as_ref(), &snapshot);
        if self
            .runnable_tasks_pending
            .as_ref()
            .is_some_and(|pending| pending.matches_snapshot(&snapshot))
        {
            return cached_tasks;
        }

        let (text, workspace_backend) = {
            let core = self.core.read(cx);
            let Some(doc) = core.editor.documents.get(&snapshot.doc_id) else {
                self.runnable_tasks_cache = None;
                self.runnable_tasks_pending = None;
                return RunnableTasksByLine::default();
            };
            // Cloning a rope is O(1); the text is flattened off the UI thread.
            (doc.text().clone(), core.workspace_backend.clone())
        };
        let remote_runtime = if matches!(workspace_backend.identity(), WorkspaceIdentity::Remote(_))
        {
            let Ok(runtime_handle) = tokio::runtime::Handle::try_current() else {
                self.runnable_tasks_cache = None;
                self.runnable_tasks_pending = None;
                return RunnableTasksByLine::default();
            };
            Some(runtime_handle)
        } else {
            None
        };

        // Rescan after edits only once typing pauses; the first scan of a document runs now.
        let debounce = self
            .runnable_tasks_cache
            .as_ref()
            .is_some_and(|cache| cache.matches_document(&snapshot));
        self.runnable_tasks_pending = Some(RunnableTasksPending {
            doc_id: snapshot.doc_id,
            version: snapshot.version,
            path: snapshot.path.clone(),
        });

        cx.spawn(async move |this, cx| {
            let still_pending = |this: &gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                this.upgrade().is_some_and(|this| {
                    this.read_with(cx, |view, _| {
                        view.runnable_tasks_pending
                            .as_ref()
                            .is_some_and(|pending| pending.matches_snapshot(&snapshot))
                    })
                })
            };
            if debounce {
                cx.background_executor()
                    .timer(RUNNABLE_DISCOVERY_DEBOUNCE)
                    .await;
                if !still_pending(&this, cx) {
                    return;
                }
            }

            let path = snapshot.path.clone();
            let document = cx
                .background_executor()
                .spawn(async move {
                    crate::runnables::RunnableDocument {
                        path,
                        text: String::from(text.slice(..)),
                        cursor_line: 0,
                        project_root: None,
                    }
                })
                .await;
            let tasks_by_line = if let Some(runtime_handle) = remote_runtime {
                match runtime_handle
                    .spawn(remote_runnable_tasks_by_line_from_backend(
                        workspace_backend,
                        document,
                    ))
                    .await
                {
                    Ok(tasks) => tasks,
                    Err(error) => {
                        nucleotide_logging::warn!(
                            error = %error,
                            "Remote gutter runnable discovery task failed"
                        );
                        BTreeMap::new()
                    }
                }
            } else {
                // Cargo root lookup stats parent directories, so keep it off the UI thread too.
                cx.background_executor()
                    .spawn(async move {
                        runnable_tasks_by_line_from_tasks(
                            crate::runnables::discover_local_rust_runnables(&document),
                        )
                    })
                    .await
            };

            if let Some(this) = this.upgrade() {
                this.update(cx, |view, cx| {
                    if view
                        .runnable_tasks_pending
                        .as_ref()
                        .is_some_and(|pending| pending.matches_snapshot(&snapshot))
                    {
                        view.runnable_tasks_cache = Some(RunnableTasksCache {
                            doc_id: snapshot.doc_id,
                            version: snapshot.version,
                            path: snapshot.path,
                            tasks_by_line: Rc::new(tasks_by_line),
                        });
                        view.runnable_tasks_pending = None;
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        cached_tasks
    }
}

/// Whether a gutter plan is the line-number column: digits, padded to its width.
fn is_line_number_text(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit())
}

/// An element placed over the editor at window bounds, computed while painting a frame.
type FrameOverlay = Option<(Bounds<Pixels>, gpui::AnyElement)>;

impl DocumentView {
    /// Moves the cursor to the first non-blank character of `line` and reveals it.
    fn jump_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let view_id = self.view_id;
        self.core.update(cx, |core, cx| {
            let Some(doc_id) = core.editor.tree.try_get(view_id).map(|view| view.doc) else {
                return;
            };
            if core.editor.tree.focus != view_id {
                core.editor.focus(view_id);
            }
            let Some(doc) = core.editor.documents.get_mut(&doc_id) else {
                return;
            };
            let text = doc.text().slice(..);
            let line = line.min(text.len_lines().saturating_sub(1));
            let indent = text
                .line(line)
                .chars()
                .take_while(|ch| ch.is_whitespace() && *ch != '\n')
                .count();
            let cursor = text.line_to_char(line) + indent;
            doc.set_selection(view_id, helix_core::Selection::point(cursor));
            cx.emit(crate::Update::ViewFocused { view_id });
            cx.notify();
        });
        self.request_cursor_reveal();
        cx.notify();
    }

    /// The path from the project root to the file, then the scopes around the cursor.
    fn render_breadcrumbs(&self, cx: &mut Context<Self>) -> Option<Breadcrumbs> {
        let (path, project_directory, scopes) = {
            let core = self.core.read(cx);
            let view = core.editor.tree.try_get(self.view_id)?;
            let doc = core.editor.documents.get(&view.doc)?;
            if core.editor.is_hosted_auxiliary(doc.id()) {
                return None;
            }
            let text = doc.text().slice(..);
            let cursor_line = doc.selection(self.view_id).primary().cursor_line(text);
            let scopes = doc
                .syntax()
                .map(|syntax| outline::enclosing_scopes(syntax, text, cursor_line))
                .unwrap_or_default();
            (
                doc.path().map(Path::to_path_buf),
                core.project_directory.clone(),
                scopes,
            )
        };

        let theme = cx.theme();
        let icon_color = theme.tokens.editor.text_secondary;
        let mut segments = Vec::new();
        if let Some(path) = &path {
            let relative = project_directory
                .as_deref()
                .and_then(|root| path.strip_prefix(root).ok())
                .unwrap_or(path);
            let names: Vec<_> = relative
                .components()
                .filter_map(|component| match component {
                    std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            let file_index = names.len().saturating_sub(1);
            // Each segment names an ancestor of the file, the file itself last.
            let mut segment_paths: Vec<_> = path.ancestors().take(names.len()).collect();
            segment_paths.reverse();
            for (index, (name, segment_path)) in names.into_iter().zip(segment_paths).enumerate() {
                let icon = if index == file_index {
                    FileIcon::from_extension(path.extension().and_then(|ext| ext.to_str()))
                } else {
                    FileIcon::directory(false)
                };
                let mut segment =
                    BreadcrumbSegment::new(name).icon(icon.size(14.0).text_color(icon_color));
                if let Some(dir) = segment_path.parent() {
                    let view = cx.entity().downgrade();
                    let dir = dir.to_path_buf();
                    let current = segment_path.to_path_buf();
                    segment = segment.on_click(move |_event, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            if !view.close_breadcrumb_menu(index, window, cx) {
                                let menu =
                                    view.directory_menu(index, &dir, Some(&current), window, cx);
                                view.show_breadcrumb_menu(index, menu, window, cx);
                            }
                        });
                    });
                }
                segments.push(segment);
            }
        } else {
            segments.push(
                BreadcrumbSegment::new("[scratch]")
                    .icon(FileIcon::scratch().size(14.0).text_color(icon_color)),
            );
        }

        for (depth, scope) in scopes.into_iter().enumerate() {
            let index = segments.len();
            let view = cx.entity().downgrade();
            segments.push(
                BreadcrumbSegment::new(scope.label)
                    .icon(Self::scope_icon(scope.kind, cx))
                    .on_click(move |_event, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            if !view.close_breadcrumb_menu(index, window, cx)
                                && let Some(menu) = view.scope_menu(depth, window, cx)
                            {
                                view.show_breadcrumb_menu(index, menu, window, cx);
                            }
                        });
                    }),
            );
        }

        let open = self.breadcrumb_menu.as_ref();
        let segments = segments.into_iter().enumerate().map(|(index, segment)| {
            match open.filter(|open| open.segment == index) {
                Some(open) => segment.dropdown(open.menu.clone()),
                None => segment,
            }
        });

        Some(
            Breadcrumbs::new(SharedString::from(format!(
                "breadcrumbs-{:?}",
                self.view_id
            )))
            .segments(segments),
        )
    }

    fn scope_icon(kind: outline::ScopeKind, cx: &App) -> nucleotide_ui::Icon {
        let kind = kind.icon_kind();
        nucleotide_ui::create_completion_icon(
            &kind,
            nucleotide_ui::CompletionIconConfig::new(14.0)
                .with_color(nucleotide_ui::get_completion_icon_color(&kind, cx.theme())),
        )
    }

    /// Closes the dropdown when it is open under `segment`, so a second click
    /// on a segment closes it. Returns whether it did.
    fn close_breadcrumb_menu(
        &mut self,
        segment: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .breadcrumb_menu
            .as_ref()
            .is_none_or(|open| open.segment != segment)
        {
            return false;
        }
        self.breadcrumb_menu = None;
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    fn show_breadcrumb_menu(
        &mut self,
        segment: usize,
        menu: Entity<PopupMenu>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A menu replaced by another still sends its dismissal afterwards.
        let dismiss = cx.subscribe(&menu, |view, menu, _: &DismissEvent, cx| {
            if view
                .breadcrumb_menu
                .as_ref()
                .is_some_and(|open| open.menu == menu)
            {
                view.breadcrumb_menu = None;
                cx.notify();
            }
        });
        menu.read(cx).focus_handle(cx).focus(window, cx);
        self.breadcrumb_menu = Some(BreadcrumbMenu {
            segment,
            menu,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    /// The entries of `dir`: choosing a file opens it, and choosing a folder
    /// lists that folder in its place.
    fn directory_menu(
        &self,
        segment: usize,
        dir: &Path,
        current: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PopupMenu> {
        let icon_color = cx.theme().tokens.editor.text_secondary;
        let entries = directory_entries(dir);
        let items: Vec<_> = entries
            .into_iter()
            .map(|(path, is_dir)| {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let icon = if is_dir {
                    FileIcon::directory(false)
                } else {
                    FileIcon::from_extension(path.extension().and_then(|ext| ext.to_str()))
                };
                let item = PopupMenuItem::new(name)
                    .checked(current == Some(path.as_path()))
                    .icon(move |_| {
                        icon.clone()
                            .size(14.0)
                            .text_color(icon_color)
                            .into_any_element()
                    });
                if is_dir {
                    let view = cx.entity().downgrade();
                    item.on_select(move |window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            let menu = view.directory_menu(segment, &path, None, window, cx);
                            view.show_breadcrumb_menu(segment, menu, window, cx);
                        });
                    })
                } else {
                    let core = self.core.clone();
                    item.on_select(move |_window, cx| {
                        core.update(cx, |_, cx| cx.emit(crate::Update::OpenFile(path.clone())));
                    })
                }
            })
            .collect();
        self.breadcrumb_popup_menu(items, window, cx)
    }

    /// The scopes beside the `depth`th scope around the cursor; choosing one
    /// moves the cursor to its header.
    fn scope_menu(
        &self,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PopupMenu>> {
        let (current_line, siblings) = {
            let core = self.core.read(cx);
            let view = core.editor.tree.try_get(self.view_id)?;
            let doc = core.editor.documents.get(&view.doc)?;
            let syntax = doc.syntax()?;
            let text = doc.text().slice(..);
            let cursor_line = doc.selection(self.view_id).primary().cursor_line(text);
            let current = outline::enclosing_scopes(syntax, text, cursor_line)
                .get(depth)?
                .start_line;
            let siblings = outline::sibling_scopes(syntax, text, cursor_line, depth);
            (current, siblings)
        };
        let items: Vec<_> = siblings
            .into_iter()
            .map(|scope| {
                let view = cx.entity().downgrade();
                let focus = self.focus.clone();
                let line = scope.start_line;
                let kind = scope.kind;
                PopupMenuItem::new(scope.label)
                    .checked(line == current_line)
                    .icon(move |cx| Self::scope_icon(kind, cx).into_any_element())
                    .on_select(move |window, cx| {
                        window.focus(&focus, cx);
                        let _ = view.update(cx, |view, cx| view.jump_to_line(line, cx));
                    })
            })
            .collect();
        Some(self.breadcrumb_popup_menu(items, window, cx))
    }

    fn breadcrumb_popup_menu(
        &self,
        items: Vec<PopupMenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PopupMenu> {
        let focus = self.focus.clone();
        PopupMenu::build(window, cx, move |menu, _, _| {
            let scrollable = items.len() > 20;
            items
                .into_iter()
                .fold(menu.action_context(focus), PopupMenu::item)
                .scrollable(scrollable)
        })
    }

    /// Pins the header lines of the scopes around the first visible line above
    /// the text, each a button that moves the cursor to its header.
    fn sticky_scroll_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(
        &Option<NativeEditorPreparedFrame>,
        &EditorLayout,
        &mut Window,
        &mut App,
    ) -> FrameOverlay
    + 'static {
        let core = self.core.clone();
        let view_id = self.view_id;
        let view = cx.entity().downgrade();
        let focus = self.focus.clone();
        let font = self.style.font();
        let font_size = self.style.font_size.to_pixels(px(16.0));
        let text_style = self.style.clone();
        let is_focused = self.is_focused;
        let tokens = cx.theme().tokens;
        let ui_tokens = cx.ui_theme().tokens;
        let sticky_bounds = self.sticky_scroll_bounds.clone();

        move |prepared, layout, _window, cx| {
            sticky_bounds.set(None);
            let prepared = prepared.as_ref()?;
            let max_rows = outline::MAX_STICKY_ROWS.min(layout.rows / 3);
            let theme = cx.global::<crate::ThemeManager>().helix_theme().clone();
            let (rows, horizontal_offset) = {
                let core = core.read(cx);
                let view = core.editor.tree.try_get(view_id)?;
                let doc = core.editor.documents.get(&view.doc)?;
                let syntax = doc.syntax()?;
                let text = doc.text().slice(..);
                let offset = doc.view_offset(view_id);
                let top_line = text.char_to_line(offset.anchor.min(text.len_chars()));
                let scopes = outline::sticky_scopes(top_line, max_rows, |line| {
                    outline::enclosing_scopes(syntax, text, line)
                });
                // The editor's own gutter plan for the pinned lines, so their numbers
                // match its column, numbering mode and theme styles.
                let positions: Vec<_> = scopes
                    .iter()
                    .enumerate()
                    .map(|(row, scope)| nucleotide_editor::GutterLinePosition {
                        first_visual_line: true,
                        doc_line: scope.start_line,
                        visual_line: row as u16,
                    })
                    .collect();
                let mut line_numbers: Vec<_> = nucleotide_editor::build_gutter_line_plans(
                    nucleotide_editor::GutterLinePlanParams {
                        layout,
                        origin: gpui::point(px(2.0), px(0.0)),
                        positions: &positions,
                        editor: &core.editor,
                        document: doc,
                        view,
                        theme: &theme,
                        is_focused,
                    },
                )
                .into_iter()
                .filter(|plan| {
                    plan.kind == nucleotide_editor::GutterLineKind::Text
                        && is_line_number_text(&plan.text)
                })
                .map(|plan| {
                    let run = nucleotide_editor::gutter_line_plan_run(&plan, &text_style);
                    (
                        plan.doc_line,
                        plan.origin.x,
                        SharedString::from(plan.text),
                        run,
                    )
                })
                .collect();
                let loader = core.editor.syn_loader.load();
                let rows: Vec<_> = scopes
                    .into_iter()
                    .map(|scope| {
                        let (line_text, runs) = nucleotide_editor::syntax_highlighted_line(
                            doc,
                            &theme,
                            &loader,
                            scope.start_line,
                            tokens.editor.text_primary,
                            &font,
                            tokens.editor.background,
                        );
                        let line_number = line_numbers
                            .iter()
                            .position(|(line, ..)| *line == scope.start_line)
                            .map(|index| line_numbers.swap_remove(index));
                        (scope.start_line, line_text.display, runs, line_number)
                    })
                    .collect();
                (rows, offset.horizontal_offset)
            };
            if rows.is_empty() {
                return None;
            }

            let bounds = prepared.bounds();
            let gutter_width = prepared.text_bounds(layout).origin.x - bounds.origin.x;
            let line_height = layout.line_height;
            let overlay_bounds = Bounds::new(
                bounds.origin,
                gpui::size(
                    (bounds.size.width - SCROLLBAR_THICKNESS).max(px(0.0)),
                    line_height * rows.len() as f32,
                ),
            );
            sticky_bounds.set(Some(overlay_bounds));
            let scroll_x = layout.cell_width * horizontal_offset as f32;
            // Inset by its blur and dropped by as much, the shadow falls only below the rows.
            let elevation = ui_tokens.chrome.shadow_md;
            let shadow = gpui::BoxShadow {
                color: elevation.color,
                offset: gpui::point(px(0.0), elevation.blur_radius),
                blur_radius: elevation.blur_radius,
                spread_radius: -elevation.blur_radius,
                inset: false,
            };
            let element =
                div()
                    .id(SharedString::from(format!("sticky-scroll-{view_id:?}")))
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(tokens.editor.background)
                    .shadow(vec![shadow])
                    .text_size(font_size)
                    .line_height(line_height)
                    .children(rows.into_iter().map(|(line, text, runs, line_number)| {
                        let view = view.clone();
                        let focus = focus.clone();
                        div()
                            .id(gpui::ElementId::NamedInteger(
                                "sticky-scroll-row".into(),
                                line as u64,
                            ))
                            .flex()
                            .flex_row()
                            .flex_none()
                            .w_full()
                            .h(line_height)
                            .cursor_pointer()
                            .hover(|style| style.bg(ui_tokens.chrome.surface_hover))
                            .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                                cx.stop_propagation();
                                window.focus(&focus, cx);
                                let _ = view.update(cx, |view, cx| view.jump_to_line(line, cx));
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .relative()
                                    .w(gutter_width)
                                    .h_full()
                                    .children(line_number.map(|(_, x, number, run)| {
                                        div().absolute().left(x).whitespace_nowrap().child(
                                            gpui::StyledText::new(number).with_runs(vec![run]),
                                        )
                                    })),
                            )
                            .child(
                                div().flex_1().min_w(px(0.0)).overflow_hidden().child(
                                    div()
                                        .ml(-scroll_x)
                                        .whitespace_nowrap()
                                        .child(gpui::StyledText::new(text).with_runs(runs)),
                                ),
                            )
                    }))
                    .into_any_element();
            Some((overlay_bounds, element))
        }
    }
}

fn text_style_metrics_changed(previous: &TextStyle, next: &TextStyle) -> bool {
    previous.font_size != next.font_size || previous.line_height != next.line_height
}

fn text_style_shape_changed(previous: &TextStyle, next: &TextStyle) -> bool {
    previous.font_family != next.font_family
        || previous.font_features != next.font_features
        || previous.font_fallbacks != next.font_fallbacks
        || previous.font_size != next.font_size
        || previous.font_weight != next.font_weight
        || previous.font_style != next.font_style
}

#[derive(Clone)]
struct RunnableDocumentSnapshot {
    doc_id: DocumentId,
    version: i32,
    path: PathBuf,
}

struct RunnableTasksCache {
    doc_id: DocumentId,
    version: i32,
    path: PathBuf,
    tasks_by_line: RunnableTasksByLine,
}

impl RunnableTasksCache {
    fn matches_snapshot(&self, snapshot: &RunnableDocumentSnapshot) -> bool {
        self.matches_document(snapshot) && self.version == snapshot.version
    }

    fn matches_document(&self, snapshot: &RunnableDocumentSnapshot) -> bool {
        self.doc_id == snapshot.doc_id && self.path == snapshot.path
    }
}

struct RunnableTasksPending {
    doc_id: DocumentId,
    version: i32,
    path: PathBuf,
}

impl RunnableTasksPending {
    fn matches_snapshot(&self, snapshot: &RunnableDocumentSnapshot) -> bool {
        self.doc_id == snapshot.doc_id
            && self.version == snapshot.version
            && self.path == snapshot.path
    }
}

/// Run tasks keyed by line, shared between renders without copying.
type RunnableTasksByLine = Rc<BTreeMap<usize, ResolvedTask>>;

/// How long typing must pause before an edited document is rescanned for run buttons.
const RUNNABLE_DISCOVERY_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

fn cached_runnable_tasks_for_document(
    cache: Option<&RunnableTasksCache>,
    snapshot: &RunnableDocumentSnapshot,
) -> RunnableTasksByLine {
    cache
        .filter(|cache| cache.matches_document(snapshot))
        .map(|cache| cache.tasks_by_line.clone())
        .unwrap_or_default()
}

fn runnable_tasks_by_line_from_tasks(
    tasks: impl IntoIterator<Item = ResolvedTask>,
) -> BTreeMap<usize, ResolvedTask> {
    tasks
        .into_iter()
        .filter(|task| !crate::runnables::is_file_tests_runnable(task))
        .filter_map(|task| {
            let source = task.source()?;
            Some((source.line, task))
        })
        .collect()
}

async fn remote_runnable_tasks_by_line_from_backend(
    workspace_backend: WorkspaceBackendHandle,
    document: crate::runnables::RunnableDocument,
) -> BTreeMap<usize, ResolvedTask> {
    let tasks = workspace_backend
        .find_ancestor_file(&document.path, "Cargo.toml", 64)
        .await
        .ok()
        .flatten()
        .and_then(|manifest| manifest.parent().map(Path::to_path_buf))
        .map(|cargo_root| {
            crate::runnables::discover_rust_runnables_with_cargo_root(&document, cargo_root)
        })
        .unwrap_or_default();

    runnable_tasks_by_line_from_tasks(tasks)
}

impl EventEmitter<DismissEvent> for DocumentView {}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reset_native_input_if_needed(window, cx);
        self.sync_diff_peek(cx);
        self.sync_hover_card(cx);
        let runnable_tasks_by_line = self.runnable_tasks_by_line(cx);
        let layout_snapshot = self.editor_state.layout_snapshot();
        let desired_gutter_extra_columns = if runnable_tasks_by_line.is_empty() {
            0
        } else {
            run_gutter_extra_columns(layout_snapshot.line_height, layout_snapshot.cell_width)
        };
        self.editor_state
            .set_gutter_extra_columns(desired_gutter_extra_columns);
        self.editor_state
            .set_gutter_run_button_lines(runnable_tasks_by_line.keys().copied());

        self.apply_pending_markdown_anchor(cx);
        let markdown_document = markdown_document_info(&self.core, self.view_id, cx);
        let markdown_mode = markdown_document
            .as_ref()
            .map(|snapshot| self.markdown_mode_for(snapshot.doc_id))
            .unwrap_or_default();
        let show_rendered_markdown =
            matches!(markdown_mode, MarkdownDisplayMode::Rendered) && markdown_document.is_some();
        let show_empty_scratch_state = {
            let core = self.core.read(cx);
            core.editor
                .tree
                .try_get(self.view_id)
                .and_then(|view| core.editor.documents.get(&view.doc))
                .is_some_and(|doc| {
                    !core.editor.is_hosted_auxiliary(doc.id())
                        && should_show_empty_scratch_state(
                            doc.path().is_some(),
                            doc.text().len_chars(),
                        )
                })
        };

        let (show_breadcrumbs, sticky_scroll) = {
            let config = &self.core.read(cx).config.gui.editor;
            (config.breadcrumbs, config.sticky_scroll)
        };

        let editor_content = {
            let core = self.core.clone();
            let view_id = self.view_id;
            let style = self.style.clone();
            let paint_style = style.clone();
            let focus = self.focus.clone();
            let paint_focus = focus.clone();
            let input_view = cx.entity();
            let input_bounds = self.native_input.bounds.clone();
            let prepare_input_bounds = input_bounds.clone();
            let marked_ranges = self.native_input.marked_ranges();
            let is_focused = self.is_focused;
            let input = self.input.clone();
            let scrollbar_style = nucleotide_ui::scrollbar::scrollbar_style(cx);
            let scrollbar_tokens = cx.ui_theme().tokens;
            let scrollbar_thumb_color =
                if scrollbar_style == nucleotide_types::scrollbar::ScrollbarStyle::Windows {
                    scrollbar_tokens.chrome.text_on_chrome
                } else {
                    scrollbar_tokens.editor.focus_ring
                };
            let tokens = cx.theme().tokens;
            let diagnostic_colors = DiagnosticSeverityIconColors {
                error: tokens.editor.diagnostic_error,
                warning: tokens.editor.diagnostic_warning,
                info: tokens.editor.diagnostic_info,
                hint: tokens.editor.diagnostic_hint,
            };
            let scrollbar_markers = {
                let core = core.read(cx);
                core.editor
                    .tree
                    .try_get(view_id)
                    .and_then(|view| core.editor.documents.get(&view.doc))
                    .map(|document| {
                        let severity_by_line = diagnostic_severity_by_line(document);
                        diagnostic_scrollbar_markers(
                            &severity_by_line,
                            document.text().len_lines(),
                            diagnostic_colors,
                        )
                    })
                    .unwrap_or_default()
            };

            let mut editor_content = NativeEditorView::new(
                cx.entity_id(),
                self.editor_state.clone(),
                style.clone(),
                move |editor_state, bounds, after_layout, window, cx| {
                    prepare_input_bounds.set(Some(bounds));
                    let prepared = prepare_document_content(DocumentPrepareParams {
                        core: &core,
                        view_id,
                        style: &style,
                        is_focused,
                        editor_state,
                        bounds,
                        layout: after_layout,
                        cx,
                    });
                    let overlay = prepared.as_ref().and_then(|frame| {
                        frame.cursor_overlay_plan(window.text_system(), after_layout, &style)
                    });
                    editor_state.apply_cursor_overlay_plan(overlay);
                    if core.read(cx).editor.tree.focus == view_id {
                        let layout_info = cx.global_mut::<crate::overlay::WorkspaceLayoutInfo>();
                        layout_info.cursor_position = overlay.map(|plan| plan.cursor_position);
                        layout_info.cursor_size = overlay.map(|plan| plan.cursor_size);
                        layout_info.pane_bounds = Some(bounds);
                    }
                    prepared
                },
                move |editor_state, prepared, layout, window, cx| {
                    let Some(prepared) = prepared else {
                        editor_state.clear_gutter_run_button_hits();
                        return None;
                    };
                    let theme = cx.global::<crate::ThemeManager>().helix_theme().clone();
                    let overlay = paint_native_editor_frame(
                        window,
                        cx,
                        NativeEditorFramePaintParams {
                            editor_state,
                            frame_state: &prepared.frame_state,
                            plan: &prepared.paint_plan,
                            layout,
                            text_style: &paint_style,
                            diagnostic_theme: &theme,
                            element_focused: paint_focus.is_focused(window),
                        },
                    );
                    native_input::paint_marked_ranges(
                        editor_state,
                        &marked_ranges,
                        input_bounds.get(),
                        &input_view,
                        window,
                        cx,
                    );
                    if let Some(bounds) = input_bounds.get() {
                        window.handle_input(
                            &paint_focus,
                            gpui::ElementInputHandler::new(bounds, input_view.clone()),
                            cx,
                        );
                    }
                    overlay
                },
            )
            .scrollbar_thumb_color(scrollbar_thumb_color)
            .scrollbar_style(
                scrollbar_style,
                scrollbar_tokens.chrome.surface_elevated,
                scrollbar_tokens.chrome.contrast.map(|c| c.gray_text),
            )
            .scrollbar_markers(scrollbar_markers)
            .track_focus(focus.clone());

            if let Some(peek) = self.diff_peek.clone() {
                let tokens = cx.theme().tokens;
                let ui_tokens = cx.ui_theme().tokens;
                let diff_color = |scope: &str, fallback| {
                    cx.theme_style(scope)
                        .fg
                        .and_then(nucleotide_ui::theme_utils::color_to_hsla)
                        .unwrap_or(fallback)
                };
                let peek_style = diff_peek::DiffPeekStyle {
                    font_family: self.style.font_family.clone(),
                    font_size: self.style.font_size.to_pixels(px(16.0)),
                    surface: ui_tokens.chrome.popup_background,
                    border: ui_tokens.chrome.popup_border,
                    text: tokens.editor.text_primary,
                    text_secondary: tokens.editor.text_secondary,
                    added: diff_color("diff.plus", tokens.editor.success),
                    removed: diff_color("diff.minus", tokens.editor.error),
                    sign_width: ui_tokens.sizes.space_7,
                };
                let peek_view = cx.entity();
                editor_content =
                    editor_content.frame_overlay(move |prepared, layout, _window, cx| {
                        let bounds = prepared.as_ref()?.reserved_rows_bounds(layout)?;
                        let element = diff_peek::render_diff_peek(
                            &peek,
                            &peek_style,
                            peek_view.clone(),
                            view_id,
                            layout.line_height,
                            cx,
                        );
                        Some((bounds, element))
                    });
            }

            if sticky_scroll {
                editor_content = editor_content.frame_overlay(self.sticky_scroll_overlay(cx));
            }

            if let Some(input) = input {
                let input_view = cx.entity();
                editor_content = editor_content.on_key_down(move |ev, _window, cx| {
                    // Esc dismisses the diff panel, then reaches Helix as usual.
                    if ev.keystroke.key == "escape" && !ev.keystroke.modifiers.modified() {
                        input_view.update(cx, |view, cx| {
                            if view.diff_peek.is_some() {
                                view.close_diff_peek(cx);
                            }
                        });
                    }
                    input_view.update(cx, |view, cx| view.dismiss_hover_card(cx));
                    let key = crate::utils::translate_key(&ev.keystroke);
                    let uses_native_text = input_view.read(cx).uses_native_text(ev, cx);
                    if uses_native_text {
                        return false;
                    }
                    input_view.update(cx, |view, cx| view.cancel_native_composition(cx));
                    input.update(cx, |_, cx| {
                        cx.emit(InputEvent::key_down(key, ev.is_held));
                    });
                    true
                });
            }

            editor_content
                .on_pointer_selection({
                    let input_view = cx.entity();
                    let core = self.core.clone();
                    let view_id = self.view_id;
                    let editor_state = self.editor_state.clone();
                    let runnable_tasks_by_line = runnable_tasks_by_line.clone();

                    move |phase, event, cx| {
                        if phase == EditorPointerSelectionPhase::Begin {
                            input_view.update(cx, |view, cx| {
                                view.cancel_native_composition(cx);
                                view.dismiss_hover_card(cx);
                            });
                            cancel_pending_keys(&core, cx);
                        }
                        if phase == EditorPointerSelectionPhase::Begin
                            && let Some(line) = editor_state.gutter_diff_line_at(event.position)
                        {
                            input_view.update(cx, |view, cx| {
                                view.toggle_diff_peek(line, cx);
                            });
                            return false;
                        }
                        if phase == EditorPointerSelectionPhase::Begin
                            && let Some(task) = editor_state
                                .gutter_run_button_line_at(event.position)
                                .and_then(|line| runnable_tasks_by_line.get(&line).cloned())
                        {
                            run_gutter_task(&core, view_id, task, cx);
                            return false;
                        }

                        handle_editor_pointer_selection(
                            &core,
                            view_id,
                            &editor_state,
                            phase,
                            event,
                            cx,
                        )
                    }
                })
                .on_mouse_down({
                    let core = self.core.clone();
                    let view_id = self.view_id;

                    move |_event, cx| {
                        focus_editor_view(&core, view_id, cx);
                    }
                })
        };

        let rendered_markdown = if show_rendered_markdown {
            self.markdown_document_snapshot(cx)
        } else {
            None
        };

        if rendered_markdown.is_some() {
            self.hover = Default::default();
        }
        let hover_card = self.render_hover_card(cx);
        if rendered_markdown.is_none() && self.markdown_link_hovered.replace(false) {
            report_markdown_link_hover(&self.core, None, cx);
        }
        let content = if let Some(snapshot) = rendered_markdown.as_ref() {
            self.render_markdown_document(snapshot, cx)
        } else {
            editor_content.into_any_element()
        };

        let breadcrumbs = show_breadcrumbs
            .then(|| self.render_breadcrumbs(cx))
            .flatten();
        let controls = markdown_document
            .as_ref()
            .map(|snapshot| self.render_markdown_controls(snapshot.doc_id, markdown_mode, cx));
        let empty_scratch_state = show_empty_scratch_state.then(|| {
            let tokens = cx.theme().tokens;
            let open_file_core = self.core.clone();
            let quick_open_core = self.core.clone();

            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .left_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(tokens.sizes.space_3)
                        .text_color(tokens.editor.line_number)
                        .child(
                            div()
                                .size(tokens.sizes.space_10)
                                .rounded(tokens.sizes.radius_lg)
                                .border_1()
                                .border_color(tokens.chrome.border_shadow)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(tokens.sizes.text_xl)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(tokens.editor.line_number_active)
                                .child("N"),
                        )
                        .child(
                            div()
                                .text_size(tokens.sizes.text_sm)
                                .text_color(tokens.editor.text_secondary)
                                .child("Start typing or open a file"),
                        )
                        .child({
                            let open_file_label = if cfg!(target_os = "macos") {
                                "⌘ O  Open File"
                            } else {
                                "Ctrl+O  Open File"
                            };
                            let quick_open_label = if cfg!(target_os = "macos") {
                                "⌘ P  Quick Open"
                            } else {
                                "Ctrl+P  Quick Open"
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap(tokens.sizes.space_2)
                                .child(
                                    Button::new("empty-scratch-open-file", open_file_label)
                                        .variant(ButtonVariant::Secondary)
                                        .size(ButtonSize::ExtraSmall)
                                        .on_click(move |_event, _window, cx| {
                                            request_file_picker(&open_file_core, cx);
                                        }),
                                )
                                .child(
                                    Button::new("empty-scratch-quick-open", quick_open_label)
                                        .variant(ButtonVariant::Secondary)
                                        .size(ButtonSize::ExtraSmall)
                                        .on_click(move |_event, _window, cx| {
                                            request_file_picker(&quick_open_core, cx);
                                        }),
                                )
                        }),
                )
        });

        div()
            .id(SharedString::from(format!("doc-view-{:?}", self.view_id)))
            .w_full()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .when(rendered_markdown.is_none(), |this| {
                let core = self.core.clone();
                let view_id = self.view_id;
                let focus = self.focus.clone();
                let hover_view = cx.entity();
                this.on_mouse_move(
                    cx.listener(|view, event: &gpui::MouseMoveEvent, window, cx| {
                        view.hover_pointer_moved(
                            event.position,
                            event.pressed_button.is_some(),
                            window,
                            cx,
                        );
                    }),
                )
                .on_hover(cx.listener(|view, hovered: &bool, _window, cx| {
                    if !*hovered {
                        view.hover_pointer_left(cx);
                    }
                }))
                // Right-click leaves the Helix selection alone so menu actions act on it.
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    cx.stop_propagation();
                    hover_view.update(cx, |view, cx| view.dismiss_hover_card(cx));
                    focus_editor_view(&core, view_id, cx);
                    window.focus(&focus, cx);
                    window.dispatch_action(
                        Box::new(crate::actions::editor_context_menu::Open {
                            view_id,
                            position: event.position,
                        }),
                        cx,
                    );
                })
            })
            .when_some(
                breadcrumbs.filter(|_| show_breadcrumbs && !show_empty_scratch_state),
                gpui::ParentElement::child,
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(content)
                    .when_some(empty_scratch_state, gpui::ParentElement::child)
                    .when_some(controls, gpui::ParentElement::child),
            )
            .when_some(hover_card, gpui::ParentElement::child)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MarkdownDisplayMode {
    #[default]
    Source,
    Rendered,
}

#[derive(Clone)]
struct MarkdownDocumentSnapshot {
    doc_id: DocumentId,
    source: SharedString,
}

#[derive(Clone)]
struct MarkdownSnapshotCache {
    doc_id: DocumentId,
    version: i32,
    snapshot: MarkdownDocumentSnapshot,
}

struct MarkdownDocumentInfo {
    doc_id: DocumentId,
}

fn markdown_document_info(
    core: &Entity<Core>,
    view_id: ViewId,
    cx: &mut Context<DocumentView>,
) -> Option<MarkdownDocumentInfo> {
    let core = core.read(cx);
    let view = core.editor.tree.try_get(view_id)?;
    let doc = core.editor.documents.get(&view.doc)?;
    if !doc.path().is_some_and(is_markdown_document_path) {
        return None;
    }

    Some(MarkdownDocumentInfo { doc_id: view.doc })
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || std::fs::canonicalize(a)
            .ok()
            .is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

fn is_markdown_document_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "mkdn"
            )
        })
}

impl DocumentView {
    fn render_markdown_document(
        &self,
        snapshot: &MarkdownDocumentSnapshot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let tokens = &cx.theme().tokens;
        let editor_font = cx.global::<crate::types::EditorFontConfig>();
        let mut markdown_style = MarkdownStyle::preview_from_tokens(tokens);
        markdown_style.code_font_family = SharedString::from(editor_font.family.clone());
        // Keep prose readable on wide editor panes without fixing narrow-pane width.
        let reading_width = markdown_style.body_font_size * 52.0;
        let focus = self.focus.clone();
        let click_focus = focus.clone();
        let core = self.core.clone();
        let view_id = self.view_id;
        let link_core = core.clone();
        let hover_core = core.clone();
        let link_hovered = self.markdown_link_hovered.clone();
        let link_view = cx.entity().downgrade();
        let scroll_content = div()
            .id(SharedString::from(format!(
                "markdown-rendered-content-{:?}",
                snapshot.doc_id
            )))
            .size_full()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.markdown_scroll_handle)
            .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                focus_editor_view(&core, view_id, cx);
                window.focus(&click_focus, cx);
            })
            .px(tokens.sizes.space_8)
            .py(tokens.sizes.space_8)
            .child(
                div().w_full().max_w(reading_width).mx_auto().child(
                    markdown_extended(snapshot.source.clone(), markdown_style)
                        .selectable(
                            format!("markdown-selection-{}-{:?}", snapshot.doc_id, self.view_id),
                            focus,
                        )
                        .scroll_handle(&self.markdown_scroll_handle)
                        .scroll_to_anchor(self.markdown_anchor_request.clone())
                        .on_link_click(move |url, _window, cx| {
                            open_markdown_link(&link_view, &link_core, view_id, url, cx);
                        })
                        .on_link_hover(move |uri, _window, cx| {
                            link_hovered.set(uri.is_some());
                            report_markdown_link_hover(&hover_core, uri, cx);
                        }),
                ),
            );

        div()
            .id(SharedString::from(format!(
                "markdown-rendered-{:?}",
                snapshot.doc_id
            )))
            .relative()
            .size_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(scroll_content)
            .when_some(
                Scrollbar::vertical(self.markdown_scrollbar_state.clone()),
                |container, scrollbar| {
                    container.child(
                        div()
                            .id(SharedString::from(format!(
                                "markdown-rendered-scrollbar-{:?}",
                                snapshot.doc_id
                            )))
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(SCROLLBAR_THICKNESS)
                            .child(scrollbar),
                    )
                },
            )
            .into_any_element()
    }

    fn render_markdown_controls(
        &self,
        doc_id: DocumentId,
        mode: MarkdownDisplayMode,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let tokens = &cx.theme().tokens;
        let source_variant = markdown_mode_button_variant(mode, MarkdownDisplayMode::Source);
        let rendered_variant = markdown_mode_button_variant(mode, MarkdownDisplayMode::Rendered);
        let view = cx.entity().clone();
        let focus = self.focus.clone();
        let source_view = view.clone();
        let source_focus = focus.clone();
        let rendered_view = view;
        let rendered_focus = focus;

        let (toggle_bg, toggle_border) = if let Some(c) = tokens.chrome.contrast {
            (c.window, c.window_text)
        } else {
            (
                nucleotide_ui::tokens::with_alpha(tokens.chrome.surface, 0.58),
                nucleotide_ui::tokens::with_alpha(tokens.chrome.border_muted, 0.64),
            )
        };

        div()
            .id(SharedString::from(format!(
                "markdown-mode-controls-{doc_id}"
            )))
            .absolute()
            .top(tokens.sizes.space_3)
            .right(tokens.sizes.space_4)
            .flex()
            .items_center()
            .gap(tokens.sizes.space_1)
            .p(tokens.sizes.space_1)
            .rounded(tokens.sizes.radius_md)
            .bg(toggle_bg)
            .border_1()
            .border_color(toggle_border)
            .child(
                Button::icon_only(
                    SharedString::from(format!("markdown-source-{doc_id}")),
                    "icons/code.svg",
                )
                .variant(source_variant)
                .size(ButtonSize::Small)
                .tooltip("Show Source")
                .on_click({
                    move |_event, window, cx| {
                        source_view.update(cx, |view, cx| {
                            if view.set_markdown_mode(doc_id, MarkdownDisplayMode::Source) {
                                cx.notify();
                            }
                        });
                        window.focus(&source_focus, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(
                Button::icon_only(
                    SharedString::from(format!("markdown-rendered-{doc_id}")),
                    "icons/book-text.svg",
                )
                .variant(rendered_variant)
                .size(ButtonSize::Small)
                .tooltip("Render Markdown")
                .on_click({
                    move |_event, window, cx| {
                        rendered_view.update(cx, |view, cx| {
                            if view.set_markdown_mode(doc_id, MarkdownDisplayMode::Rendered) {
                                cx.notify();
                            }
                        });
                        window.focus(&rendered_focus, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .into_any_element()
    }
}

fn markdown_mode_button_variant(
    current: MarkdownDisplayMode,
    button_mode: MarkdownDisplayMode,
) -> ButtonVariant {
    if current == button_mode {
        ButtonVariant::Secondary
    } else {
        ButtonVariant::Ghost
    }
}

fn runnable_document_snapshot(
    core: &Entity<Core>,
    view_id: ViewId,
    cx: &mut Context<DocumentView>,
) -> Option<RunnableDocumentSnapshot> {
    let core = core.read(cx);
    let view = core.editor.tree.try_get(view_id)?;
    let doc = core.editor.documents.get(&view.doc)?;
    let path = doc.path()?.to_path_buf();

    if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
        return None;
    }

    Some(RunnableDocumentSnapshot {
        doc_id: view.doc,
        version: doc.version(),
        path,
    })
}

impl Focusable for DocumentView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

struct DocumentPrepareParams<'a> {
    core: &'a Entity<Core>,
    view_id: ViewId,
    style: &'a TextStyle,
    is_focused: bool,
    editor_state: &'a mut EditorViewState,
    bounds: Bounds<Pixels>,
    layout: &'a mut EditorLayout,
    cx: &'a mut App,
}

fn prepare_document_content(
    params: DocumentPrepareParams<'_>,
) -> Option<NativeEditorPreparedFrame> {
    let DocumentPrepareParams {
        core,
        view_id,
        style,
        is_focused,
        editor_state,
        bounds,
        layout,
        cx,
    } = params;

    let helix_theme = cx.global::<crate::ThemeManager>().helix_theme().clone();
    core.update(cx, |core, cx| {
        core.schedule_inlay_hints_for_visible_views();

        let tokens = cx.theme().tokens;
        let ui_tokens = cx.ui_theme().tokens;
        let theme_styles = NativeEditorFrameThemeStyles::from_style_fn(|key| cx.theme_style(key));
        prepare_native_editor_frame(NativeEditorFramePrepareParams {
            editor: &mut core.editor,
            view_id,
            editor_state,
            theme: &helix_theme,
            bounds,
            layout,
            text_style: style,
            font_size: style.font_size.to_pixels(px(16.0)),
            is_focused,
            soft_wrap_minimum_columns: EDITOR_MINIMUM_VIEWPORT_COLUMNS,
            theme_styles,
            palette: NativeEditorFramePalette {
                fg_color: tokens.editor.text_primary,
                bg_color: tokens.editor.background,
                fallback_gutter_color: ui_tokens.editor.line_number,
                diagnostic_highlight_base: tokens.chrome.text_on_chrome,
                diagnostic_icon_colors: DiagnosticSeverityIconColors {
                    error: tokens.editor.diagnostic_error,
                    warning: tokens.editor.diagnostic_warning,
                    info: tokens.editor.diagnostic_info,
                    hint: tokens.editor.diagnostic_hint,
                },
                fallback_ruler_color: ui_tokens.chrome.border_default,
                run_button_color: tokens.editor.success,
            },
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nucleotide_events::run::{CommandSpec, RunKind, SourceLocation, TaskTemplate};

    #[test]
    fn empty_state_is_limited_to_empty_scratch_documents() {
        assert!(should_show_empty_scratch_state(false, 0));
        assert!(!should_show_empty_scratch_state(true, 0));
        assert!(!should_show_empty_scratch_state(false, 1));
    }

    #[test]
    fn runnable_tasks_by_line_indexes_source_tasks_and_skips_file_tests() {
        let function_task = test_task("Run Test sample", 7, &[]);
        let file_task = test_task("Run File Tests", 0, &["file-tests"]);

        let tasks_by_line = runnable_tasks_by_line_from_tasks([function_task.clone(), file_task]);

        assert_eq!(tasks_by_line.len(), 1);
        assert_eq!(tasks_by_line.get(&7), Some(&function_task));
    }

    #[test]
    fn cached_remote_runnables_survive_document_version_changes() {
        let doc_id = DocumentId::default();
        let path = PathBuf::from("src/main.rs");
        let task = test_task("Run Test sample", 7, &[]);
        let cache = RunnableTasksCache {
            doc_id,
            version: 1,
            path: path.clone(),
            tasks_by_line: Rc::new(BTreeMap::from([(7, task.clone())])),
        };
        let edited_snapshot = RunnableDocumentSnapshot {
            doc_id,
            version: 2,
            path,
        };

        assert_eq!(
            *cached_runnable_tasks_for_document(Some(&cache), &edited_snapshot),
            BTreeMap::from([(7, task)])
        );
    }

    #[test]
    fn cached_remote_runnables_do_not_cross_documents() {
        let cache = RunnableTasksCache {
            doc_id: DocumentId::default(),
            version: 1,
            path: PathBuf::from("src/main.rs"),
            tasks_by_line: Rc::new(BTreeMap::from([(7, test_task("Run Test sample", 7, &[]))])),
        };
        let other_snapshot = RunnableDocumentSnapshot {
            doc_id: DocumentId::default(),
            version: 2,
            path: PathBuf::from("src/lib.rs"),
        };

        assert!(cached_runnable_tasks_for_document(Some(&cache), &other_snapshot).is_empty());
    }

    #[test]
    fn markdown_document_path_detection_accepts_common_extensions() {
        for path in [
            Path::new("README.md"),
            Path::new("guide.MARKDOWN"),
            Path::new("notes.mdown"),
            Path::new("draft.mkd"),
            Path::new("chapter.mkdn"),
        ] {
            assert!(
                is_markdown_document_path(path),
                "expected {} to be detected as markdown",
                path.display()
            );
        }
    }

    #[test]
    fn markdown_document_path_detection_rejects_non_markdown_files() {
        for path in [
            Path::new("main.rs"),
            Path::new("markdown.txt"),
            Path::new("README"),
            Path::new("archive.md.bak"),
        ] {
            assert!(
                !is_markdown_document_path(path),
                "expected {} to remain a source editor document",
                path.display()
            );
        }
    }

    #[test]
    fn markdown_mode_button_variant_marks_current_mode() {
        assert_eq!(
            markdown_mode_button_variant(MarkdownDisplayMode::Source, MarkdownDisplayMode::Source),
            ButtonVariant::Secondary
        );
        assert_eq!(
            markdown_mode_button_variant(
                MarkdownDisplayMode::Source,
                MarkdownDisplayMode::Rendered
            ),
            ButtonVariant::Ghost
        );
        assert_eq!(
            markdown_mode_button_variant(
                MarkdownDisplayMode::Rendered,
                MarkdownDisplayMode::Rendered
            ),
            ButtonVariant::Secondary
        );
    }

    fn test_task(label: &str, line: usize, tags: &[&str]) -> ResolvedTask {
        let command = CommandSpec::new("cargo").with_args(["test"]);
        ResolvedTask {
            template: TaskTemplate {
                label: label.to_string(),
                kind: RunKind::Test,
                command: command.clone(),
                source: Some(SourceLocation {
                    path: PathBuf::from("/workspace/src/main.rs"),
                    line,
                    column: 0,
                }),
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
            },
            command,
        }
    }
}
