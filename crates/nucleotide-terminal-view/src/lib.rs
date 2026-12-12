// ABOUTME: Placeholder terminal view crate – to be implemented with GPUI

use nucleotide_events::terminal::TerminalId;

#[cfg(feature = "emulator")]
use gpui::AppContext;
use gpui::prelude::FluentBuilder;
#[cfg(feature = "emulator")]
use gpui::{Bounds, Hsla, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, hsla, rgb};
use gpui::{
    Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, Styled, Window, div,
};
#[cfg(feature = "emulator")]
use nucleotide_terminal::frame::{
    Cell, DEFAULT_BACKGROUND, DEFAULT_FOREGROUND, FramePayload, GridDiff, GridSnapshot,
    TerminalInputMode, ansi_color_index,
};
#[cfg(feature = "emulator")]
use nucleotide_terminal::session::{
    MouseAction, MouseButton as TerminalMouseButton, MouseInput, MouseModifiers,
};
#[cfg(feature = "emulator")]
use nucleotide_types::scrollbar::SCROLLBAR_THICKNESS;
use nucleotide_ui::ThemedContext;
#[cfg(feature = "emulator")]
use nucleotide_ui::scrollbar::{Scrollbar, ScrollbarState};
#[cfg(feature = "emulator")]
use nucleotide_ui::{ColorTheory, ContrastRatios, DesignTokens};
use once_cell::sync::Lazy;
#[cfg(feature = "emulator")]
use std::cell::Cell as LayoutCell;
use std::collections::HashMap;
#[cfg(feature = "emulator")]
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

const DEFAULT_TERMINAL_TITLE: &str = "Terminal";

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sanitize_terminal_title(title: impl AsRef<str>) -> Option<String> {
    let title = title
        .as_ref()
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>();
    let title = title.trim();

    (!title.is_empty()).then(|| title.to_string())
}

#[cfg(feature = "emulator")]
#[derive(Debug, Default, Clone)]
struct DirtyFlags {
    flags: Vec<bool>,
}

#[cfg(feature = "emulator")]
impl DirtyFlags {
    fn resize_and_fill(&mut self, len: usize, value: bool) {
        self.flags.clear();
        self.flags.resize(len, value);
    }

    fn mark(&mut self, idx: usize) {
        if idx < self.flags.len() {
            self.flags[idx] = true;
        }
    }

    fn mark_all(&mut self) {
        self.flags.fill(true);
    }

    fn take(&mut self) -> Vec<usize> {
        let mut dirty = Vec::new();
        for (i, f) in self.flags.iter_mut().enumerate() {
            if *f {
                dirty.push(i);
                *f = false;
            }
        }
        dirty
    }
}

#[cfg(feature = "emulator")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TerminalCellPosition {
    row: isize,
    col: usize,
}

#[cfg(feature = "emulator")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TerminalSelection {
    anchor: TerminalCellPosition,
    head: TerminalCellPosition,
}

#[cfg(feature = "emulator")]
impl TerminalSelection {
    fn is_active(self) -> bool {
        self.anchor != self.head
    }

    fn contains(self, position: TerminalCellPosition, cols: usize) -> bool {
        if !self.is_active() || cols == 0 {
            return false;
        }

        let anchor = (self.anchor.row, self.anchor.col);
        let head = (self.head.row, self.head.col);
        let position = (position.row, position.col);
        let (start, end) = if anchor <= head {
            (anchor, head)
        } else {
            (head, anchor)
        };

        (start..=end).contains(&position)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSpawnFailure {
    pub message: String,
    pub details: Vec<String>,
}

#[derive(Debug)]
pub struct TerminalViewModel {
    pub id: TerminalId,
    #[cfg(feature = "emulator")]
    grid: Vec<Vec<Cell>>, // current grid
    #[cfg(feature = "emulator")]
    cols: u16,
    #[cfg(feature = "emulator")]
    rows: u16,
    #[cfg(feature = "emulator")]
    cursor_row: u16,
    #[cfg(feature = "emulator")]
    cursor_col: u16,
    #[cfg(feature = "emulator")]
    cursor_visible: bool,
    #[cfg(feature = "emulator")]
    dirty: DirtyFlags,
    #[cfg(feature = "emulator")]
    cell_width: f32,
    #[cfg(feature = "emulator")]
    cell_height: f32,
    #[cfg(feature = "emulator")]
    pub history_size: usize,
    #[cfg(feature = "emulator")]
    pub display_offset: usize,
    #[cfg(feature = "emulator")]
    scroll_request_id: u64,
    #[cfg(feature = "emulator")]
    control_tx: Option<std::sync::mpsc::Sender<nucleotide_terminal::session::ControlMsg>>,
    #[cfg(feature = "emulator")]
    wheel_scroll_remainder: f32,
    #[cfg(feature = "emulator")]
    input_mode: TerminalInputMode,
    #[cfg(feature = "emulator")]
    input_tx: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    #[cfg(feature = "emulator")]
    selection: Option<TerminalSelection>,
    /// Keep copied text available when the selected rows leave the viewport.
    #[cfg(feature = "emulator")]
    selection_text: Option<String>,
    #[cfg(feature = "emulator")]
    selection_epoch: u64,
    /// Buffer row at the top of the rendered grid, not the requested scroll offset.
    #[cfg(feature = "emulator")]
    viewport_top: isize,
    #[cfg(feature = "emulator")]
    mouse_selecting: bool,
    #[cfg(feature = "emulator")]
    reported_mouse_buttons: Vec<MouseButton>,
    #[cfg(feature = "emulator")]
    mouse_wheel_remainder: (f32, f32),
    window_title: Option<String>,
    spawn_failure: Option<TerminalSpawnFailure>,
    /// Set to true when the shell process has exited
    exited: bool,
}

impl TerminalViewModel {
    pub fn new(id: TerminalId) -> Self {
        Self {
            id,
            #[cfg(feature = "emulator")]
            grid: Vec::new(),
            #[cfg(feature = "emulator")]
            cols: 0,
            #[cfg(feature = "emulator")]
            rows: 0,
            #[cfg(feature = "emulator")]
            cursor_row: 0,
            #[cfg(feature = "emulator")]
            cursor_col: 0,
            #[cfg(feature = "emulator")]
            cursor_visible: true,
            #[cfg(feature = "emulator")]
            dirty: DirtyFlags::default(),
            #[cfg(feature = "emulator")]
            cell_width: 0.0,
            #[cfg(feature = "emulator")]
            cell_height: 0.0,
            #[cfg(feature = "emulator")]
            history_size: 0,
            #[cfg(feature = "emulator")]
            display_offset: 0,
            #[cfg(feature = "emulator")]
            scroll_request_id: 0,
            #[cfg(feature = "emulator")]
            control_tx: None,
            #[cfg(feature = "emulator")]
            wheel_scroll_remainder: 0.0,
            #[cfg(feature = "emulator")]
            input_mode: TerminalInputMode::default(),
            #[cfg(feature = "emulator")]
            input_tx: None,
            #[cfg(feature = "emulator")]
            selection: None,
            #[cfg(feature = "emulator")]
            selection_text: None,
            #[cfg(feature = "emulator")]
            selection_epoch: 0,
            #[cfg(feature = "emulator")]
            viewport_top: 0,
            #[cfg(feature = "emulator")]
            mouse_selecting: false,
            #[cfg(feature = "emulator")]
            reported_mouse_buttons: Vec::new(),
            #[cfg(feature = "emulator")]
            mouse_wheel_remainder: (0.0, 0.0),
            window_title: None,
            spawn_failure: None,
            exited: false,
        }
    }

    #[cfg(feature = "emulator")]
    pub fn set_control_sender(
        &mut self,
        tx: std::sync::mpsc::Sender<nucleotide_terminal::session::ControlMsg>,
    ) {
        self.control_tx = Some(tx);
    }

    #[cfg(feature = "emulator")]
    pub fn set_input_sender(&mut self, tx: std::sync::mpsc::Sender<Vec<u8>>) {
        self.input_tx = Some(tx);
    }

    #[cfg(feature = "emulator")]
    pub fn clear_input_sender(&mut self) {
        self.input_tx = None;
    }

    #[cfg(feature = "emulator")]
    fn cell_position_for_pointer(
        &self,
        bounds: Bounds<Pixels>,
        position: gpui::Point<Pixels>,
    ) -> Option<TerminalCellPosition> {
        let cols = self.cols as usize;
        let rows = self.grid.len();
        if cols == 0 || rows == 0 {
            return None;
        }

        let cell_width = self.cell_width.max(1.0);
        let cell_height = self.cell_height.max(1.0);
        let x = (f32::from(position.x) - f32::from(bounds.origin.x)).max(0.0);
        let y = (f32::from(position.y) - f32::from(bounds.origin.y)).max(0.0);

        Some(TerminalCellPosition {
            row: ((y / cell_height).floor() as usize).min(rows - 1) as isize,
            col: ((x / cell_width).floor() as usize).min(cols - 1),
        })
    }

    #[cfg(feature = "emulator")]
    fn start_mouse_selection(&mut self, mut position: TerminalCellPosition) {
        position.row += self.viewport_top;
        self.selection = Some(TerminalSelection {
            anchor: position,
            head: position,
        });
        self.selection_text = None;
        self.mouse_selecting = true;
        self.dirty.mark_all();
    }

    #[cfg(feature = "emulator")]
    fn extend_mouse_selection(&mut self, mut position: TerminalCellPosition) -> bool {
        position.row += self.viewport_top;
        let Some(selection) = self.selection.as_mut() else {
            return false;
        };
        if !self.mouse_selecting || selection.head == position {
            return false;
        }

        selection.head = position;
        self.selection_text = self.visible_selected_text();
        self.dirty.mark_all();
        true
    }

    #[cfg(feature = "emulator")]
    fn finish_mouse_selection(&mut self) -> bool {
        std::mem::replace(&mut self.mouse_selecting, false)
    }

    #[cfg(feature = "emulator")]
    fn report_mouse(
        &self,
        bounds: Bounds<Pixels>,
        position: gpui::Point<Pixels>,
        action: MouseAction,
        button: Option<TerminalMouseButton>,
        modifiers: gpui::Modifiers,
    ) -> bool {
        if self.has_exited() {
            return false;
        }
        let mut mods = MouseModifiers::empty();
        if modifiers.shift {
            mods |= MouseModifiers::SHIFT;
        }
        if modifiers.alt {
            mods |= MouseModifiers::ALT;
        }
        if modifiers.control {
            mods |= MouseModifiers::CTRL;
        }
        if modifiers.platform {
            mods |= MouseModifiers::SUPER;
        }
        self.control_tx.as_ref().is_some_and(|tx| {
            tx.send(nucleotide_terminal::session::ControlMsg::Mouse(
                MouseInput {
                    action,
                    button,
                    modifiers: mods,
                    position: (
                        f32::from(position.x - bounds.origin.x),
                        f32::from(position.y - bounds.origin.y),
                    ),
                    cell_size: (self.cell_width.max(1.0), self.cell_height.max(1.0)),
                    any_button_pressed: !self.reported_mouse_buttons.is_empty(),
                },
            ))
            .is_ok()
        })
    }

    #[cfg(feature = "emulator")]
    fn mouse_down(&mut self, bounds: Bounds<Pixels>, event: &MouseDownEvent) -> bool {
        if self.input_mode.mouse_mode && !event.modifiers.shift && !self.has_exited() {
            if let Some(button) = terminal_mouse_button(event.button) {
                if !self.reported_mouse_buttons.contains(&event.button) {
                    self.reported_mouse_buttons.push(event.button);
                }
                self.clear_selection();
                self.report_mouse(
                    bounds,
                    event.position,
                    MouseAction::Press,
                    Some(button),
                    event.modifiers,
                );
                return true;
            }
        } else if event.button == MouseButton::Left
            && let Some(position) = self.cell_position_for_pointer(bounds, event.position)
        {
            self.start_mouse_selection(position);
            return true;
        }
        false
    }

    #[cfg(feature = "emulator")]
    fn mouse_move(&mut self, bounds: Bounds<Pixels>, event: &MouseMoveEvent) -> bool {
        // Gesture ownership is fixed at mouse-down, not by changing modifiers.
        if self.mouse_selecting {
            return self
                .cell_position_for_pointer(bounds, event.position)
                .is_some_and(|position| self.extend_mouse_selection(position));
        }
        let owned_drag = event
            .pressed_button
            .is_some_and(|button| self.reported_mouse_buttons.contains(&button));
        if owned_drag
            || (self.input_mode.mouse_mode
                && !event.modifiers.shift
                && event.pressed_button.is_none())
        {
            self.report_mouse(
                bounds,
                event.position,
                MouseAction::Motion,
                event.pressed_button.and_then(terminal_mouse_button),
                event.modifiers,
            );
            return true;
        }
        false
    }

    #[cfg(feature = "emulator")]
    fn mouse_up(&mut self, bounds: Bounds<Pixels>, event: &MouseUpEvent) -> bool {
        if let Some(index) = self
            .reported_mouse_buttons
            .iter()
            .position(|button| *button == event.button)
        {
            self.reported_mouse_buttons.remove(index);
            self.report_mouse(
                bounds,
                event.position,
                MouseAction::Release,
                terminal_mouse_button(event.button),
                event.modifiers,
            );
            true
        } else {
            event.button == MouseButton::Left && self.finish_mouse_selection()
        }
    }

    #[cfg(feature = "emulator")]
    fn mouse_wheel(
        &mut self,
        bounds: Bounds<Pixels>,
        event: &gpui::ScrollEvent,
        delta: gpui::Point<Pixels>,
    ) -> bool {
        if !self.input_mode.mouse_mode || event.modifiers.shift || self.has_exited() {
            self.mouse_wheel_remainder = (0.0, 0.0);
            return self.scroll_wheel_by_pixel_delta(f32::from(delta.y));
        }
        let x = self.mouse_wheel_remainder.0 + f32::from(delta.x) / self.cell_width.max(1.0);
        let y = self.mouse_wheel_remainder.1 + f32::from(delta.y) / self.cell_height.max(1.0);
        self.mouse_wheel_remainder = (x.fract(), y.fract());
        for (lines, positive, negative) in [
            (y, TerminalMouseButton::Four, TerminalMouseButton::Five),
            (x, TerminalMouseButton::Seven, TerminalMouseButton::Six),
        ] {
            for _ in 0..lines.trunc().abs() as usize {
                self.report_mouse(
                    bounds,
                    event.position,
                    MouseAction::Press,
                    Some(if lines > 0.0 { positive } else { negative }),
                    event.modifiers,
                );
            }
        }
        // Even protocol-filtered reports belong to the app, not scrollback.
        false
    }

    #[cfg(feature = "emulator")]
    pub fn selected_text(&self) -> Option<String> {
        self.selection_text.clone()
    }

    #[cfg(feature = "emulator")]
    fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_text = None;
        self.mouse_selecting = false;
        self.dirty.mark_all();
    }

    #[cfg(feature = "emulator")]
    fn visible_selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        if !selection.is_active() || self.cols == 0 {
            return None;
        }

        let cols = self.cols as usize;
        let anchor = (selection.anchor.row, selection.anchor.col);
        let head = (selection.head.row, selection.head.col);
        let (start, end) = if anchor <= head {
            (anchor, head)
        } else {
            (head, anchor)
        };
        let start = TerminalCellPosition {
            row: start.0 - self.viewport_top,
            col: start.1,
        };
        let end = TerminalCellPosition {
            row: end.0 - self.viewport_top,
            col: end.1,
        };

        let mut text = String::new();
        for row in start.row.max(0)..=end.row.min(self.grid.len() as isize - 1) {
            let row_start = if row == start.row { start.col } else { 0 };
            let row_end = if row == end.row { end.col } else { cols - 1 };
            let Some(cells) = self.grid.get(row as usize) else {
                continue;
            };

            let line = cells
                .iter()
                .skip(row_start)
                .take(row_end.saturating_sub(row_start) + 1)
                .map(|cell| cell.ch)
                .collect::<String>();
            text.push_str(line.trim_end());
            if row != end.row {
                text.push('\n');
            }
        }

        (!text.is_empty()).then_some(text)
    }

    #[cfg(feature = "emulator")]
    pub fn apply_frame(&mut self, frame: FramePayload) {
        match frame {
            FramePayload::Full(snapshot) => self.set_snapshot(snapshot),
            FramePayload::Diff(diff) => self.apply_diff(diff),
            FramePayload::Raw(_) | FramePayload::OutputComplete => {}
        }
    }

    #[cfg(not(feature = "emulator"))]
    pub fn apply_frame(&mut self, _frame: ()) { /* no-op without emulator */
    }

    #[cfg(feature = "emulator")]
    pub fn has_dirty_rows(&self) -> bool {
        self.dirty.flags.iter().any(|&f| f)
    }

    #[cfg(feature = "emulator")]
    pub fn input_mode(&self) -> TerminalInputMode {
        self.input_mode
    }

    #[cfg(feature = "emulator")]
    fn set_snapshot(&mut self, snapshot: GridSnapshot) {
        if self.selection_epoch != snapshot.selection_epoch
            || self.input_mode.alternate_screen != snapshot.input_mode.alternate_screen
        {
            self.clear_selection();
        }
        self.selection_epoch = snapshot.selection_epoch;
        self.viewport_top = snapshot.history_size as isize - snapshot.display_offset as isize;
        self.cols = snapshot.cols;
        self.rows = snapshot.rows_len;
        self.grid = snapshot.rows;
        self.cursor_row = snapshot.cursor_row;
        self.cursor_col = snapshot.cursor_col;
        self.cursor_visible = snapshot.cursor_visible;
        self.history_size = snapshot.history_size;
        // A frame predating our latest request must not erase pending wheel
        // or scrollbar intent, even after a drag has ended.
        if snapshot.scroll_request_id >= self.scroll_request_id {
            self.display_offset = snapshot.display_offset;
        }
        self.input_mode = snapshot.input_mode;
        self.window_title = snapshot.title.and_then(sanitize_terminal_title);
        self.dirty.resize_and_fill(self.grid.len(), true);
    }

    #[cfg(feature = "emulator")]
    fn apply_diff(&mut self, diff: GridDiff) {
        if self.grid.is_empty() || self.cols == 0 || self.rows == 0 {
            return;
        }
        if self.selection_epoch != diff.selection_epoch {
            self.clear_selection();
            self.selection_epoch = diff.selection_epoch;
        }
        let old_cursor = (self.cursor_row, self.cursor_col, self.cursor_visible);
        self.cursor_row = diff.cursor_row.min(self.rows.saturating_sub(1));
        self.cursor_col = diff.cursor_col.min(self.cols.saturating_sub(1));
        self.cursor_visible = diff.cursor_visible;
        if old_cursor != (self.cursor_row, self.cursor_col, self.cursor_visible) {
            self.dirty.mark(old_cursor.0 as usize);
            self.dirty.mark(self.cursor_row as usize);
        }
        if let Some(delta) = diff.scrolled {
            self.viewport_top += delta as isize;
            let visible_rows = self.grid.len();
            if delta > 0 {
                let d = (delta as usize).min(visible_rows);
                for _ in 0..d {
                    self.grid.remove(0);
                }
                for _ in 0..d {
                    self.grid.push(vec![blank_cell(); self.cols as usize]);
                }
            } else if delta < 0 {
                let d = ((-delta) as usize).min(visible_rows);
                for _ in 0..d {
                    self.grid.pop();
                }
                for _ in 0..d {
                    self.grid.insert(0, vec![blank_cell(); self.cols as usize]);
                }
            }
            self.dirty.mark_all();
        }
        for line in diff.lines {
            let row = line.row as usize;
            if row >= self.grid.len() {
                continue;
            }
            for range in line.ranges {
                let start = range.col as usize;
                let end = (start + range.cells.len()).min(self.grid[row].len());
                for (i, cell) in range.cells.into_iter().enumerate() {
                    if start + i < end {
                        self.grid[row][start + i] = cell;
                    }
                }
            }
            self.dirty.mark(row);
        }
    }

    #[cfg(feature = "emulator")]
    pub fn take_dirty_rows(&mut self) -> Vec<usize> {
        self.dirty.take()
    }

    /// Resets scroll position to bottom (live cursor), snapping back from scrollback.
    /// Returns `true` if the offset actually changed.
    #[cfg(feature = "emulator")]
    pub fn scroll_to_bottom(&mut self) -> bool {
        self.set_display_offset(0)
    }

    #[cfg(feature = "emulator")]
    fn set_display_offset(&mut self, display_offset: usize) -> bool {
        self.set_display_offset_internal(display_offset, true)
    }

    #[cfg(feature = "emulator")]
    fn set_display_offset_internal(
        &mut self,
        display_offset: usize,
        reset_wheel_remainder: bool,
    ) -> bool {
        let new_display_offset = display_offset.min(self.history_size);
        if self.display_offset == new_display_offset {
            if reset_wheel_remainder {
                self.wheel_scroll_remainder = 0.0;
            }
            return false;
        }

        let delta = new_display_offset as i32 - self.display_offset as i32;
        self.display_offset = new_display_offset;
        if reset_wheel_remainder {
            self.wheel_scroll_remainder = 0.0;
        }
        self.send_scroll_delta(delta);
        true
    }

    #[cfg(feature = "emulator")]
    fn scroll_wheel_by_pixel_delta(&mut self, pixel_delta_y: f32) -> bool {
        let cell_h = self.cell_height.max(1.0);
        let raw_lines = self.wheel_scroll_remainder + pixel_delta_y / cell_h;

        if self.should_send_alternate_scroll_input() {
            let whole_lines = raw_lines.trunc() as i32;
            self.wheel_scroll_remainder = raw_lines - whole_lines as f32;

            if whole_lines == 0 {
                return false;
            }

            return self.send_alternate_scroll_input(whole_lines);
        }

        if (raw_lines < 0.0 && self.display_offset == 0)
            || (raw_lines > 0.0 && self.display_offset == self.history_size)
        {
            self.wheel_scroll_remainder = 0.0;
            return false;
        }

        let whole_lines = raw_lines.trunc() as i32;
        self.wheel_scroll_remainder = raw_lines - whole_lines as f32;

        if whole_lines == 0 {
            return false;
        }

        let requested_offset = self.display_offset as i32 + whole_lines;
        if requested_offset < 0 || requested_offset > self.history_size as i32 {
            self.wheel_scroll_remainder = 0.0;
        }

        let new_offset = requested_offset.clamp(0, self.history_size as i32) as usize;
        self.set_display_offset_internal(new_offset, false)
    }

    #[cfg(feature = "emulator")]
    fn should_send_alternate_scroll_input(&self) -> bool {
        self.input_mode.alternate_screen
            && self.input_mode.alternate_scroll
            && !self.input_mode.mouse_mode
    }

    #[cfg(feature = "emulator")]
    fn send_alternate_scroll_input(&self, line_delta: i32) -> bool {
        let Some(tx) = &self.input_tx else {
            return false;
        };

        let sequence: &[u8] = match (line_delta > 0, self.input_mode.application_cursor) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        let line_count = line_delta.unsigned_abs() as usize;
        let mut bytes = Vec::with_capacity(sequence.len() * line_count);
        for _ in 0..line_count {
            bytes.extend_from_slice(sequence);
        }

        tx.send(bytes).is_ok()
    }

    #[cfg(feature = "emulator")]
    fn send_scroll_delta(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }

        let request_id = self.scroll_request_id + 1;
        if let Some(tx) = &self.control_tx
            && tx
                .send(nucleotide_terminal::session::ControlMsg::Scroll { delta, request_id })
                .is_ok()
        {
            self.scroll_request_id = request_id;
        }
    }

    #[cfg(feature = "emulator")]
    pub fn resize_grid(&mut self, cols: u16, rows: u16, cell_metrics: Option<(f32, f32)>) {
        if self.cols != cols || self.rows != rows {
            self.clear_selection();
        }
        let cols_usize = cols.max(1) as usize;
        let rows_usize = rows.max(1) as usize;

        if self.grid.len() > rows_usize {
            self.grid.truncate(rows_usize);
        }
        while self.grid.len() < rows_usize {
            self.grid.push(vec![blank_cell(); cols_usize]);
        }

        for row in &mut self.grid {
            if row.len() > cols_usize {
                row.truncate(cols_usize);
            } else if row.len() < cols_usize {
                row.resize(cols_usize, blank_cell());
            }
        }

        self.cols = cols;
        self.rows = rows;
        self.cursor_row = self.cursor_row.min(rows.saturating_sub(1));
        self.cursor_col = self.cursor_col.min(cols.saturating_sub(1));
        self.dirty.resize_and_fill(self.grid.len(), true);
        if let Some((cw, ch)) = cell_metrics {
            self.cell_width = cw.max(1.0);
            self.cell_height = ch.max(1.0);
        }
    }

    pub fn set_exited(&mut self) {
        self.exited = true;
    }

    pub fn has_exited(&self) -> bool {
        self.exited
    }

    pub fn set_window_title(&mut self, title: impl AsRef<str>) {
        self.window_title = sanitize_terminal_title(title);
    }

    pub fn window_title(&self) -> Option<&str> {
        self.window_title.as_deref()
    }

    pub fn display_title(&self) -> String {
        self.window_title
            .as_deref()
            .unwrap_or(DEFAULT_TERMINAL_TITLE)
            .to_string()
    }

    pub fn set_spawn_failure(&mut self, message: impl Into<String>, details: Vec<String>) {
        self.spawn_failure = Some(TerminalSpawnFailure {
            message: message.into(),
            details,
        });
        self.exited = true;
    }

    pub fn spawn_failure(&self) -> Option<TerminalSpawnFailure> {
        self.spawn_failure.clone()
    }

    pub fn has_spawn_failure(&self) -> bool {
        self.spawn_failure.is_some()
    }
}

#[cfg(feature = "emulator")]
fn blank_cell() -> Cell {
    Cell {
        ch: ' ',
        fg: DEFAULT_FOREGROUND,
        bg: DEFAULT_BACKGROUND,
        bold: false,
        italic: false,
        underline: false,
        inverse: false,
    }
}

#[cfg(feature = "emulator")]
fn terminal_mouse_button(button: MouseButton) -> Option<TerminalMouseButton> {
    match button {
        MouseButton::Left => Some(TerminalMouseButton::Left),
        MouseButton::Middle => Some(TerminalMouseButton::Middle),
        MouseButton::Right => Some(TerminalMouseButton::Right),
        _ => None,
    }
}

/// Bridges the terminal's line-based scrollback to the pixel-based `ScrollableHandle` trait.
#[cfg(feature = "emulator")]
#[derive(Debug)]
pub struct TerminalScrollHandle {
    model: Arc<Mutex<TerminalViewModel>>,
}

#[cfg(feature = "emulator")]
impl nucleotide_ui::scrollbar::ScrollableHandle for TerminalScrollHandle {
    fn line_step(&self, _axis: gpui::Axis, _window: &gpui::Window) -> gpui::Pixels {
        gpui::px(lock_or_recover(self.model.as_ref()).cell_height.max(1.0))
    }

    fn max_offset(&self) -> gpui::Size<gpui::Pixels> {
        let guard = lock_or_recover(self.model.as_ref());
        let max_y = guard.history_size as f32 * guard.cell_height.max(1.0);
        gpui::Size {
            width: gpui::px(0.0),
            height: gpui::px(max_y),
        }
    }

    fn offset(&self) -> gpui::Point<gpui::Pixels> {
        let guard = lock_or_recover(self.model.as_ref());
        // display_offset=0 → at bottom (live) → most scrolled → offset = -max
        // display_offset=history_size → at top → not scrolled → offset = 0
        let scrolled_lines = guard.history_size.saturating_sub(guard.display_offset) as f32;
        let y = -(scrolled_lines * guard.cell_height.max(1.0));
        gpui::Point {
            x: gpui::px(0.0),
            y: gpui::px(y),
        }
    }

    fn set_offset(&self, point: gpui::Point<gpui::Pixels>) {
        let mut guard = lock_or_recover(self.model.as_ref());
        let cell_h = guard.cell_height.max(1.0);
        let history = guard.history_size;
        let max_y = history as f32 * cell_h;
        let clamped_y = f32::from(point.y).clamp(-max_y, 0.0);
        // Convert pixel offset back to display_offset
        // offset.y is negative; abs gives pixels scrolled from top.
        let scrolled_lines = (clamped_y.abs() / cell_h).round() as usize;
        let new_display_offset = history.saturating_sub(scrolled_lines);
        guard.set_display_offset(new_display_offset);
    }

    fn viewport(&self) -> gpui::Bounds<gpui::Pixels> {
        let guard = lock_or_recover(self.model.as_ref());
        let h = guard.rows as f32 * guard.cell_height.max(1.0);
        let w = guard.cols as f32 * guard.cell_width.max(1.0);
        gpui::Bounds::new(
            gpui::Point {
                x: gpui::px(0.0),
                y: gpui::px(0.0),
            },
            gpui::Size {
                width: gpui::px(w),
                height: gpui::px(h),
            },
        )
    }
}

/// A simple GPUI component that renders a TerminalViewModel as text lines.
pub struct TerminalView {
    pub model: Arc<Mutex<TerminalViewModel>>,
    focus: FocusHandle,
    #[cfg(feature = "emulator")]
    rows: Vec<gpui::Entity<TerminalRowView>>,
    #[cfg(feature = "emulator")]
    scrollbar_state: Option<ScrollbarState>,
}

impl TerminalView {
    pub fn new(
        model: Arc<Mutex<TerminalViewModel>>,
        focus: FocusHandle,
        #[allow(unused)] cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(feature = "emulator")]
        let scrollbar_state = {
            let handle = TerminalScrollHandle {
                model: model.clone(),
            };
            Some(ScrollbarState::new(handle))
        };

        // Poll for background frame and failure updates. Runtime workers update
        // the view model on background threads with no access to GPUI.
        {
            cx.spawn(async move |this, cx| {
                let mut last_terminal_state = (false, false);
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(32))
                        .await;
                    // Check the weak view on every tick, even while idle, so
                    // dropping the view also stops its polling task.
                    if this
                        .update(cx, |view, cx| {
                            let has_updates = {
                                let guard = lock_or_recover(view.model.as_ref());
                                let terminal_state =
                                    (guard.has_exited(), guard.has_spawn_failure());
                                let state_changed = terminal_state != last_terminal_state;
                                last_terminal_state = terminal_state;
                                #[cfg(feature = "emulator")]
                                {
                                    // Failure rendering doesn't consume grid dirtiness.
                                    state_changed || (!terminal_state.1 && guard.has_dirty_rows())
                                }
                                #[cfg(not(feature = "emulator"))]
                                {
                                    state_changed
                                }
                            };
                            if has_updates {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }

        Self {
            model,
            focus,
            #[cfg(feature = "emulator")]
            rows: Vec::new(),
            #[cfg(feature = "emulator")]
            scrollbar_state,
        }
    }

    #[cfg(feature = "emulator")]
    fn copy(
        &mut self,
        _: &nucleotide_ui::actions::text_input::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = lock_or_recover(&self.model).selected_text() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    #[cfg(feature = "emulator")]
    fn paste(
        &mut self,
        _: &nucleotide_ui::actions::text_input::Paste,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let mut model = lock_or_recover(&self.model);
            if !model.has_exited()
                && let Some(tx) = model.control_tx.clone()
            {
                model.scroll_to_bottom();
                let _ = tx.send(nucleotide_terminal::session::ControlMsg::Paste(text));
            }
        }
    }
}

impl gpui::Focusable for TerminalView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = _cx.theme();
        let tokens = &theme.tokens;
        let default_bg = tokens.editor.background;
        let default_fg = tokens.editor.text_primary;
        let failure = { lock_or_recover(self.model.as_ref()).spawn_failure() };

        if let Some(failure) = failure {
            let focus = self.focus.clone();
            let mut failure_content = div()
                .flex()
                .flex_col()
                .size_full()
                .overflow_hidden()
                .bg(default_bg)
                .text_color(default_fg)
                .p_3()
                .gap_2()
                .text_size(tokens.sizes.text_sm)
                .track_focus(&self.focus)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    focus.focus(window, cx);
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.editor.error)
                        .child(failure.message),
                );

            for detail in failure.details {
                failure_content = failure_content.child(
                    div()
                        .font_family("monospace")
                        .text_size(tokens.sizes.text_xs)
                        .text_color(tokens.chrome.text_chrome_secondary)
                        .child(detail),
                );
            }

            return failure_content;
        }

        // Terminal content column (flex_1 so scrollbar gets space)
        let mut content = div()
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .flex_1()
            .min_w(gpui::px(0.0))
            .min_h(gpui::px(0.0))
            .overflow_hidden()
            .bg(default_bg)
            .text_color(default_fg)
            .text_size(tokens.sizes.text_md);

        // Apply editor font configuration (family/size/weight) to match the editor
        let editor_font = _cx.global::<nucleotide_types::EditorFontConfig>();
        content = content
            .font_family(editor_font.family.clone())
            .text_size(gpui::px(editor_font.size))
            .font_weight(editor_font.weight.into());

        // Render
        #[cfg(feature = "emulator")]
        {
            let rows_len = { lock_or_recover(self.model.as_ref()).grid.len() };

            // Ensure we have the right number of row entities
            if self.rows.len() != rows_len {
                // Recreate the full set if length changes materially (e.g., resize)
                self.rows.clear();
                for row_index in 0..rows_len {
                    let model = self.model.clone();
                    let row_ent =
                        _cx.new(move |_cx| TerminalRowView::new(model.clone(), row_index));
                    self.rows.push(row_ent);
                }
            }

            // Take dirty rows and update only those
            let dirty_rows = { lock_or_recover(self.model.as_ref()).take_dirty_rows() };
            for idx in dirty_rows {
                if let Some(ent) = self.rows.get(idx) {
                    ent.update(_cx, |row, cx| row.mark_dirty(cx));
                }
            }

            // Mount all row entities
            for row_ent in &self.rows {
                content = content.child(row_ent.clone());
            }
        }

        #[cfg(not(feature = "emulator"))]
        {
            // No emulator: show a placeholder with correct styling
            content = content.child(div().child("Terminal emulator disabled"));
        }

        // Wrap content + scrollbar in a horizontal flex container
        #[cfg(feature = "emulator")]
        let wrapper = {
            // Add scroll wheel support (requires an id for interactive element)
            let scroll_model = self.model.clone();
            let content_bounds = Rc::new(LayoutCell::new(None::<Bounds<Pixels>>));
            let scroll_bounds = content_bounds.clone();
            let interactive_content =
                content
                    .id("terminal-content")
                    .on_scroll(move |event, window, cx| {
                        let mut guard = lock_or_recover(scroll_model.as_ref());
                        let Some(bounds) = scroll_bounds.get() else {
                            return;
                        };
                        if guard.mouse_wheel(
                            bounds,
                            event,
                            event.delta.pixel_delta(window.line_height()),
                        ) {
                            window.refresh();
                        }
                        cx.stop_propagation();
                    });

            let selection_model = self.model.clone();
            let mouse_down_bounds = Rc::clone(&content_bounds);
            let focus = self.focus.clone();
            let interactive_content = interactive_content.on_any_mouse_down(_cx.listener(
                move |_, event: &MouseDownEvent, window, cx| {
                    let Some(bounds) = mouse_down_bounds.get() else {
                        return;
                    };
                    focus.focus(window, cx);
                    let mut model = lock_or_recover(selection_model.as_ref());
                    if model.mouse_down(bounds, event) {
                        cx.notify();
                        cx.stop_propagation();
                    }
                },
            ));

            let selection_model = self.model.clone();
            let mouse_move_bounds = Rc::clone(&content_bounds);
            let interactive_content = interactive_content.on_mouse_move(_cx.listener(
                move |_, event: &MouseMoveEvent, _window, cx| {
                    let Some(bounds) = mouse_move_bounds.get() else {
                        return;
                    };
                    let mut model = lock_or_recover(selection_model.as_ref());
                    if model.mouse_move(bounds, event) {
                        cx.notify();
                        cx.stop_propagation();
                    }
                },
            ));

            let mut interactive_content = interactive_content;
            for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
                let selection_model = self.model.clone();
                let mouse_up_bounds = content_bounds.clone();
                let release =
                    move |event: &MouseUpEvent, _window: &mut Window, cx: &mut gpui::App| {
                        if let Some(bounds) = mouse_up_bounds.get()
                            && lock_or_recover(selection_model.as_ref()).mouse_up(bounds, event)
                        {
                            cx.stop_propagation();
                        }
                    };
                interactive_content = interactive_content
                    .on_mouse_up(button, release.clone())
                    .on_mouse_up_out(button, release);
            }
            div()
                .relative()
                .size_full()
                .min_h(gpui::px(0.0))
                .overflow_hidden()
                .bg(default_bg)
                .track_focus(&self.focus)
                .on_action(_cx.listener(Self::copy))
                .on_action(_cx.listener(Self::paste))
                .on_key_down(
                    _cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                        use nucleotide_ui::actions::text_input::{Copy, Paste};
                        let key = &event.keystroke.key;
                        let mods = event.keystroke.modifiers;
                        let clipboard_modifier =
                            !mods.alt && (mods.platform || (mods.control && mods.shift));
                        if clipboard_modifier && key.eq_ignore_ascii_case("c") {
                            view.copy(&Copy, window, cx);
                        } else if (clipboard_modifier && key.eq_ignore_ascii_case("v"))
                            || (mods.shift && !mods.control && !mods.alt && key == "insert")
                        {
                            view.paste(&Paste, window, cx);
                        } else {
                            // In particular, Ctrl+C must still reach the PTY.
                            return;
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_children_prepainted({
                    let content_bounds = Rc::clone(&content_bounds);
                    move |bounds, _window, _cx| {
                        content_bounds.set(bounds.into_iter().next());
                    }
                })
                .child(interactive_content)
                .when_some(
                    self.scrollbar_state
                        .as_ref()
                        .and_then(|state| Scrollbar::vertical(state.clone())),
                    |container, scrollbar| {
                        container.child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .bottom_0()
                                .w(SCROLLBAR_THICKNESS)
                                .child(scrollbar),
                        )
                    },
                )
        };
        #[cfg(not(feature = "emulator"))]
        let wrapper = div()
            .flex()
            .flex_row()
            .size_full()
            .bg(default_bg)
            .track_focus(&self.focus)
            .child(content);

        wrapper
    }
}

#[cfg(feature = "emulator")]
const RGB_COLOR_MAX: u32 = 0x00ff_ffff;

#[cfg(feature = "emulator")]
#[derive(Debug, Clone, Copy)]
struct TerminalAnsiPalette {
    default_foreground: Hsla,
    default_background: Hsla,
    colors: [Hsla; 16],
}

#[cfg(feature = "emulator")]
impl TerminalAnsiPalette {
    fn from_tokens(tokens: &DesignTokens) -> Self {
        let default_background = Self::opaque(tokens.editor.background);
        let default_foreground =
            Self::ensure_readable(default_background, tokens.editor.text_primary);
        let is_dark = ColorTheory::relative_luminance(default_background) < 0.5;
        let neutral_saturation = default_background.s * 0.2;

        let black_seed = hsla(
            default_background.h,
            neutral_saturation,
            if is_dark { 0.32 } else { 0.08 },
            1.0,
        );
        let bright_black_seed = hsla(
            default_background.h,
            neutral_saturation,
            if is_dark { 0.48 } else { 0.28 },
            1.0,
        );
        let white_seed = hsla(
            default_background.h,
            neutral_saturation,
            if is_dark { 0.84 } else { 0.36 },
            1.0,
        );

        let red = Self::ensure_readable(default_background, tokens.editor.error);
        let green = Self::ensure_readable(default_background, tokens.editor.success);
        let yellow = Self::ensure_readable(default_background, tokens.editor.warning);
        let blue_seed =
            ColorTheory::mix_oklch(tokens.chrome.primary, tokens.editor.focus_ring, 0.25);
        let blue = Self::ensure_readable(default_background, blue_seed);
        let magenta_seed = ColorTheory::mix_oklch(tokens.editor.error, blue, 0.55);
        let magenta = Self::ensure_readable(default_background, magenta_seed);
        let cyan_seed = ColorTheory::mix_oklch(tokens.editor.success, blue, 0.50);
        let cyan = Self::ensure_readable(default_background, cyan_seed);

        let colors = [
            Self::ensure_readable(default_background, black_seed),
            red,
            green,
            yellow,
            blue,
            magenta,
            cyan,
            Self::ensure_readable(default_background, white_seed),
            Self::ensure_readable(default_background, bright_black_seed),
            Self::bright_variant(default_background, red, is_dark),
            Self::bright_variant(default_background, green, is_dark),
            Self::bright_variant(default_background, yellow, is_dark),
            Self::bright_variant(default_background, blue, is_dark),
            Self::bright_variant(default_background, magenta, is_dark),
            Self::bright_variant(default_background, cyan, is_dark),
            Self::ensure_readable(default_background, default_foreground),
        ];

        Self {
            default_foreground,
            default_background,
            colors,
        }
    }

    fn foreground_for_code(self, color: u32) -> Hsla {
        if color == DEFAULT_FOREGROUND {
            self.default_foreground
        } else if color == DEFAULT_BACKGROUND {
            self.default_background
        } else if let Some(index) = ansi_color_index(color) {
            self.colors[index]
        } else if color <= RGB_COLOR_MAX {
            rgb(color).into()
        } else {
            self.default_foreground
        }
    }

    fn background_for_code(self, color: u32) -> Option<Hsla> {
        if color == DEFAULT_BACKGROUND {
            None
        } else if color == DEFAULT_FOREGROUND {
            Some(self.default_foreground)
        } else if let Some(index) = ansi_color_index(color) {
            Some(self.colors[index])
        } else if color <= RGB_COLOR_MAX {
            Some(rgb(color).into())
        } else {
            None
        }
    }

    fn ensure_readable(background: Hsla, color: Hsla) -> Hsla {
        ColorTheory::ensure_contrast(background, Self::opaque(color), ContrastRatios::AA_NORMAL)
    }

    fn bright_variant(background: Hsla, color: Hsla, is_dark: bool) -> Hsla {
        let delta = if is_dark { 0.10 } else { -0.10 };
        Self::ensure_readable(
            background,
            ColorTheory::adjust_oklab_lightness(color, delta),
        )
    }

    fn opaque(color: Hsla) -> Hsla {
        hsla(color.h, color.s, color.l, 1.0)
    }
}

#[cfg(all(test, feature = "emulator"))]
mod tests {
    use super::*;
    use gpui::{App, MouseButton, TestAppContext, point, px};
    use nucleotide_terminal::frame::ansi_color;
    use nucleotide_ui::scrollbar::ScrollableHandle;

    fn install_test_globals(cx: &mut App) {
        cx.set_global(nucleotide_ui::Theme::from_tokens(DesignTokens::dark()));
        cx.set_global(nucleotide_types::EditorFontConfig {
            family: "monospace".to_string(),
            size: 14.0,
            weight: nucleotide_types::FontWeight::Normal,
            line_height: 20.0,
            ligatures: None,
        });
    }

    #[gpui::test]
    fn terminal_surface_focuses_before_consuming_selection_click(cx: &mut TestAppContext) {
        cx.update(install_test_globals);

        let mut model = TerminalViewModel::new(TerminalId(1));
        model.set_snapshot(GridSnapshot {
            rows: vec![
                "abc"
                    .chars()
                    .map(|ch| Cell { ch, ..blank_cell() })
                    .collect(),
            ],
            cols: 3,
            rows_len: 1,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            title: None,
            history_size: 0,
            display_offset: 0,
            scroll_request_id: 0,
            selection_epoch: 0,
            input_mode: TerminalInputMode::default(),
        });
        model.cell_width = 8.0;
        model.cell_height = 20.0;
        let model = Arc::new(Mutex::new(model));

        let (view, cx) = cx.add_window_view(|_, cx| {
            let focus = cx.focus_handle();
            TerminalView::new(model.clone(), focus, cx)
        });

        cx.update(|window, cx| {
            assert!(!view.read(cx).focus.is_focused(window));
        });

        let notifications = Rc::new(LayoutCell::new(0));
        let _subscription = cx.update(|_, cx| {
            cx.observe(&view, {
                let notifications = notifications.clone();
                move |_, _| notifications.set(notifications.get() + 1)
            })
        });

        cx.simulate_mouse_down(
            point(px(4.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );

        cx.update(|window, cx| {
            assert!(view.read(cx).focus.is_focused(window));
            assert!(lock_or_recover(model.as_ref()).mouse_selecting);
        });
        assert_eq!(
            notifications.get(),
            1,
            "selection start must repaint immediately"
        );

        cx.simulate_mouse_move(
            point(px(20.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        assert_eq!(
            lock_or_recover(model.as_ref()).selected_text().as_deref(),
            Some("abc")
        );
        assert_eq!(
            notifications.get(),
            2,
            "selection drag must repaint without a timer tick"
        );

        cx.simulate_mouse_move(
            point(px(21.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        assert_eq!(
            notifications.get(),
            2,
            "moving within the same cell is unchanged"
        );

        cx.simulate_mouse_up(
            point(px(21.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_down(
            point(px(12.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        assert!(lock_or_recover(model.as_ref()).selected_text().is_none());
        assert_eq!(
            notifications.get(),
            3,
            "clearing the selection must repaint immediately"
        );
    }

    #[gpui::test]
    fn terminal_clipboard_actions_and_shortcuts_target_the_focused_surface(
        cx: &mut TestAppContext,
    ) {
        use nucleotide_terminal::session::ControlMsg;
        use nucleotide_ui::actions::text_input::{Copy, Paste};
        cx.update(install_test_globals);
        let mut model = TerminalViewModel::new(TerminalId(20));
        model.resize_grid(4, 1, Some((8.0, 20.0)));
        for (cell, ch) in model.grid[0].iter_mut().zip("abcd".chars()) {
            cell.ch = ch;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        model.set_control_sender(tx);
        let model = Arc::new(Mutex::new(model));
        let (view, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));
        cx.simulate_mouse_down(
            point(px(12.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_move(
            point(px(28.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_up(
            point(px(28.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.update(|window, cx| {
            view.read(cx)
                .focus
                .clone()
                .dispatch_action(&Copy, window, cx)
        });
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("bcd")
        );
        cx.update(|window, cx| {
            view.read(cx)
                .focus
                .clone()
                .dispatch_action(&Paste, window, cx)
        });
        assert!(matches!(rx.try_recv(), Ok(ControlMsg::Paste(text)) if text == "bcd"));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("changed".into()));
        cx.simulate_keystrokes("ctrl-c");
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("changed")
        );
        cx.simulate_keystrokes("ctrl-shift-c ctrl-shift-v shift-insert");
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("bcd")
        );
        for _ in 0..2 {
            assert!(matches!(rx.try_recv(), Ok(ControlMsg::Paste(text)) if text == "bcd"));
        }
        lock_or_recover(&model).set_exited();
        cx.simulate_keystrokes("ctrl-shift-v");
        assert!(rx.try_recv().is_err());
    }

    #[gpui::test]
    fn terminal_mouse_tracking_reports_wire_input_and_preserves_local_override(
        cx: &mut TestAppContext,
    ) {
        use nucleotide_terminal::{engine::Engine, session::ControlMsg};
        use std::io::Write;
        struct Capture(Arc<Mutex<Vec<u8>>>);
        impl Write for Capture {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        cx.update(install_test_globals);
        let output = Arc::new(Mutex::new(Vec::new()));
        let writer: Box<dyn Write + Send> = Box::new(Capture(output.clone()));
        let mut engine = Engine::new(8, 2, Some(Arc::new(Mutex::new(Some(writer)))));
        engine.feed_bytes(b"abcdef\r\nsecond\r\nthird\x1b[?1002h\x1b[?1006h");
        let mut model = TerminalViewModel::new(TerminalId(24));
        model.apply_frame(engine.take_frame().unwrap());
        model.resize_grid(8, 2, Some((9.25, 20.0)));
        let (tx, rx) = std::sync::mpsc::channel();
        model.set_control_sender(tx);
        let model = Arc::new(Mutex::new(model));
        let (_, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));
        let drain = |engine: &mut Engine| {
            for command in rx.try_iter() {
                match command {
                    ControlMsg::Mouse(input) => engine.mouse_input(input),
                    ControlMsg::Scroll { delta, request_id } => {
                        engine.scroll_display(delta, request_id)
                    }
                    _ => panic!("unexpected input"),
                }
            }
            std::mem::take(&mut *output.lock().unwrap())
        };
        let start = point(px(12.0), px(10.0));
        let end = point(px(28.0), px(30.0));
        cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::control());
        cx.simulate_mouse_move(end, MouseButton::Left, gpui::Modifiers::shift());
        cx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::shift());
        assert_eq!(
            drain(&mut engine),
            b"\x1b[<16;2;1M\x1b[<36;4;2M\x1b[<4;4;2m"
        );
        assert!(lock_or_recover(&model).selected_text().is_none());
        // Shift-started local selection stays local when Shift is released.
        cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::shift());
        cx.simulate_mouse_move(
            point(px(28.0), px(10.0)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(
            lock_or_recover(&model).selected_text().as_deref(),
            Some("eco")
        );
        assert!(drain(&mut engine).is_empty());
        for button in [MouseButton::Middle, MouseButton::Right] {
            cx.simulate_mouse_down(start, button, gpui::Modifiers::none());
            cx.simulate_mouse_up(point(px(2000.0), px(10.0)), button, gpui::Modifiers::none());
        }
        assert_eq!(
            drain(&mut engine),
            b"\x1b[<1;2;1M\x1b[<1;8;1m\x1b[<2;2;1M\x1b[<2;8;1m"
        );
        cx.simulate_event(gpui::ScrollEvent {
            position: start,
            delta: gpui::ScrollDelta::Pixels(point(px(-9.25), px(40.0))),
            ..Default::default()
        });
        assert_eq!(
            drain(&mut engine),
            b"\x1b[<64;2;1M\x1b[<64;2;1M\x1b[<66;2;1M"
        );
        assert_eq!(lock_or_recover(&model).display_offset, 0);
        for (mode, expected) in [
            (&b"\x1b[?1002l\x1b[?1000h"[..], &b""[..]),
            (&b"\x1b[?1003h"[..], &b"\x1b[<35;2;1M"[..]),
        ] {
            engine.feed_bytes(mode);
            lock_or_recover(&model).apply_frame(engine.take_frame().unwrap());
            cx.refresh().unwrap();
            cx.simulate_mouse_move(start, None, gpui::Modifiers::none());
            assert_eq!(drain(&mut engine), expected);
        }
        cx.simulate_event(gpui::ScrollEvent {
            position: start,
            modifiers: gpui::Modifiers::shift(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(20.0))),
            ..Default::default()
        });
        assert!(drain(&mut engine).is_empty());
        assert_eq!(lock_or_recover(&model).display_offset, 1);
        // Let the negotiated encoder choose legacy, UTF-8, URXVT, and pixel formats.
        for (mode, expected) in [
            (&b"\x1bc\x1b[?9h"[..], &b"\x1b[M \"!"[..]),
            (
                &b"\x1bc\x1b[?1000h\x1b[?1005h"[..],
                &b"\x1b[M \"!\x1b[M#\"!"[..],
            ),
            (
                &b"\x1bc\x1b[?1000h\x1b[?1015h"[..],
                &b"\x1b[32;2;1M\x1b[35;2;1M"[..],
            ),
            (
                &b"\x1bc\x1b[?1000h\x1b[?1016h"[..],
                &b"\x1b[<0;12;10M\x1b[<0;12;10m"[..],
            ),
        ] {
            engine.feed_bytes(mode);
            lock_or_recover(&model).apply_frame(engine.take_frame().unwrap());
            cx.refresh().unwrap();
            cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_mouse_up(start, MouseButton::Left, gpui::Modifiers::none());
            assert_eq!(drain(&mut engine), expected);
        }
    }

    #[gpui::test]
    fn terminal_consumes_mouse_up_only_for_its_own_selection(cx: &mut TestAppContext) {
        struct ReleaseHost {
            terminal: gpui::Entity<TerminalView>,
            releases: Rc<LayoutCell<usize>>,
        }

        impl Render for ReleaseHost {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let releases = self.releases.clone();
                div()
                    .flex()
                    .w(px(200.0))
                    .h(px(100.0))
                    .on_mouse_up(MouseButton::Left, move |_, _, _| {
                        releases.set(releases.get() + 1);
                    })
                    .child(div().w(px(100.0)).h_full().child(self.terminal.clone()))
                    .child(div().w(px(100.0)).h_full())
            }
        }

        cx.update(install_test_globals);
        let model = Arc::new(Mutex::new(TerminalViewModel::new(TerminalId(2))));
        lock_or_recover(&model).resize_grid(10, 2, Some((8.0, 20.0)));
        let releases = Rc::new(LayoutCell::new(0));
        let (_, cx) = cx.add_window_view(|_, cx| ReleaseHost {
            terminal: cx.new(|cx| TerminalView::new(model.clone(), cx.focus_handle(), cx)),
            releases: releases.clone(),
        });
        let inside = point(px(4.0), px(10.0));
        let outside = point(px(150.0), px(10.0));

        // A foreign drag can end outside or inside the terminal without starting a selection.
        for (position, expected) in [(outside, 1), (inside, 2)] {
            cx.simulate_mouse_down(outside, MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_mouse_up(position, MouseButton::Left, gpui::Modifiers::none());
            assert_eq!(
                releases.get(),
                expected,
                "unrelated mouse-up must reach its owner"
            );
            assert!(!lock_or_recover(&model).mouse_selecting);
        }

        // The terminal still consumes its own selection release, including outside its bounds.
        for position in [outside, inside] {
            cx.simulate_mouse_down(inside, MouseButton::Left, gpui::Modifiers::none());
            assert!(lock_or_recover(&model).mouse_selecting);
            cx.simulate_mouse_up(position, MouseButton::Left, gpui::Modifiers::none());
            assert!(!lock_or_recover(&model).mouse_selecting);
            assert_eq!(
                releases.get(),
                2,
                "selection mouse-up belongs to the terminal"
            );
        }
    }

    fn scroll_model(history_size: usize, display_offset: usize) -> Arc<Mutex<TerminalViewModel>> {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.history_size = history_size;
        model.display_offset = display_offset;
        model.cell_height = 10.0;
        model.cell_width = 8.0;
        model.rows = 24;
        model.cols = 80;
        Arc::new(Mutex::new(model))
    }

    #[test]
    fn terminal_scrollbar_maps_live_bottom_to_track_end() {
        let model = scroll_model(100, 0);
        let handle = TerminalScrollHandle {
            model: model.clone(),
        };

        assert_eq!(handle.max_offset().height, px(1000.0));
        assert_eq!(handle.offset().y, px(-1000.0));

        handle.set_offset(point(px(0.0), px(0.0)));
        assert_eq!(model.lock().unwrap().display_offset, 100);

        handle.set_offset(point(px(0.0), px(-1000.0)));
        assert_eq!(model.lock().unwrap().display_offset, 0);
    }

    #[test]
    fn terminal_scrollbar_clamps_offsets_to_scrollback_bounds() {
        let model = scroll_model(20, 10);
        let handle = TerminalScrollHandle {
            model: model.clone(),
        };

        handle.set_offset(point(px(0.0), px(50.0)));
        assert_eq!(model.lock().unwrap().display_offset, 20);

        handle.set_offset(point(px(0.0), px(-250.0)));
        assert_eq!(model.lock().unwrap().display_offset, 0);
    }

    #[test]
    fn terminal_wheel_scroll_accumulates_fractional_lines() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.history_size = 10;
        model.cell_height = 20.0;

        assert!(!model.scroll_wheel_by_pixel_delta(8.0));
        assert_eq!(model.display_offset, 0);

        assert!(!model.scroll_wheel_by_pixel_delta(8.0));
        assert_eq!(model.display_offset, 0);

        assert!(model.scroll_wheel_by_pixel_delta(8.0));
        assert_eq!(model.display_offset, 1);
        assert!((model.wheel_scroll_remainder - 0.2).abs() < 0.0001);
    }

    #[test]
    fn terminal_wheel_scroll_sends_positive_delta_for_scrollback() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        let (tx, rx) = std::sync::mpsc::channel();
        model.set_control_sender(tx);
        model.history_size = 10;
        model.cell_height = 20.0;

        assert!(model.scroll_wheel_by_pixel_delta(20.0));
        assert_eq!(model.display_offset, 1);

        let Ok(nucleotide_terminal::session::ControlMsg::Scroll { delta, .. }) = rx.try_recv()
        else {
            panic!("expected scroll control message");
        };
        assert_eq!(delta, 1);
    }

    #[test]
    fn stale_frames_do_not_discard_reverse_scroll_or_completed_drag_intent() {
        use nucleotide_terminal::{engine::Engine, session::ControlMsg};
        for scrollbar in [false, true] {
            let mut engine = Engine::new(8, 2, None);
            engine.feed_bytes(b"one\r\ntwo\r\nthree\r\nfour");
            let stale = engine.take_frame().unwrap();
            let mut model = TerminalViewModel::new(TerminalId(21));
            model.cell_height = 20.0;
            model.apply_frame(stale.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            model.set_control_sender(tx);
            if scrollbar {
                assert!(model.set_display_offset(2));
            } else {
                assert!(model.scroll_wheel_by_pixel_delta(40.0));
            }
            model.apply_frame(stale);
            assert_eq!(model.display_offset, 2);
            assert!(model.scroll_wheel_by_pixel_delta(-40.0));
            assert_eq!(model.display_offset, 0);
            for expected_delta in [2, -2] {
                let ControlMsg::Scroll { delta, request_id } = rx.try_recv().unwrap() else {
                    panic!("missing scroll")
                };
                assert_eq!(delta, expected_delta);
                engine.scroll_display(delta, request_id);
                model.apply_frame(engine.take_frame().unwrap());
                assert_eq!(
                    model.display_offset, 0,
                    "older acknowledgement must not overwrite newer intent"
                );
            }
            assert_eq!(model.viewport_top, 2);
        }
    }

    #[test]
    fn terminal_wheel_scroll_discards_remainder_at_edges() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.history_size = 10;
        model.cell_height = 20.0;

        assert!(!model.scroll_wheel_by_pixel_delta(-12.0));
        assert_eq!(model.display_offset, 0);
        assert_eq!(model.wheel_scroll_remainder, 0.0);

        assert!(!model.scroll_wheel_by_pixel_delta(12.0));
        assert_eq!(model.display_offset, 0);

        assert!(model.scroll_wheel_by_pixel_delta(12.0));
        assert_eq!(model.display_offset, 1);
    }

    #[test]
    fn terminal_alternate_scroll_sends_arrow_input_instead_of_scrollback() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        let (tx, rx) = std::sync::mpsc::channel();
        model.set_input_sender(tx);
        model.cell_height = 10.0;
        model.input_mode = TerminalInputMode {
            alternate_screen: true,
            alternate_scroll: true,
            ..TerminalInputMode::default()
        };

        assert!(model.scroll_wheel_by_pixel_delta(10.0));
        assert_eq!(model.display_offset, 0);
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[A".to_vec());
    }

    #[test]
    fn terminal_clear_input_sender_closes_direct_input_channel() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        let (tx, rx) = std::sync::mpsc::channel();

        model.set_input_sender(tx);
        model.clear_input_sender();

        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn terminal_diff_scroll_marks_visible_rows_dirty() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.resize_grid(4, 3, Some((8.0, 16.0)));
        model.take_dirty_rows();

        model.apply_frame(FramePayload::Diff(GridDiff {
            lines: Vec::new(),
            scrolled: Some(1),
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            selection_epoch: 0,
        }));

        assert_eq!(model.take_dirty_rows(), vec![0, 1, 2]);
    }

    #[test]
    fn terminal_cursor_only_diffs_dirty_old_and_new_rows() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.resize_grid(5, 4, Some((8.0, 16.0)));
        model.take_dirty_rows();

        for (row, col, expected_rows) in [
            (2, 3, vec![0, 2]),
            (2, 1, vec![2]),
            (2, 1, vec![]),
            (u16::MAX, u16::MAX, vec![2, 3]),
            (u16::MAX, u16::MAX, vec![]),
            (1, 0, vec![1, 3]),
        ] {
            model.apply_frame(FramePayload::Diff(GridDiff {
                lines: Vec::new(),
                scrolled: None,
                cursor_row: row,
                cursor_col: col,
                cursor_visible: true,
                selection_epoch: 0,
            }));
            assert_eq!(
                model.take_dirty_rows(),
                expected_rows,
                "cursor to ({row}, {col})"
            );
        }
    }

    #[test]
    fn terminal_diff_scroll_clamps_delta_to_visible_rows() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.resize_grid(4, 3, Some((8.0, 16.0)));
        model.take_dirty_rows();

        model.apply_frame(FramePayload::Diff(GridDiff {
            lines: Vec::new(),
            scrolled: Some(8),
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            selection_epoch: 0,
        }));

        assert_eq!(model.grid.len(), 3);
        assert_eq!(model.take_dirty_rows(), vec![0, 1, 2]);
    }

    #[test]
    fn derived_ansi_palette_meets_contrast_for_light_and_dark_themes() {
        for tokens in [DesignTokens::light(), DesignTokens::dark()] {
            let palette = TerminalAnsiPalette::from_tokens(&tokens);

            for (index, color) in palette.colors.iter().copied().enumerate() {
                let contrast = ColorTheory::contrast_ratio(palette.default_background, color);
                assert!(
                    contrast >= ContrastRatios::AA_NORMAL,
                    "ANSI colour {index} contrast {contrast:.2} is below AA"
                );
            }
        }
    }

    #[test]
    fn derived_ansi_palette_tracks_theme_semantic_hues() {
        let tokens = DesignTokens::dark();
        let palette = TerminalAnsiPalette::from_tokens(&tokens);

        assert!(hue_distance(palette.colors[1], tokens.editor.error) < 0.08);
        assert!(hue_distance(palette.colors[2], tokens.editor.success) < 0.08);
        assert!(hue_distance(palette.colors[3], tokens.editor.warning) < 0.08);
    }

    #[test]
    fn ansi_markers_map_to_palette_without_remapping_truecolor() {
        let palette = TerminalAnsiPalette::from_tokens(&DesignTokens::dark());
        let ansi_red = palette.foreground_for_code(ansi_color(1));
        let truecolor_red = palette.foreground_for_code(0xcc0000);
        let expected_truecolor_red: Hsla = rgb(0xcc0000).into();

        assert_eq!(ansi_red, palette.colors[1]);
        assert_eq!(truecolor_red, expected_truecolor_red);
        assert_ne!(ansi_red, truecolor_red);
        assert_eq!(
            palette.background_for_code(ansi_color(4)),
            Some(palette.colors[4])
        );
        assert_eq!(palette.background_for_code(DEFAULT_BACKGROUND), None);
    }

    #[test]
    fn terminal_mouse_selection_returns_text_across_rows() {
        let mut model = TerminalViewModel::new(TerminalId(1));
        model.resize_grid(3, 2, Some((8.0, 16.0)));
        model.grid[0][0].ch = 'a';
        model.grid[0][1].ch = 'b';
        model.grid[0][2].ch = 'c';
        model.grid[1][0].ch = 'd';
        model.grid[1][1].ch = 'e';
        model.grid[1][2].ch = 'f';

        model.start_mouse_selection(TerminalCellPosition { row: 0, col: 1 });
        assert!(model.extend_mouse_selection(TerminalCellPosition { row: 1, col: 1 }));
        model.finish_mouse_selection();

        assert_eq!(model.selected_text().as_deref(), Some("bc\nde"));
    }

    #[gpui::test]
    fn terminal_selection_survives_scrollback_frames(cx: &mut TestAppContext) {
        cx.update(install_test_globals);
        let snapshot = |offset: usize| {
            let lines = ["aaa", "bbb", "ccc", "def", "ghi", "jkl"];
            FramePayload::Full(GridSnapshot {
                rows: lines[3 - offset..6 - offset]
                    .iter()
                    .map(|line| line.chars().map(|ch| Cell { ch, ..blank_cell() }).collect())
                    .collect(),
                cols: 3,
                rows_len: 3,
                cursor_row: 2,
                cursor_col: 2,
                cursor_visible: true,
                title: None,
                history_size: 3,
                display_offset: offset,
                scroll_request_id: 0,
                selection_epoch: 0,
                input_mode: TerminalInputMode::default(),
            })
        };
        let mut model = TerminalViewModel::new(TerminalId(3));
        model.apply_frame(snapshot(0));
        model.resize_grid(3, 3, Some((8.0, 20.0)));
        let model = Arc::new(Mutex::new(model));
        let (_, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));

        for offset in [0, 1] {
            lock_or_recover(&model).apply_frame(snapshot(offset));
            cx.refresh().unwrap();
            let start = point(px(12.0), px(10.0));
            let end = point(px(12.0), px(30.0));
            // Both drag directions must select the same asymmetric range.
            let (start, end) = if offset == 0 {
                (start, end)
            } else {
                (end, start)
            };
            cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_mouse_move(end, MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::none());
            let expected = if offset == 0 { "ef\ngh" } else { "cc\nde" };
            assert_eq!(
                lock_or_recover(&model).selected_text().as_deref(),
                Some(expected)
            );

            // Scroll fully out of view and back without copying unrelated rows.
            for next_offset in [3, 0, 2, offset] {
                lock_or_recover(&model).apply_frame(snapshot(next_offset));
                cx.refresh().unwrap();
                assert_eq!(
                    lock_or_recover(&model).selected_text().as_deref(),
                    Some(expected)
                );
            }
        }
    }

    #[gpui::test]
    fn terminal_selection_clears_when_the_active_screen_changes(cx: &mut TestAppContext) {
        use nucleotide_terminal::engine::Engine;
        cx.update(install_test_globals);
        let mut engine = Engine::new(8, 2, None);
        engine.feed_bytes(b"primary");
        let mut model = TerminalViewModel::new(TerminalId(22));
        model.apply_frame(engine.take_frame().unwrap());
        model.resize_grid(8, 2, Some((8.0, 20.0)));
        let model = Arc::new(Mutex::new(model));
        let (_, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));
        for (sequence, expected) in [
            (&b"\x1b[?1049h\x1b[Hother"[..], "pri"),
            (&b"\x1b[?1049l"[..], "oth"),
        ] {
            cx.simulate_mouse_down(
                point(px(4.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
            cx.simulate_mouse_move(
                point(px(20.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
            assert_eq!(
                lock_or_recover(&model).selected_text().as_deref(),
                Some(expected)
            );
            engine.feed_bytes(sequence);
            lock_or_recover(&model).apply_frame(engine.take_frame().unwrap());
            cx.refresh().unwrap();
            cx.simulate_mouse_move(
                point(px(28.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
            assert!(lock_or_recover(&model).selected_text().is_none());
            cx.simulate_mouse_up(
                point(px(28.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
        }
    }

    #[gpui::test]
    fn terminal_selection_clears_on_pruning_reflow_and_reset_not_history_growth(
        cx: &mut TestAppContext,
    ) {
        use nucleotide_terminal::engine::Engine;
        cx.update(install_test_globals);
        for operation in ["prune", "reflow", "reset"] {
            let mut engine = Engine::new(8, 2, None);
            engine.feed_bytes(b"one\r\ntwo");
            let mut model = TerminalViewModel::new(TerminalId(23));
            model.apply_frame(engine.take_frame().unwrap());
            model.resize_grid(8, 2, Some((8.0, 20.0)));
            let model = Arc::new(Mutex::new(model));
            let (_, cx) =
                cx.add_window_view(|_, cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));
            cx.simulate_mouse_down(
                point(px(4.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
            cx.simulate_mouse_move(
                point(px(20.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
            cx.simulate_mouse_up(
                point(px(20.0), px(10.0)),
                MouseButton::Left,
                gpui::Modifiers::none(),
            );
            assert_eq!(
                lock_or_recover(&model).selected_text().as_deref(),
                Some("one")
            );
            engine.feed_bytes(b"\r\nthree");
            lock_or_recover(&model).apply_frame(engine.take_frame().unwrap());
            assert_eq!(
                lock_or_recover(&model).selected_text().as_deref(),
                Some("one"),
                "ordinary history growth keeps selection"
            );
            match operation {
                "prune" => engine.feed_bytes(&b"line\r\n".repeat(20_000)),
                "reflow" => engine.resize_with_metrics(4, 2, 8.0, 20.0),
                "reset" => engine.feed_bytes(b"\x1bc"),
                _ => unreachable!(),
            }
            lock_or_recover(&model).apply_frame(engine.take_frame().unwrap());
            assert!(
                lock_or_recover(&model).selected_text().is_none(),
                "{operation} must clear stale coordinates"
            );
        }
    }

    fn hue_distance(a: Hsla, b: Hsla) -> f32 {
        let raw = (a.h - b.h).abs();
        raw.min(1.0 - raw)
    }
}

#[cfg(feature = "emulator")]
pub struct TerminalRowView {
    model: Arc<Mutex<TerminalViewModel>>,
    row_index: usize,
    // simple version to force rerender on change
    version: u64,
}

#[cfg(feature = "emulator")]
impl TerminalRowView {
    pub fn new(model: Arc<Mutex<TerminalViewModel>>, row_index: usize) -> Self {
        Self {
            model,
            row_index,
            version: 0,
        }
    }

    pub fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        self.version = self.version.wrapping_add(1);
        cx.notify();
    }
}

#[cfg(feature = "emulator")]
impl Render for TerminalRowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tokens = &theme.tokens;
        let editor_font = cx.global::<nucleotide_types::EditorFontConfig>();
        let ansi_palette = TerminalAnsiPalette::from_tokens(tokens);

        let (grid_row, cursor, cell_width, cell_height, selection, cols) = {
            let guard = lock_or_recover(self.model.as_ref());
            let row = if self.row_index < guard.grid.len() {
                guard.grid[self.row_index].clone()
            } else {
                Vec::new()
            };
            (
                row,
                guard
                    .cursor_visible
                    .then_some((guard.cursor_row as usize, guard.cursor_col as usize)),
                guard.cell_width,
                guard.cell_height,
                guard.selection.map(|mut selection| {
                    selection.anchor.row -= guard.viewport_top;
                    selection.head.row -= guard.viewport_top;
                    selection
                }),
                guard.cols as usize,
            )
        };

        let fallback_cell_width = editor_font.size * 0.6;
        let applied_cell_width = if cell_width > 0.0 {
            cell_width
        } else {
            fallback_cell_width
        };
        let fallback_line_height = editor_font.size * 1.35;
        let applied_line_height = if cell_height > 0.0 {
            cell_height
        } else {
            fallback_line_height
        };
        let line_height_px = gpui::px(applied_line_height);

        let line = div()
            .flex()
            .flex_row()
            .w_full()
            .h(line_height_px)
            .min_h(line_height_px)
            .flex_shrink_0()
            .overflow_hidden()
            .bg(ansi_palette.default_background)
            .whitespace_nowrap()
            .line_height(line_height_px)
            .font_family(editor_font.family.clone())
            .text_size(gpui::px(editor_font.size));
        let selection_bg = tokens.editor.selection_primary;
        let selection_fg = tokens.editor.text_on_primary;
        let cursor_bg = tokens.editor.cursor_normal;
        let row_index = self.row_index;
        line.child(
            gpui::canvas(
                move |_, window, _| {
                    let base_style = window.text_style();
                    let mut text = String::new();
                    let mut runs = Vec::with_capacity(grid_row.len());
                    for (col, cell) in grid_row.iter().enumerate() {
                        let (fg, bg) = if cell.inverse {
                            (cell.bg, cell.fg)
                        } else {
                            (cell.fg, cell.bg)
                        };
                        let mut style = base_style.clone();
                        let bg = ansi_palette
                            .background_for_code(bg)
                            .unwrap_or(ansi_palette.default_background);
                        style.background_color = Some(bg);
                        style.color = ColorTheory::ensure_contrast(
                            bg,
                            ansi_palette.foreground_for_code(fg),
                            ContrastRatios::AA_NORMAL,
                        );
                        if selection.is_some_and(|selection| {
                            selection.contains(
                                TerminalCellPosition {
                                    row: row_index as isize,
                                    col,
                                },
                                cols,
                            )
                        }) {
                            style.background_color = Some(selection_bg);
                            style.color = selection_fg;
                        }
                        let is_cursor = cursor == Some((row_index, col));
                        if is_cursor {
                            style.background_color = Some(cursor_bg);
                            style.color = selection_fg;
                        }
                        if cell.bold || is_cursor {
                            style.font_weight = FontWeight::BOLD;
                        }
                        if cell.italic {
                            style.font_style = gpui::FontStyle::Italic;
                        }
                        if cell.underline {
                            style.underline = Some(gpui::UnderlineStyle {
                                thickness: gpui::px(1.0),
                                ..Default::default()
                            });
                        }
                        text.push(cell.ch);
                        runs.push(style.to_run(cell.ch.len_utf8()));
                    }
                    let text: gpui::SharedString = text.into();
                    let mut shaped = window.text_system().shape_line(
                        text.clone(),
                        base_style.font_size.to_pixels(window.rem_size()),
                        &runs,
                        None,
                    );
                    // Keep one row origin: separate run boxes round fractional
                    // widths independently and move text when selection splits them.
                    let mut runs = shaped.runs.clone();
                    for run in &mut runs {
                        let mut glyphs = std::mem::take(&mut run.glyphs).into_vec();
                        for glyph in &mut glyphs {
                            let column = text[..glyph.index].chars().count();
                            glyph.position.x = gpui::px(applied_cell_width * column as f32);
                        }
                        run.glyphs = gpui::ShapedGlyphs::from_vec(glyphs);
                    }
                    *shaped = Arc::new(gpui::LineLayout {
                        font_size: shaped.font_size,
                        width: gpui::px(applied_cell_width * grid_row.len() as f32),
                        ascent: shaped.ascent,
                        descent: shaped.descent,
                        runs,
                        len: shaped.len(),
                    });
                    shaped
                },
                move |bounds, shaped, window, cx| {
                    let _ = shaped.paint_background(
                        bounds.origin,
                        line_height_px,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    let _ = shaped.paint(
                        bounds.origin,
                        line_height_px,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                },
            )
            .size_full(),
        )
    }
}

// Global registry to share TerminalViewModel instances across UI and runtime
static TERMINAL_VIEW_REGISTRY: Lazy<Mutex<HashMap<TerminalId, Arc<Mutex<TerminalViewModel>>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub fn register_view_model(id: TerminalId, model: Arc<Mutex<TerminalViewModel>>) {
    let mut map = lock_or_recover(&TERMINAL_VIEW_REGISTRY);
    map.insert(id, model);
}

pub fn get_view_model(id: TerminalId) -> Option<Arc<Mutex<TerminalViewModel>>> {
    let map = lock_or_recover(&TERMINAL_VIEW_REGISTRY);
    map.get(&id).cloned()
}

pub fn unregister_view_model(id: TerminalId) {
    let mut map = lock_or_recover(&TERMINAL_VIEW_REGISTRY);
    map.remove(&id);
}

#[cfg(test)]
mod registry_tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn terminal_state_changes_notify_once(cx: &mut TestAppContext) {
        for failed in [false, true] {
            let model = Arc::new(Mutex::new(TerminalViewModel::new(TerminalId(9))));
            let view = cx.new(|cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));
            let notifications = std::rc::Rc::new(std::cell::Cell::new(0));
            let _subscription = cx.update(|cx| {
                cx.observe(&view, {
                    let notifications = notifications.clone();
                    move |_, _| notifications.set(notifications.get() + 1)
                })
            });
            cx.run_until_parked();
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(32));
            cx.run_until_parked();
            assert_eq!(notifications.get(), 0, "idle terminals must not notify");

            {
                let mut guard = lock_or_recover(model.as_ref());
                if failed {
                    // A failed view never consumes these dirty rows.
                    #[cfg(feature = "emulator")]
                    guard.resize_grid(5, 3, None);
                    guard.set_spawn_failure("failed", Vec::new());
                } else {
                    guard.set_exited();
                }
            }
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(32));
            cx.run_until_parked();
            assert_eq!(notifications.get(), 1, "the state transition must notify");

            for _ in 0..5 {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(32));
                cx.run_until_parked();
            }
            assert_eq!(
                notifications.get(),
                1,
                "persistent terminal state must not notify again"
            );

            #[cfg(feature = "emulator")]
            if !failed {
                // An exit can precede the last output frame; keep polling it.
                lock_or_recover(model.as_ref()).resize_grid(5, 3, None);
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(32));
                cx.run_until_parked();
                assert_eq!(notifications.get(), 2, "final output must still notify");
                lock_or_recover(model.as_ref()).take_dirty_rows();
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(32));
                cx.run_until_parked();
                assert_eq!(notifications.get(), 2, "consumed output must stay idle");
            }
        }
    }

    #[gpui::test]
    fn dropping_idle_terminal_view_releases_model(cx: &mut TestAppContext) {
        let model = Arc::new(Mutex::new(TerminalViewModel::new(TerminalId(9))));
        let weak_model = Arc::downgrade(&model);
        let view = cx.new(|cx| TerminalView::new(model.clone(), cx.focus_handle(), cx));
        cx.run_until_parked();

        drop(view);
        drop(model);
        cx.update(|_| {});
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(32));
        cx.run_until_parked();

        assert!(weak_model.upgrade().is_none());
    }

    #[test]
    fn unregister_view_model_removes_global_entry() {
        let id = TerminalId(u64::MAX);
        let model = Arc::new(Mutex::new(TerminalViewModel::new(id)));

        register_view_model(id, model);
        assert!(get_view_model(id).is_some());

        unregister_view_model(id);
        assert!(get_view_model(id).is_none());
    }

    #[test]
    fn terminal_view_model_records_spawn_failure() {
        let mut model = TerminalViewModel::new(TerminalId(9));

        model.set_spawn_failure(
            "Terminal session failed to start",
            vec!["Command: ssh devbox".to_string()],
        );

        let failure = model
            .spawn_failure()
            .expect("spawn failure should be recorded");
        assert_eq!(failure.message, "Terminal session failed to start");
        assert_eq!(failure.details, vec!["Command: ssh devbox"]);
        assert!(model.has_exited());
        assert!(model.has_spawn_failure());
    }

    #[test]
    fn terminal_view_model_display_title_uses_terminal_title_with_fallback() {
        let mut model = TerminalViewModel::new(TerminalId(10));

        assert_eq!(model.display_title(), "Terminal");

        model.set_window_title("  cargo test\u{7}  ");

        assert_eq!(model.window_title(), Some("cargo test"));
        assert_eq!(model.display_title(), "cargo test");

        model.set_window_title(" \n\t ");

        assert_eq!(model.window_title(), None);
        assert_eq!(model.display_title(), "Terminal");
    }
}
