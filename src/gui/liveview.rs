use std::{collections::VecDeque, sync::Arc};

use async_channel::Receiver;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, spinner::Spinner};
use gpui_kit::{
    App, Context, ObjectFit, RenderImage, Role, TestSupportExt, Window, div, img, prelude::*,
};
use image::Frame;

pub(super) fn open(frames: Receiver<Frame>, window: &mut Window, cx: &mut App) {
    let preview = cx.new(|cx| LiveView::new(frames.clone(), cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let size = window.viewport_size();
        let frames = frames.clone();
        dialog
            .title("Livestream")
            .width(size.width * 0.9)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, _| {
                frames.close();
            })
            .child(div().h(size.height * 0.65).child(preview.clone()))
    });
}

#[derive(Default)]
struct LiveView {
    images: VecDeque<Arc<RenderImage>>,
    ended: bool,
}

impl LiveView {
    fn new(frames: Receiver<Frame>, cx: &mut Context<Self>) -> Self {
        let cleanup = frames.clone();
        cx.on_release(move |view, cx| {
            cleanup.close();
            for image in view.images.drain(..) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(frame) = frames.recv().await {
                if this.update(cx, |view, cx| view.display(frame, cx)).is_err() {
                    break;
                }
            }
            let _ = this.update(cx, |view, cx| {
                view.ended = true;
                cx.notify();
            });
        })
        .detach();
        Self::default()
    }

    fn display(&mut self, frame: Frame, cx: &mut Context<Self>) {
        self.images.push_back(Arc::new(RenderImage::new([frame])));
        // As in gpui-video, keep three previous images for in-flight GPU work.
        if self.images.len() > 4
            && let Some(old) = self.images.pop_front()
        {
            cx.drop_image(old, None);
        }
        cx.notify();
    }
}

impl Render for LiveView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = h_flex().size_full().justify_center().bg(cx.theme().muted);
        if self.ended {
            surface
                .id("livestream-error")
                .test_support()
                .role(Role::Alert)
                .p_4()
                .child(
                    "Livestream stopped. Check the camera connection or open Activity for details.",
                )
        } else if let Some(frame) = self.images.back() {
            surface
                .id("livestream-frame")
                .test_support()
                .role(Role::Image)
                .aria_label("Live camera preview")
                .child(
                    img(frame.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            surface
                .id("livestream-loading")
                .test_support()
                .role(Role::Status)
                .gap_2()
                .child(Spinner::new())
                .child("Opening livestream…")
        }
    }
}

#[cfg(all(test, feature = "gui-test"))]
#[gpui_kit::test]
async fn preview_displays_frames_and_escape_cancels_the_stream(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;

    cx.update(gpui_kit::init);
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(Default::default(), cx, |_, cx| {
                cx.new(|_| gpui_kit::EmptyView)
            })
        })
        .await
        .unwrap();
    let (tx, rx) = async_channel::bounded(1);
    cx.update_window(window, |_, window, cx| {
        open(rx, window, cx);
        window.render_frame(cx);
        assert!(window.find("livestream-loading").visible());
    })
    .unwrap();
    for _ in 0..6 {
        tx.try_send(Frame::new(image::RgbaImage::new(16, 9)))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("livestream-frame").visible());
        })
        .unwrap();
    }
    cx.update_window(window, |_, window, cx| {
        window.press("escape", cx);
        assert!(!window.has_active_dialog(cx));
    })
    .unwrap();
    assert!(tx.is_closed());
}
