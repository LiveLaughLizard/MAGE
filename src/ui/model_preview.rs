//! An orbit camera for binary glTF files displayed alongside generated images.

mod mesh;
mod meshopt;

use super::theme;
use gpui::{
    Context, MouseButton, MouseMoveEvent, Pixels, Point, RenderImage, ScrollWheelEvent, Window,
    div, prelude::*, px,
};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, PartialEq)]
struct Camera {
    pitch: f32,
    yaw: f32,
    zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pitch: 0.18,
            yaw: -0.4,
            zoom: 1.18,
        }
    }
}

/// Keep the geometry only while this gallery item is visible.
#[derive(gpui::IntoElement)]
pub(super) struct Preview {
    pub path: PathBuf,
    pub entry: usize,
    pub slot: usize,
}

impl gpui::RenderOnce for Preview {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let key = gpui::SharedString::from(format!(
            "glb-{}-{}-{}",
            self.entry,
            self.slot,
            self.path.display()
        ));
        window.use_keyed_state(key, cx, |_, cx| ModelPreview::new(self.path, cx))
    }
}

struct ModelPreview {
    path: PathBuf,
    model: Option<Arc<mesh::Model>>,
    error: Option<String>,
    camera: Camera,
    last: Option<Point<Pixels>>,
    frame: Option<Arc<RenderImage>>,
    drawing: bool,
}

impl ModelPreview {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        cx.on_release(|viewer, cx| {
            if let Some(frame) = viewer.frame.take() {
                cx.drop_image(frame, None);
            }
        })
        .detach();
        let source = path.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    std::panic::catch_unwind(|| mesh::Model::load(&source))
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Invalid GLB data.")))
                })
                .await;
            let _ = this.update(cx, |viewer, cx| {
                match loaded {
                    Ok(model) => {
                        viewer.model = Some(Arc::new(model));
                        viewer.draw(cx);
                    }
                    Err(error) => viewer.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            path,
            model: None,
            error: None,
            camera: Camera::default(),
            last: None,
            frame: None,
            drawing: false,
        }
    }

    // Coalesce motion while the previous frame renders. Idle previews do no work.
    fn draw(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.model.clone() else {
            return;
        };
        if self.drawing {
            return;
        }
        self.drawing = true;
        let camera = self.camera;
        cx.spawn(async move |this, cx| {
            let frame = cx
                .background_executor()
                .spawn(async move {
                    Arc::new(RenderImage::new(vec![image::Frame::new(
                        model.render(camera),
                    )]))
                })
                .await;
            let _ = this.update(cx, |viewer, cx| {
                if let Some(old) = viewer.frame.replace(frame) {
                    cx.drop_image(old, None);
                }
                viewer.drawing = false;
                if camera != viewer.camera {
                    viewer.draw(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ModelPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let url = reqwest::Url::from_file_path(&self.path).ok();
        let picture = match &self.frame {
            Some(frame) => gpui::img(frame.clone()).size_full().into_any_element(),
            None => div()
                .text_color(theme::muted())
                .child(
                    self.error
                        .clone()
                        .unwrap_or_else(|| "Loading model…".into()),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(theme::SMALL_SIZE)
            .child(
                div()
                    .id("orbit")
                    .w(px(mesh::WIDTH as f32))
                    .h(px(mesh::HEIGHT as f32))
                    .bg(theme::raised())
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            this.last = Some(event.position);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if !event.dragging() {
                            this.last = None;
                            return;
                        }
                        if let Some(last) = this.last.replace(event.position) {
                            this.camera.yaw += f32::from(event.position.x - last.x) * 0.012;
                            this.camera.pitch = (this.camera.pitch
                                + f32::from(event.position.y - last.y) * 0.012)
                                .clamp(-1.57, 1.57);
                            this.draw(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                        let delta = f32::from(event.delta.pixel_delta(px(20.)).y);
                        this.camera.zoom =
                            (this.camera.zoom * (delta * 0.005).exp()).clamp(0.3, 5.);
                        this.draw(cx);
                        cx.stop_propagation();
                    }))
                    .child(picture),
            )
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .text_color(theme::muted())
                    .child("Drag to rotate · Scroll to zoom")
                    .child(
                        div()
                            .id("reset-camera")
                            .cursor_pointer()
                            .text_color(theme::secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.camera = Camera::default();
                                this.draw(cx);
                            }))
                            .child("Reset"),
                    )
                    .child(
                        div()
                            .id("open-model")
                            .cursor_pointer()
                            .text_color(theme::secondary())
                            .on_click(move |_, _, cx| {
                                if let Some(url) = &url {
                                    cx.open_url(url.as_str())
                                }
                            })
                            .child("Open GLB ↗"),
                    ),
            )
    }
}
