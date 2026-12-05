// ABOUTME: UI action definitions for picker and other components
// ABOUTME: Defines GPUI actions that can be triggered by user input

use gpui::actions;

pub mod picker {
    use super::actions;

    actions!(
        picker,
        [
            SelectNext,
            SelectPrev,
            SelectFirst,
            SelectLast,
            ConfirmSelection,
            DismissPicker,
            TogglePreview,
        ]
    );
}

pub mod completion {
    use super::actions;

    actions!(
        completion,
        [
            TriggerCompletion,
            CompletionSelectNext,
            CompletionSelectPrev,
            CompletionSelectFirst,
            CompletionSelectLast,
            CompletionConfirm,
            CompletionConfirmAndStop,
            CompletionCancel,
            CompletionDismiss,
            CompletionPageUp,
            CompletionPageDown,
        ]
    );
}

pub mod prompt {
    use super::actions;

    actions!(
        prompt,
        [
            Confirm,
            Cancel,
            NextCompletion,
            PrevCompletion,
            AcceptCompletion,
        ]
    );
}

pub mod file_tree {
    use super::actions;

    actions!(
        file_tree,
        [
            ToggleExpanded,
            SelectNext,
            SelectPrev,
            StartSearch,
            ClearSearch,
            SelectNextSearchMatch,
            SelectPrevSearchMatch,
            OpenFile,
            RefreshTree,
            // Context menu and common file ops
            OpenContextMenu,
            Rename,
            Delete,
            NewFile,
            NewFolder,
            Duplicate,
            CopyPath,
            CopyRelativePath,
            RevealInOs,
        ]
    );
}

pub mod editor {
    use super::actions;

    actions!(
        editor,
        [
            Quit,
            OpenFile,
            OpenDirectory,
            OpenRemote,
            ReconnectRemote,
            CancelRemoteConnection,
            OpenSettings,
            OpenHelixSettings,
            ReloadConfiguration,
            Save,
            SaveAs,
            CloseFile,
            RevertCurrentChange,
            Undo,
            Redo,
            Copy,
            Paste,
            IncreaseFontSize,
            DecreaseFontSize,
            ResetFontSize,
            Find,
            FindNext,
            FindPrevious,
            FindInProject,
            ExpandSelection,
            ShrinkSelection,
            SelectNextOccurrence,
            SelectPreviousOccurrence,
            SplitSelectionOnNewline,
            MergeSelections,
            NextDiagnostic,
            PreviousDiagnostic,
        ]
    );
}

pub mod help {
    use super::actions;

    actions!(
        help,
        [
            About,
            OpenTutorial,
            Documentation,
            ThemeDebug,
            ComponentGallery,
        ]
    );
}

pub mod updates {
    use super::actions;

    actions!(updates, [Check, Show, Download, Restart,]);
}

pub mod workspace {
    use super::actions;

    actions!(
        workspace,
        [
            ShowBufferPicker,
            ShowCodeActions,
            ToggleFileTree,
            ToggleDocumentation,
            // Retained action name for existing bindings; opens a new dock terminal.
            ToggleTerminal,
            ShowFileFinder,
            NewFile,
            NewWindow,
            ShowCommandPrompt,
            ShowCommandPalette,
            ShowSymbolPicker,
            ShowWorkspaceSymbolPicker,
            GoToDefinition,
            FindReferences,
            ShowRunnables,
            RunNearest,
            RunFileTests,
            RunLast,
            SplitPaneRight,
            SplitPaneLeft,
            SplitPaneUp,
            SplitPaneDown,
            UnpinAllTabs,
            TogglePreviewTab,
        ]
    );
}

pub mod window {
    use super::actions;

    actions!(window, [Hide, HideOthers, ShowAll, Minimize, Zoom,]);
}

pub mod focus {
    use super::actions;

    actions!(focus, [FocusNext, FocusPrevious,]);
}

pub mod test {
    use super::actions;

    actions!(test, [TestPrompt, TestCompletion,]);
}

// Common editor navigation actions
pub mod common {
    use super::actions;

    actions!(
        common,
        [MoveUp, MoveDown, MoveLeft, MoveRight, Confirm, Cancel,]
    );
}

pub mod menu {
    use super::actions;

    actions!(
        menu,
        [
            SelectUp,
            SelectDown,
            SelectLeft,
            SelectRight,
            Confirm,
            Cancel,
            // Space on a list row: stage, check or otherwise flip the selected entry.
            ToggleSelected,
            // Windows/Linux: F10 or a solo Alt tap moves keyboard focus to the in-window menu bar.
            ActivateMenuBar,
            // The solo Alt tap, kept apart because Windows activation simulates one.
            AltTapMenuBar,
        ]
    );
}

pub mod dialog {
    use super::actions;

    actions!(dialog, [Confirm, Cancel,]);
}

pub mod remote_connection_manager {
    use super::actions;

    actions!(
        remote_connection_manager,
        [
            Accept,
            Cancel,
            ToggleProtocol,
            SelectPrevious,
            SelectNext,
            CollapseSelected,
            ExpandSelected,
        ]
    );
}

pub mod text_input {
    use super::actions;

    actions!(
        text_input,
        [
            Backspace,
            Delete,
            MoveLeft,
            MoveRight,
            SelectLeft,
            SelectRight,
            SelectAll,
            MoveToStart,
            MoveToEnd,
            SelectToStart,
            SelectToEnd,
            MoveWordLeft,
            MoveWordRight,
            SelectWordLeft,
            SelectWordRight,
            DeleteWordBackward,
            DeleteWordForward,
            Undo,
            Redo,
            Paste,
            Cut,
            Copy,
            Submit,
            Cancel,
        ]
    );
}
