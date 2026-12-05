# Application menus

Nucleotide uses one menu definition for the native macOS menu bar and the
in-window Linux and Windows menu bars.

- **Nucleotide:** About, update checks, Settings and Quit. Hide commands appear
  only on macOS. Windows places Settings and Exit in File, and About and update
  checks in Help.
- **File:** New File, New Window, file/folder opening, remote connections, Save and
  Close File. Save As is omitted until its implementation is complete.
- **Edit:** History, clipboard operations, document/project search, completion,
  code actions and reverting the current change.
- **Selection:** Whole-document selection, syntax-aware expansion/shrinking,
  next/previous occurrences, splitting selections into lines and merging them.
  Occurrence commands use the current selections as a literal search pattern and
  add the next or previous match. They update Helix's search register.
- **View:** Panel visibility, Editor Layout splits, font sizing and preview tabs.
- **Go:** The Helix command prompt and command palette, file/buffer/symbol
  pickers, definitions, references and diagnostic navigation. Symbol and LSP
  actions use the same native request paths as editor input.
- **Run:** Runnable picker, nearest runnable, file tests and rerunning the last task.
- **Window:** Platform window operations.
- **Help:** Tutorial and documentation. Windows also includes About and update checks.

## Command palette and Helix pickers

The command palette (`space ?`, or Go > Command Palette…) lists the Helix
commands Nucleotide can run, typable commands as `:name`, and Nucleotide's own
commands, with each command's bindings in the current mode. It matches on the
command name. A chosen command runs with the count and register typed before
`space ?`. Typable commands that need arguments open the `:` prompt with the
name filled in; the others run as if submitted there.

`space g` lists files the VCS reports as changed or untracked. `space '`
rebuilds the last picker with fresh items and restores its query and selection.
Escape clears a picker's query before closing it, so reopening a picker closed
that way starts empty.

The developer-only Debug menu appears in builds with debug assertions, not in
normal release builds.

Settings offers separate entries to open the local `nucleotide.toml` and Helix
`config.toml`, including from remote workspaces. The Helix entry opens the file
selected by `--config` when supplied. If it doesn't exist, it opens a new buffer
that you can save to create the file. Reload Configuration applies changes
without restarting. It is not a graphical settings editor.

Menu activation restores the focus that existed before the menu opened. Shared
clipboard and Select All actions can therefore operate on focused text inputs;
editor-specific selection actions operate on the document view. Commands invoke
semantic actions rather than simulated Helix keystrokes, including in Insert mode.

In-window shortcut hints come from GPUI bindings in the original focus context.
Bindings handled exclusively by Helix, including modal sequences and fallback
shortcuts, are not advertised as universal menu accelerators. This does not
change their keyboard behaviour.

## Windows popup material fallback

With `look = "system"`, Windows menus and popups use an intentional opaque
light/dark fill. This is a readability fallback, not acrylic or native material
parity. Theme-derived UI and other platforms retain their existing appearance.
The palette field named `acrylic` supplies a colour only; it does not enable a
compositor effect. The main window's native Mica backdrop is separate and unchanged.

GPUI currently renders the menu and underlying editor into one Direct3D swapchain
on one DirectComposition visual. Windows' documented
[`DWMSBT_TRANSIENTWINDOW`](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)
provides Desktop Acrylic behind an entire HWND on Windows 11 build 22621 or later,
not behind a rectangle within that swapchain. Setting it on the main window would
replace the window backdrop without giving the menu its own material.

Native transient acrylic is deferred until GPUI can host a separate popup window
or composition layer while preserving menu focus, keyboard routing, submenu
placement, light dismiss, hit testing, clipping and resource lifetimes. A custom
framebuffer blur would instead be in-app acrylic, not Desktop Acrylic parity;
that renderer expansion is also deferred. See Microsoft's
[material distinctions](https://learn.microsoft.com/en-us/windows/apps/develop/ui/materials).

## Windows and saved window state

New Window (Ctrl+Shift+N, or Cmd+Shift+N on macOS) starts another Nucleotide
process with one empty window, because each window owns its own Helix editor.
It opens 32 px below and to the right of the saved window and never in full
screen. On Windows it does not take part in single-instance forwarding, so
files opened from Explorer still go to the first window.

Each window saves its bounds, maximized or full-screen state, display, file
tree visibility and width, and documentation sidebar width to
`window-state.json` in the platform state directory (`$XDG_STATE_HOME/nucleotide`
on Linux, `~/Library/Application Support/nucleotide` on macOS and
`%LOCALAPPDATA%\Spiralpoint\Nucleotide` on Windows). `NUCLEOTIDE_STATE_DIR`
overrides the directory. The window that changed last wins. On launch the saved
window is moved onto the display it was on, or the display it overlaps most,
and shrunk to fit if that display is smaller or gone. Wayland compositors choose
window positions themselves, so only the size and state are restored there.
