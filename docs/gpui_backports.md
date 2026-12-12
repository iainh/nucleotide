# GPUI patches

Nucleotide vendors [zed-industries/gpui](https://github.com/zed-industries/gpui)
at [`5a8fc77`](https://github.com/zed-industries/gpui/commit/5a8fc7705245321f2b099136710c4085c74b39ba)
(12 December 2026, after the 0.3.0 release) in `vendor/gpui`. The import commit
contains upstream unchanged; each Nucleotide patch follows it as its own commit,
so `git log -- vendor/gpui` lists them and each can be upstreamed separately.
GPUI tracks the latest stable Rust, so the workspace uses Rust 1.100.0.

The application depends only on `gpui` and `gpui_platform`. `vendor/gpui` keeps
upstream's workspace and lockfile so its own tests can run there:

```sh
cd vendor/gpui && cargo test -p gpui --lib
```

## Local patches

| Patch | Why Nucleotide needs it |
| --- | --- |
| Clip descendants to rounded bounds | `overflow_hidden` on a rounded element clips children, including hit testing, to the rounded shape. Content masks carry rounded clips, scenes intern them into a per-frame table, and every renderer (WGPU and its WebGL/storage variants, Direct3D 11, Metal) applies them. Rounded-clipped quads skip the opaque-quad depth pass so corners cannot punch through. |
| Capture-phase typed drops | `capture_drop` uses bounds containment, so descendants such as resize handles cannot block a window-wide external file drop. `on_drop` keeps its bubble-phase hover check. |
| Keep the original grab offset | A drag keeps `mouse_down.position`, not the move event that crossed the threshold, so sidebar resizing does not jump. |
| Measured uniform-list row height | `UniformListScrollState::last_item_height` gives the Windows system scrollbar its line step. |
| Per-run OpenType features on Linux | The cosmic-text shaper ignored per-run features, so the editor ligature setting had no effect. |
| Generic monospace family on Linux | `monospace` resolves through fontconfig instead of failing as a literal family name. |
| Appearance callbacks outside the client borrow | XDG portal colour-scheme events notified windows while the X11/Wayland client was mutably borrowed; repainting text borrowed it again and panicked. |
| Wayland IME position while composing | The cursor rectangle stays fixed during composition, avoiding feedback loops with Fcitx5/KWin. |
| Negative subpixel glyph origins | Quantization used `fract`/`trunc`, which misplaces glyphs left of or above the origin. |
| Configurable DirectWrite rendering | `App::set_direct_write_text_rendering_params` applies gamma, contrast, ClearType level, pixel geometry and rendering mode per monitor, follows the system font-smoothing setting, forces grayscale where DirectWrite requires it, and clears cached glyphs when settings change. |
| Segoe UI Variable | Windows uses Segoe UI Variable as its UI font. |
| No DirectWrite pixel snapping while shaping | Glyph advances match the subpixel positions used for painting. |
| Windows colour-change notifications | Accent, high-contrast and system colour changes notify appearance observers; Nucleotide reads the colours itself. |
| DirectX: high-performance adapter, flip-discard swap chains, no `CS_HREDRAW`/`CS_VREDRAW`, reused path upload buffers | Smoother rendering and live resize on Windows. |

## Patches no longer needed

The previous vendor base was a June 2026 Zed snapshot with roughly sixty local
commits. Upstream now covers these, so they were dropped:

- Every crash and correctness backport from the June and November audits:
  display links, atlas lifetimes, shutdown-safe dispatchers, Wayland serials and
  IME cursor caching, X11 GPU recovery, native-close deferral, element-arena
  aliasing, line-wrapper pooling, standalone modifier timeouts, cached-view
  opacity, Unicode separators, DirectWrite default features and HLSL transfer
  functions, private Windows message validation, and macOS panel errors.
- macOS sidebar material (`UnderWindowBackground` is upstream's default), font
  discovery hardening, Core Text ownership fixes, and the shader build-path fix.
- Colour-glyph fixes on Windows: upstream composites colour glyphs on the CPU.
- DirectX ranged views, start-instance draws, viewport/global rebinding, the
  frame-latency waitable and deferred atlas uploads: the renderer was rewritten
  and already does these, or paces frames from its vsync thread instead.
- The `TestWindow` raw window handle, and the Zed `async-task`,
  `async-process` and `block` crate patches.

Not ported yet: caching D3D11 pipeline-state bindings. It is a small gain, and
it can return as a separate patch.

## Validation

On Linux with Rust 1.100.0:

- The `gpui`, `gpui_renderer_wgpu` and `gpui_platform_linux` library tests and
  the `gpui_platform` renderer tests pass, including WGPU GPU tests on lavapipe.
  `profiler::tests::disabling_tracing_clears_frame_events` fails intermittently
  under parallel runs on unmodified upstream as well.
- Rounded-clip GPU readback tests draw every primitive kind through a deep clip
  chain after a replay. Removing the opaque-quad, path or subpixel clip makes
  them fail.
- The ligature and monospace tests failed on unmodified upstream and pass with
  their patches.
- WGSL variants validate with naga, and the HLSL compiles with DXC at shader
  model 6.0.
- `cargo clippy` passes for the Windows platform and Direct3D crates targeting
  `x86_64-pc-windows-msvc`. The macOS crates type-check for
  `aarch64-apple-darwin` with `DOCS_RS=1`, which skips Metal compilation.

Not yet verified:

- Anything running on Windows: DirectWrite output, colour-change messages,
  swap-chain fallback, live resize, adapter choice, and the HLSL under `fxc`
  at shader model 4.1.
- Anything running on macOS, including Metal shader compilation.
- The IME and appearance-borrow fixes in a live Wayland or X11 session.
