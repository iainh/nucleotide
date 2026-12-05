// ABOUTME: GPUI-native prompt component for text input with completion support
// ABOUTME: Replaces the terminal prompt widget with a proper GPUI implementation

use crate::actions::prompt::{AcceptCompletion, Cancel, Confirm, NextCompletion, PrevCompletion};
use crate::common::ModalStyle;
use crate::{InputSize, InputVariant, TextInput, TextInputEvent, icon as svg};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext as _, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    Hsla, InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, SharedString, Styled,
    Task, Window, div, px,
};

pub(crate) const PROMPT_CONTEXT: &str = "PromptView";

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(PROMPT_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(PROMPT_CONTEXT)),
        KeyBinding::new("up", PrevCompletion, Some(PROMPT_CONTEXT)),
        KeyBinding::new("down", NextCompletion, Some(PROMPT_CONTEXT)),
        KeyBinding::new("tab", AcceptCompletion, Some(PROMPT_CONTEXT)),
    ]);
}

#[derive(Clone, Debug)]
pub struct CompletionItem {
    pub text: SharedString,
    pub description: Option<SharedString>,
    /// Optional display text that's shown in the completion list but not inserted
    /// If None, the `text` field is used for both display and insertion
    pub display_text: Option<SharedString>,
}

// Type aliases for callbacks
type PromptSubmitCallback = Box<dyn FnMut(&str, &mut Context<PromptView>) + 'static>;
type PromptCancelCallback = Box<dyn FnMut(&mut Context<PromptView>) + 'static>;
type PromptChangeCallback = Box<dyn FnMut(&str, &mut Context<PromptView>) + 'static>;
type PromptPreviewCallback = Box<dyn FnMut(Option<&str>, &mut Context<PromptView>) -> bool>;
type PromptCompletionFn = Box<dyn Fn(&str) -> Vec<CompletionItem> + 'static>;
type PromptCompletionTask = Task<Vec<CompletionItem>>;
type PromptCompletionTaskFn =
    Box<dyn Fn(&str, &mut Context<PromptView>) -> Option<PromptCompletionTask> + 'static>;

const ASYNC_COMPLETION_TASK_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(100);

pub struct PromptView {
    // Core prompt state
    prompt: SharedString,
    input: SharedString,
    input_view: Entity<TextInput>,

    // Command history
    history: Vec<SharedString>,
    history_position: Option<usize>,

    // Completion state
    completions: Vec<CompletionItem>,
    completion_selection: usize,
    show_completions: bool,
    original_input: Option<SharedString>, // Store original input before showing completions
    completion_generation: u64,
    completion_task: Option<Task<()>>,

    // UI state
    focus_handle: FocusHandle,
    completion_scroll_offset: usize,

    // Callbacks
    on_submit: Option<PromptSubmitCallback>,
    on_cancel: Option<PromptCancelCallback>,
    on_change: Option<PromptChangeCallback>,
    on_preview: Option<PromptPreviewCallback>,
    preview_applied: bool,
    completion_fn: Option<PromptCompletionFn>,
    completion_task_fn: Option<PromptCompletionTaskFn>,

    // Styling
    style: Option<PromptStyle>,
}

#[derive(Clone)]
pub struct PromptStyle {
    pub modal_style: ModalStyle,
    pub completion_background: Hsla,
}

impl Default for PromptStyle {
    fn default() -> Self {
        let dt = crate::DesignTokens::dark();
        Self {
            modal_style: ModalStyle::default(),
            completion_background: dt.chrome.menu_background,
        }
    }
}

impl PromptStyle {
    pub fn from_tokens(tokens: &crate::DesignTokens) -> Self {
        Self {
            modal_style: ModalStyle {
                background: tokens.picker_tokens().container_background,
                text: tokens.chrome.text_on_chrome,
                border: tokens.picker_tokens().border,
                selected_background: tokens.dropdown_tokens().item_background_selected,
                selected_text: tokens.dropdown_tokens().item_text_selected,
                prompt_text: tokens.chrome.text_on_chrome,
            },
            completion_background: tokens.dropdown_tokens().container_background,
        }
    }

    pub fn from_helix_theme(theme: &helix_view::Theme) -> Self {
        let modal_style = ModalStyle::from_theme(theme);
        Self {
            completion_background: modal_style.background,
            modal_style,
        }
    }
}

// Helper function to create an icon element
fn create_icon(icon_path: String, size: f32, color: Option<Hsla>) -> impl IntoElement {
    let mut icon = svg().path(icon_path).size(gpui::px(size)).flex_shrink_0();

    if let Some(color) = color {
        icon = icon.text_color(color);
    }

    icon
}

impl PromptView {
    fn font_from_ui_config(ui_font: &nucleotide_types::UiFontConfig) -> gpui::Font {
        gpui::Font {
            family: ui_font.family.clone().into(),
            features: gpui::FontFeatures::default(),
            weight: ui_font.weight.into(),
            style: gpui::FontStyle::Normal,
            fallbacks: None,
        }
    }

    fn ui_font(cx: &mut Context<Self>) -> gpui::Font {
        let ui_font = cx.global::<nucleotide_types::UiFontConfig>();
        Self::font_from_ui_config(ui_font)
    }

    fn new_input_view(cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| {
            TextInput::new("prompt-input", cx)
                .variant(InputVariant::Ghost)
                .size(InputSize::Medium)
        });
        cx.subscribe(&input, Self::handle_input_event).detach();
        input
    }

    pub fn new(prompt: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let input_view = Self::new_input_view(cx);
        let focus_handle = input_view.read(cx).focus_handle(cx);
        cx.observe_global::<crate::Theme>(|_, cx| cx.notify())
            .detach();
        // Register prompt focus with the global coordinator if available
        if let Some(coord) = cx.try_global::<crate::FocusCoordinator>() {
            coord.set_prompt_focus(focus_handle.clone());
        }

        Self {
            prompt: prompt.into(),
            input: SharedString::default(),
            input_view,
            history: Vec::new(),
            history_position: None,
            completions: Vec::new(),
            completion_selection: 0,
            show_completions: false,
            original_input: None,
            completion_generation: 0,
            completion_task: None,
            focus_handle,
            completion_scroll_offset: 0,
            on_submit: None,
            on_cancel: None,
            on_change: None,
            on_preview: None,
            preview_applied: false,
            completion_fn: None,
            completion_task_fn: None,
            style: None,
        }
    }

    pub fn with_style(mut self, style: PromptStyle) -> Self {
        self.style = Some(style);
        self
    }

    pub fn on_submit(mut self, callback: impl FnMut(&str, &mut Context<Self>) + 'static) -> Self {
        self.on_submit = Some(Box::new(callback));
        self
    }

    pub fn on_cancel(mut self, callback: impl FnMut(&mut Context<Self>) + 'static) -> Self {
        self.on_cancel = Some(Box::new(callback));
        self
    }

    pub fn on_change(mut self, callback: impl FnMut(&str, &mut Context<Self>) + 'static) -> Self {
        self.on_change = Some(Box::new(callback));
        self
    }

    /// Preview the highlighted completion, or the input when no completion is visible.
    /// Return true when applied so Enter accepts even a non-prefix fuzzy match.
    /// A None candidate requests rollback without submitting anything.
    pub fn on_preview(
        mut self,
        callback: impl FnMut(Option<&str>, &mut Context<Self>) -> bool + 'static,
    ) -> Self {
        self.on_preview = Some(Box::new(callback));
        self
    }

    fn update_preview(&mut self, cx: &mut Context<Self>) {
        let candidate = if self.show_completions {
            self.completions
                .get(self.completion_selection)
                .map(|item| item.text.clone())
        } else {
            Some(self.input.clone())
        };
        if let Some(on_preview) = &mut self.on_preview {
            self.preview_applied = on_preview(candidate.as_deref(), cx);
        }
    }

    pub fn clear_preview(&mut self, cx: &mut Context<Self>) {
        self.completion_generation = self.completion_generation.wrapping_add(1);
        self.completion_task = None;
        if let Some(on_preview) = &mut self.on_preview {
            on_preview(None, cx);
        }
        self.preview_applied = false;
    }

    pub fn with_completion_fn(
        mut self,
        completion_fn: impl Fn(&str) -> Vec<CompletionItem> + 'static,
    ) -> Self {
        self.completion_fn = Some(Box::new(completion_fn));
        self
    }

    pub fn with_completion_task_fn(
        mut self,
        completion_task_fn: impl Fn(&str, &mut Context<PromptView>) -> Option<PromptCompletionTask>
        + 'static,
    ) -> Self {
        self.completion_task_fn = Some(Box::new(completion_task_fn));
        self
    }

    pub fn set_completions(&mut self, completions: Vec<CompletionItem>, cx: &mut Context<Self>) {
        self.apply_completions(completions, cx);
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input = SharedString::from(text.to_string());
        self.sync_input_view(cx);

        // Recalculate completions for the initial text
        self.recalculate_completions(cx);

        cx.notify();
    }

    fn handle_input_event(
        &mut self,
        _input: Entity<TextInput>,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed(value) => {
                self.input = value.clone();
                self.recalculate_completions(cx);

                if let Some(on_change) = &mut self.on_change {
                    on_change(&self.input, cx);
                }

                cx.notify();
            }
            TextInputEvent::Submitted(_) => self.submit(cx),
            TextInputEvent::Cancelled => self.dismiss_completions_or_cancel(cx),
        }
    }

    fn sync_input_view(&mut self, cx: &mut Context<Self>) {
        let value = self.input.clone();
        self.input_view.update(cx, |input, cx| {
            input.set_value_silent(value, cx);
        });
        self.update_input_ghost_suffix(cx);
    }

    fn completion_ghost_suffix(&self) -> SharedString {
        if self.show_completions
            && !self.completions.is_empty()
            && let Some(completion) = self.completions.get(self.completion_selection)
        {
            let input = self.input.as_ref();
            let completion_text = completion.text.as_ref();
            if completion_text.starts_with(input) && input.len() <= completion_text.len() {
                return completion_text[input.len()..].to_string().into();
            }
        }

        SharedString::default()
    }

    fn update_input_ghost_suffix(&mut self, cx: &mut Context<Self>) {
        let ghost_suffix = self.completion_ghost_suffix();
        self.input_view
            .update(cx, |input, cx| input.set_ghost_suffix(ghost_suffix, cx));
    }

    fn recalculate_completions(&mut self, cx: &mut Context<Self>) {
        self.completion_generation = self.completion_generation.wrapping_add(1);
        self.completion_task = None;

        let input = self.input.clone();
        if let Some(completion_fn) = &self.completion_fn {
            let completions = completion_fn(&input);
            self.apply_completions(completions, cx);
        } else {
            self.update_preview(cx);
        }

        if self.completion_task_fn.is_none() {
            return;
        }

        let expected_input = input.clone();
        let generation = self.completion_generation;
        let executor = cx.background_executor().clone();
        self.completion_task = Some(cx.spawn(async move |view_weak, cx| {
            executor.timer(ASYNC_COMPLETION_TASK_DEBOUNCE).await;

            let task = view_weak
                .update(cx, |this, cx| {
                    if this.completion_generation != generation || this.input != expected_input {
                        return None;
                    }

                    this.completion_task_fn
                        .as_ref()
                        .and_then(|completion_task_fn| completion_task_fn(&expected_input, cx))
                })
                .unwrap_or_default();
            let Some(task) = task else {
                return;
            };

            let completions = task.await;
            _ = view_weak.update(cx, |this, cx| {
                if this.completion_generation != generation || this.input != expected_input {
                    return;
                }

                this.apply_completions(completions, cx);
            });
        }));
    }

    fn apply_completions(&mut self, completions: Vec<CompletionItem>, cx: &mut Context<Self>) {
        self.completions = completions;
        self.completion_selection = 0;
        self.completion_scroll_offset = 0;
        let will_show_completions = !self.completions.is_empty();

        if will_show_completions && !self.show_completions {
            self.original_input = Some(self.input.clone());
        } else if !will_show_completions && self.show_completions {
            self.original_input = None;
        }

        self.show_completions = will_show_completions;
        self.update_input_ghost_suffix(cx);
        self.update_preview(cx);
        cx.notify();
    }

    fn move_completion_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.completions.is_empty() {
            return;
        }

        let max_visible = 4; // Must match the value in render
        let old_selection = self.completion_selection;

        // Move selection
        if delta > 0 {
            self.completion_selection = {
                let delta_usize = usize::try_from(delta).unwrap_or(0);
                (self.completion_selection + delta_usize).min(self.completions.len() - 1)
            };
        } else {
            let delta_usize = usize::try_from(-delta).unwrap_or(0);
            self.completion_selection = self.completion_selection.saturating_sub(delta_usize);
        }

        // Adjust scroll offset based on selection movement
        if delta > 0 {
            // Moving down: scroll only if we moved past the last visible item
            let last_visible_index = self.completion_scroll_offset + max_visible - 1;
            if self.completion_selection > last_visible_index {
                // Selection moved beyond visible area, scroll down
                self.completion_scroll_offset = self.completion_selection + 1 - max_visible;
            }
        } else if delta < 0 {
            // Moving up: scroll only if we moved before the first visible item
            if self.completion_selection < self.completion_scroll_offset {
                // Selection moved before visible area, scroll up
                self.completion_scroll_offset = self.completion_selection;
            }
        }

        self.update_input_ghost_suffix(cx);
        if old_selection != self.completion_selection {
            self.update_preview(cx);
        }
        cx.notify();
    }

    fn accept_completion(&mut self, cx: &mut Context<Self>) {
        if self.show_completions
            && !self.completions.is_empty()
            && let Some(completion) = self.completions.get(self.completion_selection)
        {
            self.input = completion.text.clone();
            self.show_completions = false;
            self.original_input = None; // Clear original input since completion is accepted
            self.completion_generation = self.completion_generation.wrapping_add(1);
            self.completion_task = None;
            self.sync_input_view(cx);
            self.update_preview(cx);

            if let Some(on_change) = &mut self.on_change {
                on_change(&self.input, cx);
            }

            cx.notify();
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        use nucleotide_logging::info;
        info!(
            input_before = %self.input,
            show_completions = self.show_completions,
            completion_count = self.completions.len(),
            completion_selection = self.completion_selection,
            "PromptView submit called"
        );

        // Accept completion first if showing - but only if the user hasn't typed beyond the completion
        if self.show_completions
            && !self.completions.is_empty()
            && let Some(completion) = self.completions.get(self.completion_selection)
        {
            let input_str = self.input.to_string();
            let completion_str = completion.text.to_string();

            // A successfully previewed choice must be the choice Enter submits.
            // Other prompts retain their prefix-only completion behaviour.
            let should_accept_completion = self.preview_applied
                || (input_str.len() <= completion_str.len()
                    && completion_str.starts_with(&input_str));

            if should_accept_completion {
                info!(completion_text = %completion.text, "Replacing input with completion");
                self.input = completion.text.clone();
                self.sync_input_view(cx);
            } else {
                info!(
                    input_text = %input_str,
                    completion_text = %completion.text,
                    "Not accepting completion - user input is beyond completion"
                );
            }
        }

        info!(input_final = %self.input, "Final input being submitted");

        // Add to history if not empty
        if !self.input.is_empty() {
            self.history.push(self.input.clone());
        }

        // Roll back before handing execution to the owner, including failed commands.
        self.clear_preview(cx);
        if let Some(on_submit) = &mut self.on_submit {
            on_submit(&self.input, cx);
        }
    }

    fn navigate_history(&mut self, up: bool, cx: &mut Context<Self>) {
        if self.history.is_empty() {
            return;
        }

        match self.history_position {
            None => {
                if up {
                    self.history_position = Some(self.history.len() - 1);
                    self.input = self.history[self.history.len() - 1].clone();
                    self.sync_input_view(cx);
                }
            }
            Some(pos) => {
                if up && pos > 0 {
                    self.history_position = Some(pos - 1);
                    self.input = self.history[pos - 1].clone();
                    self.sync_input_view(cx);
                } else if !up && pos < self.history.len() - 1 {
                    self.history_position = Some(pos + 1);
                    self.input = self.history[pos + 1].clone();
                    self.sync_input_view(cx);
                } else if !up {
                    // Going down from the last history item, clear input
                    self.history_position = None;
                    self.input = SharedString::default();
                    self.sync_input_view(cx);
                }
            }
        }

        self.update_preview(cx);
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.clear_preview(cx);
        if let Some(on_cancel) = &mut self.on_cancel {
            on_cancel(cx);
        }
    }

    fn dismiss_completions_or_cancel(&mut self, cx: &mut Context<Self>) {
        if self.show_completions {
            // Restore original input before hiding completions.
            if let Some(original) = self.original_input.clone() {
                self.input = original.clone();

                if let Some(on_change) = &mut self.on_change {
                    on_change(&self.input, cx);
                }
            }
            self.show_completions = false;
            self.original_input = None;
            self.sync_input_view(cx);
            self.clear_preview(cx);
            cx.notify();
        } else {
            self.cancel(cx);
        }
    }

    fn confirm_action(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.submit(cx);
        cx.stop_propagation();
    }

    fn cancel_action(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_completions_or_cancel(cx);
        cx.stop_propagation();
    }

    fn prev_completion_action(
        &mut self,
        _: &PrevCompletion,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_completions {
            self.move_completion_selection(-1, cx);
        } else {
            self.navigate_history(true, cx);
        }
        cx.stop_propagation();
    }

    fn next_completion_action(
        &mut self,
        _: &NextCompletion,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_completions {
            self.move_completion_selection(1, cx);
        } else {
            self.navigate_history(false, cx);
        }
        cx.stop_propagation();
    }

    fn accept_completion_action(
        &mut self,
        _: &AcceptCompletion,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.accept_completion(cx);
        cx.stop_propagation();
    }
}

impl Focusable for PromptView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for PromptView {}

impl Render for PromptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = Self::ui_font(cx);
        let ui_font_size = cx.global::<nucleotide_types::UiFontConfig>().size;

        // Focus ourselves if we're not already focused
        if !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }
        let width = crate::overlay_surface::overlay_width_within_viewport(px(500.), window, cx);
        let ui_theme = cx.global::<crate::Theme>();
        let tokens = ui_theme.tokens;
        let sizes = tokens.sizes;
        let hover_bg = tokens.chrome.surface_hover;
        let style = self
            .style
            .clone()
            .unwrap_or_else(|| PromptStyle::from_tokens(&tokens));

        div()
            .key_context(PROMPT_CONTEXT)
            .flex()
            .flex_col()
            .w(width)
            .bg(style.modal_style.background)
            .border_1()
            .border_color(style.modal_style.border)
            .rounded(sizes.radius_md)
            .shadow(vec![tokens.chrome.shadow_lg.to_box_shadow(false)])
            .font(font.clone())
            .text_size(px(ui_font_size))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm_action))
            .on_action(cx.listener(Self::cancel_action))
            .on_action(cx.listener(Self::prev_completion_action))
            .on_action(cx.listener(Self::next_completion_action))
            .on_action(cx.listener(Self::accept_completion_action))
            .child(
                // Input line
                div()
                    .flex()
                    .items_center()
                    .px(sizes.space_4)
                    .py(sizes.space_2)
                    .h(sizes.button_height_lg)
                    .gap(sizes.space_2)
                    .child(
                        div()
                            .font(font.clone())
                            .text_color(style.modal_style.prompt_text)
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(
                                // Show search icon for search prompts, otherwise show text
                                if self.prompt == "search:" || self.prompt == "rsearch:" {
                                    div().child(create_icon(
                                        "icons/search.svg".to_string(),
                                        16.0,
                                        Some(style.modal_style.prompt_text),
                                    ))
                                } else {
                                    div().font(font.clone()).child(self.prompt.clone())
                                },
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .min_w(px(0.0))
                            .font(font.clone())
                            .text_color(style.modal_style.text)
                            .child(self.input_view.clone()),
                    ),
            )
            .when(
                self.show_completions && !self.completions.is_empty(),
                |this| {
                    let max_visible = 4;
                    let total = self.completions.len();
                    let start_idx = self.completion_scroll_offset;
                    let end_idx = (start_idx + max_visible).min(total);

                    this.child(
                        div()
                            .border_t_1()
                            .border_color(style.modal_style.border)
                            .bg(style.completion_background)
                            .flex()
                            .flex_col()
                            .children(
                                self.completions[start_idx..end_idx]
                                    .iter()
                                    .enumerate()
                                    .map(|(visible_idx, completion)| {
                                        let actual_idx = start_idx + visible_idx;
                                        let is_selected = actual_idx == self.completion_selection;
                                        let row_font = font.clone();
                                        let click_listener = cx.listener(
                                            move |this,
                                                  _event: &gpui::MouseDownEvent,
                                                  _window,
                                                  cx| {
                                                this.completion_selection = actual_idx;
                                                this.accept_completion(cx);
                                                cx.stop_propagation();
                                            },
                                        );
                                        let row_bg = if is_selected {
                                            style.modal_style.selected_background
                                        } else {
                                            gpui::transparent_black()
                                        };
                                        let row_fg = if is_selected {
                                            style.modal_style.selected_text
                                        } else {
                                            style.modal_style.text
                                        };

                                        crate::ListItem::new(("completion_item", actual_idx))
                                            .variant(crate::ListItemVariant::Ghost)
                                            .spacing(crate::ListItemSpacing::Compact)
                                            .focusable(false)
                                            .background(row_bg)
                                            .text_color(row_fg)
                                            .hover_background(if is_selected {
                                                row_bg
                                            } else {
                                                hover_bg
                                            })
                                            .with_listener(move |item| {
                                                item.font(row_font.clone())
                                                    .px(sizes.space_4)
                                                    .py(sizes.space_2)
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        gpui::MouseButton::Left,
                                                        click_listener,
                                                    )
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .min_w(px(0.0))
                                                    .child(
                                                        div().child(
                                                            completion
                                                                .display_text
                                                                .as_ref()
                                                                .unwrap_or(&completion.text)
                                                                .clone(),
                                                        ),
                                                    )
                                                    .when_some(
                                                        completion.description.as_ref(),
                                                        |this, desc| {
                                                            this.child(
                                                                div()
                                                                    .text_size(sizes.text_sm)
                                                                    .text_color(if is_selected {
                                                                        style
                                                                            .modal_style
                                                                            .selected_text
                                                                    } else {
                                                                        style
                                                                            .modal_style
                                                                            .prompt_text
                                                                    })
                                                                    .child(desc.clone()),
                                                            )
                                                        },
                                                    ),
                                            )
                                    })
                                    .collect::<Vec<_>>(),
                            )
                            .when(total > max_visible, |list| {
                                list.child(
                                    div()
                                        .border_t_1()
                                        .border_color(style.modal_style.border)
                                        .px(sizes.space_4)
                                        .py(sizes.space_1)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_size(sizes.text_xs)
                                        .text_color(style.modal_style.prompt_text)
                                        .child(format!(
                                            "Showing {}–{} of {}",
                                            start_idx + 1,
                                            end_idx,
                                            total
                                        ))
                                        .child("Tab / ↑↓ to cycle"),
                                )
                            }),
                    )
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn init_prompt_test(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::prompt_view::init(cx);
            crate::text_input::init(cx);
            cx.set_global(crate::Theme::from_tokens(crate::DesignTokens::dark()));
            cx.set_global(nucleotide_types::UiFontConfig {
                family: "Test UI Font".to_string(),
                size: 13.0,
                weight: nucleotide_types::FontWeight::Normal,
            });
        });
    }

    #[test]
    fn prompt_font_comes_from_ui_font_config() {
        let ui_font = nucleotide_types::UiFontConfig {
            family: "Test UI Font".to_string(),
            size: 13.0,
            weight: nucleotide_types::FontWeight::Medium,
        };

        let font = PromptView::font_from_ui_config(&ui_font);

        assert_eq!(font.family, "Test UI Font");
        assert_eq!(font.weight, gpui::FontWeight::MEDIUM);
        assert_eq!(font.style, gpui::FontStyle::Normal);
    }

    #[test]
    fn async_completion_tasks_are_debounced_briefly() {
        assert_eq!(
            ASYNC_COMPLETION_TASK_DEBOUNCE,
            std::time::Duration::from_millis(100)
        );
    }

    #[gpui::test]
    fn text_input_actions_edit_prompt_state(cx: &mut TestAppContext) {
        use crate::actions::text_input::{Backspace, MoveLeft};

        init_prompt_test(cx);
        let (prompt, cx) = cx.add_window_view(|_, cx| PromptView::new(":", cx));
        let input = prompt.read_with(cx, |prompt, _| prompt.input_view.clone());
        let focus = input.read_with(cx, |input, cx| input.focus_handle(cx));

        cx.update(|window, cx| {
            prompt.update(cx, |prompt, cx| {
                prompt.set_text("abc", cx);
            });
            window.focus(&focus, cx);
            focus.dispatch_action(&MoveLeft, window, cx);
            focus.dispatch_action(&Backspace, window, cx);
        });

        prompt.read_with(cx, |prompt, cx| {
            assert_eq!(prompt.input.as_ref(), "ac");
            assert_eq!(prompt.input_view.read(cx).value().as_ref(), "ac");
            assert_eq!(prompt.input_view.read(cx).cursor_offset(), 1);
        });
    }

    #[gpui::test]
    fn text_input_changes_drive_prompt_state(cx: &mut TestAppContext) {
        init_prompt_test(cx);
        let (prompt, cx) = cx.add_window_view(|_, cx| {
            PromptView::new(":", cx).with_completion_fn(|query| {
                if query == "wr" {
                    vec![CompletionItem {
                        text: "write".into(),
                        description: Some("Create text".into()),
                        display_text: None,
                    }]
                } else {
                    Vec::new()
                }
            })
        });
        let input = prompt.read_with(cx, |prompt, _| prompt.input_view.clone());

        cx.update(|_, cx| {
            input.update(cx, |input, cx| input.set_value("wr", cx));
        });

        prompt.read_with(cx, |prompt, cx| {
            assert_eq!(prompt.input.as_ref(), "wr");
            assert_eq!(prompt.input_view.read(cx).value().as_ref(), "wr");
            assert!(prompt.show_completions);
            assert_eq!(prompt.completions.len(), 1);
            assert_eq!(prompt.completions[0].text.as_ref(), "write");
        });
    }

    #[gpui::test]
    fn text_input_submit_accepts_completion(cx: &mut TestAppContext) {
        init_prompt_test(cx);
        let submitted = Rc::new(RefCell::new(None));
        let submitted_for_callback = Rc::clone(&submitted);
        let (prompt, cx) = cx.add_window_view(|_, cx| {
            PromptView::new(":", cx)
                .with_completion_fn(|query| {
                    if query == "wr" {
                        vec![CompletionItem {
                            text: "write".into(),
                            description: None,
                            display_text: None,
                        }]
                    } else {
                        Vec::new()
                    }
                })
                .on_submit(move |input, _| {
                    *submitted_for_callback.borrow_mut() = Some(input.to_string());
                })
        });
        let input = prompt.read_with(cx, |prompt, _| prompt.input_view.clone());

        cx.update(|_, cx| {
            input.update(cx, |input, cx| input.set_value("wr", cx));
        });
        cx.update(|_, cx| {
            input.update(cx, |input, cx| {
                cx.emit(TextInputEvent::Submitted(input.value()))
            });
        });

        assert_eq!(submitted.borrow().as_deref(), Some("write"));
        prompt.read_with(cx, |prompt, cx| {
            assert_eq!(prompt.input.as_ref(), "write");
            assert_eq!(prompt.input_view.read(cx).value().as_ref(), "write");
        });
    }

    #[gpui::test]
    fn accept_completion_action_updates_text_input(cx: &mut TestAppContext) {
        init_prompt_test(cx);
        let (prompt, cx) = cx.add_window_view(|_, cx| {
            PromptView::new(":", cx).with_completion_fn(|query| {
                if query == "wr" {
                    vec![CompletionItem {
                        text: "write".into(),
                        description: None,
                        display_text: None,
                    }]
                } else {
                    Vec::new()
                }
            })
        });
        let focus = prompt.read_with(cx, |prompt, cx| prompt.focus_handle(cx));
        let input = prompt.read_with(cx, |prompt, _| prompt.input_view.clone());

        cx.update(|_, cx| {
            input.update(cx, |input, cx| input.set_value("wr", cx));
        });
        cx.update(|window, cx| {
            window.focus(&focus, cx);
            focus.dispatch_action(&AcceptCompletion, window, cx);
        });

        prompt.read_with(cx, |prompt, cx| {
            assert_eq!(prompt.input.as_ref(), "write");
            assert_eq!(prompt.input_view.read(cx).value().as_ref(), "write");
            assert!(!prompt.show_completions);
        });
    }

    #[gpui::test]
    fn completion_preview_follows_selection_rolls_back_and_submits_fuzzy_choice(
        cx: &mut TestAppContext,
    ) {
        init_prompt_test(cx);
        for accept_with_tab in [false, true] {
            let preview = Rc::new(RefCell::new(None::<String>));
            let preview_callback = preview.clone();
            let submitted = Rc::new(RefCell::new(None));
            let submitted_callback = submitted.clone();
            let (prompt, cx) = cx.add_window_view(|_, cx| {
                PromptView::new(":", cx)
                    .with_completion_fn(|query| {
                        if query != "theme tp" {
                            return Vec::new();
                        }
                        ["theme teal", "theme paper"]
                            .into_iter()
                            .map(|text| CompletionItem {
                                text: text.into(),
                                description: None,
                                display_text: None,
                            })
                            .collect()
                    })
                    .on_preview(move |candidate, _| {
                        *preview_callback.borrow_mut() = candidate.map(str::to_string);
                        candidate.is_some()
                    })
                    .on_submit(move |input, _| {
                        *submitted_callback.borrow_mut() = Some(input.to_string());
                    })
            });

            prompt.update(cx, |prompt, cx| prompt.set_text("theme tp", cx));
            assert_eq!(preview.borrow().as_deref(), Some("theme teal"));
            cx.dispatch_action(NextCompletion);
            assert_eq!(preview.borrow().as_deref(), Some("theme paper"));
            cx.dispatch_action(Cancel);
            assert_eq!(*preview.borrow(), None);
            assert_eq!(*submitted.borrow(), None);

            prompt.update(cx, |prompt, cx| prompt.set_text("theme tp", cx));
            cx.dispatch_action(NextCompletion);
            if accept_with_tab {
                cx.dispatch_action(AcceptCompletion);
                assert_eq!(preview.borrow().as_deref(), Some("theme paper"));
            }
            cx.dispatch_action(Confirm);
            assert_eq!(submitted.borrow().as_deref(), Some("theme paper"));
            assert_eq!(*preview.borrow(), None);
        }
    }
}
