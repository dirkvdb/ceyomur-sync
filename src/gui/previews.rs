use std::ops::Range;

use gpui_kit::{
    AnyElement, App, Bounds, Context, Empty, IntoElement, Pixels, Point, UniformListDecoration,
    WeakEntity, Window, prelude::*,
};

use super::{Dashboard, explorer::COLUMNS, worker::SessionRequest};
use crate::camera::gallery::{Preview, local_thumbnail};

pub(super) struct VisiblePreviews(pub WeakEntity<Dashboard>);

impl UniformListDecoration for VisiblePreviews {
    fn compute(
        &self,
        rows: Range<usize>,
        _: Bounds<Pixels>,
        _: Point<Pixels>,
        _: Pixels,
        _: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if let Some(view) = self.0.upgrade()
            && let Some(index) = view.read(cx).next_preview(rows)
        {
            window.defer(cx, move |_, cx| {
                view.update(cx, |view, cx| view.load_preview(index, cx));
            });
        }
        Empty.into_any_element()
    }
}

impl Dashboard {
    fn next_preview(&self, rows: Range<usize>) -> Option<usize> {
        if self.activity.busy || self.library.preview_task.is_some() || self.library.cache.is_none()
        {
            return None;
        }
        (rows.start * COLUMNS..(rows.end * COLUMNS).min(self.library.entries.len())).find(
            |&index| match self.library.entries[index].preview {
                Preview::Local => true,
                Preview::Remote(_) => self.activity.session.is_some(),
                _ => false,
            },
        )
    }

    fn load_preview(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.activity.busy || self.library.preview_task.is_some() {
            return;
        }
        let (Some(file), Some(cache)) =
            (self.library.entries.get(index), self.library.cache.clone())
        else {
            return;
        };
        let load = match &file.preview {
            Preview::Local => {
                let path = file.destination.clone();
                cx.background_spawn(async move { local_thumbnail(&path, cache.path()) })
            }
            Preview::Remote(path) => {
                let Some(session) = &self.activity.session else {
                    return;
                };
                let (reply, result) = async_channel::bounded(1);
                let _ = session.try_send(SessionRequest::Preview {
                    path: path.clone(),
                    cache,
                    reply,
                });
                cx.spawn(async move |_, _| result.recv().await.ok().flatten())
            }
            _ => return,
        };
        // The gallery owns this task: replacing it cancels delivery to the old rows.
        self.library.preview_task = Some(cx.spawn(async move |view, cx| {
            let image = load.await;
            let _ = view.update(cx, |view, cx| {
                view.library.preview_task = None;
                view.library.entries[index].preview =
                    image.map_or(Preview::Unavailable, Preview::Ready);
                cx.notify();
            });
        }));
    }
}
