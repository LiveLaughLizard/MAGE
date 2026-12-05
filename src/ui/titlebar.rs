//! mage draws its own title bar: the icon, the tabs, an empty drag area, and
//! the window buttons. On Linux it asks for client-side decorations and adds resize
//! edges; on Windows the system title bar is hidden and the buttons map to the system's
//! own areas (so snap layouts still work); macOS keeps its traffic lights.

use gpui::AppContext as _;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, CursorStyle, Decorations, InteractiveElement, IntoElement, MouseButton,
    ParentElement, ResizeEdge, StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    px,
};

use super::theme;
use super::view::MageView;

pub const HEIGHT: f32 = 38.;
/// How far from the edge a press starts a resize (client-side decorations only).
const GRIP: f32 = 6.;

pub(super) fn icon() -> std::sync::Arc<gpui::Image> {
    static ICON: std::sync::LazyLock<std::sync::Arc<gpui::Image>> =
        std::sync::LazyLock::new(|| {
            std::sync::Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../assets/icon-64.png").to_vec(),
            ))
        });
    ICON.clone()
}

/// Whether mage draws the window buttons itself.
fn draws_controls(window: &Window) -> bool {
    cfg!(target_os = "windows") || matches!(window.window_decorations(), Decorations::Client { .. })
}

impl MageView {
    pub(super) fn render_title_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // What the tabs may use: the width less the icon, the "+" button, a strip to
        // drag the window by, and the window buttons.
        let controls_width = if draws_controls(window) { 3. * 44. } else { 0. }
            + if self.update.is_some() {
                UPDATE_WIDTH
            } else {
                0.
            };
        let leading_width = if cfg!(target_os = "macos") { 78. } else { 38. };
        let tab_room = f32::from(window.viewport_size().width)
            - leading_width
            - controls_width
            - 40.
            - 36.
            - 8.;
        let leading = if cfg!(target_os = "macos") {
            // Room for the traffic lights.
            div().w(px(78.)).flex_none().into_any_element()
        } else {
            div()
                .flex_none()
                .pl(px(12.))
                .pr(px(6.))
                .child(gpui::img(icon()).size(px(20.)))
                .into_any_element()
        };
        let drag = div()
            .id("title-drag")
            .flex_1()
            .min_w(px(40.))
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .on_mouse_down(MouseButton::Right, |event, window, _| {
                window.show_window_menu(event.position)
            });

        div()
            .id("title-bar")
            .flex()
            .flex_row()
            .items_center()
            .h(px(HEIGHT))
            .flex_none()
            .bg(theme::bg())
            .border_b_1()
            .border_color(theme::border())
            .child(leading)
            .child(
                div()
                    .min_w_0()
                    .flex_shrink()
                    .h_full()
                    .child(self.render_tab_bar(tab_room, cx)),
            )
            .child(drag)
            .when_some(self.render_update_button(cx), |bar, button| {
                bar.child(button)
            })
            .when(draws_controls(window), |bar| bar.child(controls(window)))
            .into_any_element()
    }

    /// "Update available", beside the window buttons, while a newer release is out:
    /// quiet until hovered, and gone when there's nothing to update.
    fn render_update_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use super::view::UpdateState;
        let (label, tip) = match self.update.as_ref()? {
            UpdateState::Available(a) => (
                "Update available".to_owned(),
                format!("mage {} is out: click to install it", a.version),
            ),
            UpdateState::Installing(a) => (
                "Updating\u{2026}".to_owned(),
                format!("Downloading and checking mage {}", a.version),
            ),
            UpdateState::Ready(a) => (
                "Restart to update".to_owned(),
                format!("mage {} is installed: click to restart into it", a.version),
            ),
        };
        let busy = matches!(self.update, Some(UpdateState::Installing(_)));
        Some(
            div()
                .id("update-button")
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .mr(px(6.))
                .px(px(8.))
                .h(px(24.))
                .rounded(px(4.))
                .text_size(theme::SMALL_SIZE)
                .text_color(theme::text_soft())
                .when(!busy, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(theme::raised_high()).text_color(theme::text()))
                })
                .child(gpui::img(download_icon()).size(px(14.)).flex_none())
                .child(label)
                .tooltip(move |_, cx| cx.new(|_| super::view::BarTip(tip.clone().into())).into())
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.update_clicked(cx);
                }))
                .into_any_element(),
        )
    }
}

/// The update button's room in the title bar.
const UPDATE_WIDTH: f32 = 170.;

/// A download arrow in the theme's accent color, drawn from SVG (made again only when
/// the color changes, as with a theme switch).
fn download_icon() -> std::sync::Arc<gpui::Image> {
    static CACHE: std::sync::Mutex<Option<(u32, std::sync::Arc<gpui::Image>)>> =
        std::sync::Mutex::new(None);
    let rgba = gpui::Rgba::from(theme::primary());
    let hex = ((rgba.r * 255.).round() as u32) << 16
        | ((rgba.g * 255.).round() as u32) << 8
        | (rgba.b * 255.).round() as u32;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((color, image)) = cache.as_ref()
        && *color == hex
    {
        return image.clone();
    }
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\" viewBox=\"0 0 16 16\" \
         fill=\"none\" stroke=\"#{hex:06x}\" stroke-width=\"1.6\" stroke-linecap=\"round\" \
         stroke-linejoin=\"round\"><path d=\"M8 2.5v8M4.5 7 8 10.5 11.5 7M3 13.5h10\"/></svg>"
    );
    let image = std::sync::Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Svg,
        svg.into_bytes(),
    ));
    *cache = Some((hex, image.clone()));
    image
}

fn controls(window: &Window) -> AnyElement {
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea, close: bool| {
        div()
            .id(id)
            .w(px(44.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme::text_soft())
            .cursor_pointer()
            .window_control_area(area)
            .map(|d| {
                if close {
                    d.hover(|d| d.bg(theme::error()).text_color(theme::text()))
                } else {
                    d.hover(|d| d.bg(theme::raised_high()).text_color(theme::text()))
                }
            })
            .child(glyph)
    };
    let maximized = window.is_maximized();
    div()
        .flex()
        .flex_row()
        .h_full()
        .flex_none()
        .child(
            button("win-min", "\u{2013}", WindowControlArea::Min, false).on_click(
                |_, window, cx| {
                    cx.stop_propagation();
                    window.minimize_window()
                },
            ),
        )
        .child(
            button(
                "win-max",
                if maximized { "\u{2750}" } else { "\u{25A1}" },
                WindowControlArea::Max,
                false,
            )
            .on_click(|_, window, cx| {
                cx.stop_propagation();
                window.zoom_window()
            }),
        )
        .child(
            button("win-close", "\u{2715}", WindowControlArea::Close, true).on_click(
                |_, window, cx| {
                    cx.stop_propagation();
                    window.remove_window()
                },
            ),
        )
        .into_any_element()
}

/// Invisible strips along the window's edges and corners that resize it, when mage
/// draws its own decorations and the window isn't maximized or tiled.
pub fn resize_handles(window: &Window) -> Vec<AnyElement> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Vec::new();
    };
    if window.is_maximized() || tiling.top || tiling.bottom || tiling.left || tiling.right {
        return Vec::new();
    }
    let grip = px(GRIP);
    let corner = px(GRIP * 2.);
    let edge = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(id).absolute().cursor(cursor).on_mouse_down(
            MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge)
            },
        )
    };
    use CursorStyle::*;
    vec![
        edge("rz-t", ResizeEdge::Top, ResizeUpDown)
            .top_0()
            .left(corner)
            .right(corner)
            .h(grip),
        edge("rz-b", ResizeEdge::Bottom, ResizeUpDown)
            .bottom_0()
            .left(corner)
            .right(corner)
            .h(grip),
        edge("rz-l", ResizeEdge::Left, ResizeLeftRight)
            .left_0()
            .top(corner)
            .bottom(corner)
            .w(grip),
        edge("rz-r", ResizeEdge::Right, ResizeLeftRight)
            .right_0()
            .top(corner)
            .bottom(corner)
            .w(grip),
        edge("rz-tl", ResizeEdge::TopLeft, ResizeUpLeftDownRight)
            .top_0()
            .left_0()
            .size(corner),
        edge("rz-tr", ResizeEdge::TopRight, ResizeUpRightDownLeft)
            .top_0()
            .right_0()
            .size(corner),
        edge("rz-bl", ResizeEdge::BottomLeft, ResizeUpRightDownLeft)
            .bottom_0()
            .left_0()
            .size(corner),
        edge("rz-br", ResizeEdge::BottomRight, ResizeUpLeftDownRight)
            .bottom_0()
            .right_0()
            .size(corner),
    ]
    .into_iter()
    .map(|e| e.into_any_element())
    .collect()
}
