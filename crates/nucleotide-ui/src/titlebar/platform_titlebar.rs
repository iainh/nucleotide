// ABOUTME: Platform-agnostic titlebar implementation that handles window decorations and controls
// ABOUTME: Provides consistent titlebar behavior across Linux, macOS, and Windows platforms

use gpui::prelude::FluentBuilder;
use gpui::{
    App, Context, Decorations, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, Styled, Window, WindowControlArea, div, px,
};

use crate::titlebar::window_controls::WindowControls;
use nucleotide_logging::debug;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum PlatformStyle {
    Linux,
    Mac,
    Windows,
}

impl PlatformStyle {
    pub fn platform() -> Self {
        #[cfg(target_os = "macos")]
        return Self::Mac;

        #[cfg(target_os = "windows")]
        return Self::Windows;

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        return Self::Linux;
    }
}

pub struct PlatformTitleBar {
    id: ElementId,
    platform_style: PlatformStyle,
    title: String,
    show_title: bool,
    inset_applied: bool,
    #[cfg(target_os = "linux")]
    linux_slots: LinuxTitlebarSlots,
}

/// Application-owned views laid out inside the Linux titlebar row, plus the
/// drag state that must persist across frames.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct LinuxTitlebarSlots {
    application_menu: Option<gpui::AnyView>,
    trailing_view: Option<gpui::AnyView>,
    drag_pending: std::rc::Rc<std::cell::Cell<bool>>,
}

impl PlatformTitleBar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let platform_style = PlatformStyle::platform();
        Self {
            id: id.into(),
            platform_style,
            title: String::new(),
            show_title: true,
            inset_applied: false,
            #[cfg(target_os = "linux")]
            linux_slots: LinuxTitlebarSlots::default(),
        }
    }

    pub fn set_title(&mut self, title: String) {
        self.title = title;
    }

    pub fn set_show_title(&mut self, show_title: bool) {
        self.show_title = show_title;
    }

    /// Lay out the application menu and trailing actions inside the Linux
    /// titlebar row, next to the window controls instead of over them.
    #[cfg(target_os = "linux")]
    pub fn set_linux_slots(
        &mut self,
        application_menu: Option<gpui::AnyView>,
        trailing_view: Option<gpui::AnyView>,
    ) {
        self.linux_slots.application_menu = application_menu;
        self.linux_slots.trailing_view = trailing_view;
    }

    pub fn height(_window: &Window, cx: &App) -> Pixels {
        cx.global::<crate::Theme>().tokens.titlebar_tokens().height
    }
}

impl Render for PlatformTitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let decorations = window.window_decorations();

        // On Linux, use enhanced Linux titlebar if available and appropriate
        #[cfg(target_os = "linux")]
        {
            use crate::titlebar::linux_titlebar::LinuxTitlebar;

            if LinuxTitlebar::should_create_for_decorations(&decorations) {
                debug!("Using enhanced Linux titlebar");
                let mut linux_titlebar = LinuxTitlebar::new(
                    self.id.clone(),
                    cx.global::<crate::Theme>(),
                    window.is_window_active(),
                );
                if self.show_title {
                    linux_titlebar.set_title(self.title.clone());
                }

                return linux_titlebar.render_element(
                    window,
                    self.linux_slots.application_menu.clone(),
                    self.linux_slots.trailing_view.clone(),
                    self.linux_slots.drag_pending.clone(),
                );
            } else {
                debug!("Using fallback platform titlebar on Linux");
            }
        }

        let tokens = cx.global::<crate::Theme>().tokens;
        let titlebar_tokens = if window.is_window_active() {
            tokens.titlebar_tokens()
        } else {
            tokens.titlebar_tokens().inactive_window(&tokens.chrome)
        };

        let quiet_shell = cx
            .try_global::<crate::theme_manager::ThemeManager>()
            .is_some_and(|manager| {
                nucleotide_appearance::content_islands_enabled(manager.ui_chrome_style())
            });
        let height = titlebar_tokens.height;
        let native_macos_titlebar = self.platform_style == PlatformStyle::Mac && quiet_shell;
        #[cfg(debug_assertions)]
        debug!("TITLEBAR RENDER: Final titlebar height: {:?}", height);

        // Reserve the native traffic-light cluster symmetrically so the title
        // remains visually centered in compact unified chrome.
        const MAC_TRAFFIC_LIGHT_PADDING: f32 = 82.0;

        // Set window insets based on decoration type only once to avoid per-frame calls
        if !self.inset_applied {
            match decorations {
                Decorations::Client { .. } => window.set_client_inset(px(0.0)), // We'll handle shadows separately
                Decorations::Server => window.set_client_inset(px(0.0)),
            }
            self.inset_applied = true;
        }

        #[cfg(debug_assertions)]
        debug!(
            "TITLEBAR RENDER: Applying styles - background={:?}, border={:?}",
            titlebar_tokens.background, titlebar_tokens.border
        );

        let sizes = cx.global::<crate::Theme>().tokens.sizes;
        // Build the titlebar
        let title_bar = div()
            .flex()
            .flex_row()
            .id(self.id.clone())
            .relative()
            .window_control_area(WindowControlArea::Drag)
            // AppKit only drags the top of the band and never zooms because
            // GPUI's view receives the clicks, so handle both explicitly.
            .when(
                self.platform_style == PlatformStyle::Mac && !window.is_fullscreen(),
                super::window_drag_area,
            )
            .w_full()
            .h(height)
            .min_h(height)
            .flex_shrink_0() // prevent vertical compression when layout is tight
            .bg(titlebar_tokens.background)
            .when(
                self.platform_style != PlatformStyle::Windows && !quiet_shell,
                |titlebar| titlebar.border_b_1().border_color(titlebar_tokens.border),
            )
            .map(|this| {
                if window.is_fullscreen() {
                    this.pl(sizes.space_2)
                } else if native_macos_titlebar {
                    this.px(px(MAC_TRAFFIC_LIGHT_PADDING))
                } else if self.platform_style == PlatformStyle::Mac {
                    this.pl(px(71.0))
                } else {
                    this.pl(sizes.space_2)
                }
            })
            // Avoid rounded corners on Linux to prevent visible corner artifacts
            .map(|el| {
                if cfg!(target_os = "linux") {
                    // No extra rounding on Linux
                    return el;
                }

                match decorations {
                    Decorations::Server => el,
                    Decorations::Client { tiling } => el
                        .when(!(tiling.top || tiling.right), gpui::Styled::rounded_tr_md)
                        .when(!(tiling.top || tiling.left), gpui::Styled::rounded_tl_md),
                }
            })
            .content_stretch();

        title_bar
            .child(
                // Main content area
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .justify_center()
                    .relative() // For absolute positioning of window controls
                    .px(sizes.space_2)
                    .when(self.show_title, |content| {
                        content.child(
                            // Title text - centered and styled with computed colors
                            div().min_w_0().overflow_hidden().child({
                                #[cfg(debug_assertions)]
                                debug!(
                                    "TITLEBAR RENDER: Applying text color to title: {:?}",
                                    titlebar_tokens.foreground
                                );
                                div()
                                    .truncate()
                                    .text_size(cx.global::<crate::Theme>().tokens.sizes.text_md) // Themed titlebar font size
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(titlebar_tokens.foreground)
                                    .child(self.title.clone())
                            }),
                        )
                    }),
            )
            // macOS uses native traffic lights, and a Linux window manager that
            // provides server-side decorations draws its own controls.
            .map(|title_bar| match self.platform_style {
                PlatformStyle::Mac => title_bar,
                PlatformStyle::Linux if matches!(decorations, Decorations::Server) => title_bar,
                PlatformStyle::Linux | PlatformStyle::Windows => title_bar.child(
                    WindowControls::new(self.platform_style).with_titlebar_tokens(titlebar_tokens),
                ),
            })
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use gpui::{
        AppContext as _, Context, Decorations, Entity, IntoElement, ParentElement as _, Render,
        TestAppContext, Tiling, Window, div,
    };

    use super::PlatformTitleBar;

    struct Root(Entity<PlatformTitleBar>);

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn window_controls_follow_the_negotiated_decorations(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(crate::Theme::from_tokens(crate::DesignTokens::dark())));
        let (_, cx) =
            cx.add_window_view(|_, cx| Root(cx.new(|_| PlatformTitleBar::new("titlebar"))));
        let window = cx.update(|window, _| window.window_handle());
        let controls_shown = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            cx.debug_bounds("linux-window-controls").is_some()
                || cx.debug_bounds("window-controls").is_some()
        };

        // Wayland windows start client-decorated, then the compositor may
        // choose to draw the frame itself.
        cx.simulate_window_decorations_change(
            window,
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        assert!(controls_shown(cx));
        cx.simulate_window_decorations_change(window, Decorations::Server);
        assert!(!controls_shown(cx));
    }
}
