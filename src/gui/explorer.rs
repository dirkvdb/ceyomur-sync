use super::*;
use crate::camera::gallery::State;
use gpui_kit::{ObjectFit, img, relative};

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut layout = div()
            .size_full()
            .flex()
            .flex_col()
            .p_5()
            .gap_3()
            .bg(rgb(INK))
            .text_color(rgb(0xf0f6f3));
        if !self.settings.is_empty() {
            layout = layout.child(self.dialog(cx));
        } else if self.history {
            layout = layout
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child("Activity / newest first")
                        .child(self.button(Action::Cancel, cx)),
                )
                .child(
                    div()
                        .id("history")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_sm()
                        .children(
                            self.activity
                                .lines
                                .iter()
                                .map(|line| div().py_2().child(line.clone())),
                        ),
                );
        } else {
            layout = layout.child(self.toolbar(cx)).child(self.gallery(cx));
        }
        let color = match (self.activity.busy, self.activity.failed) {
            (true, _) => 0xffcf89,
            (_, true) => 0xff9f95,
            _ => MINT,
        };
        layout.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().text_color(rgb(color)).child(self.activity.status))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(rgb(MUTED))
                        .child(self.activity.lines.front().cloned().unwrap_or_default()),
                )
                .when(!self.history && self.settings.is_empty(), |bar| {
                    bar.child(self.button(Action::History, cx))
                }),
        )
    }
}

impl Dashboard {
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child("Ceyomur Sync"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!("CY95   /   {}", self.camera)),
                            ),
                    )
                    .children(
                        [Action::Setup, Action::Clock, Action::Live, Action::Settings]
                            .into_iter()
                            .map(|a| self.button(a, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .bg(rgb(0x192a2b))
                    .rounded_lg()
                    .p_2()
                    .child(
                        div()
                            .pl_2()
                            .text_xs()
                            .text_color(rgb(MINT))
                            .child("DESTINATION"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .truncate()
                            .child(self.args.output.display().to_string()),
                    )
                    .child(self.button(Action::Browse, cx))
                    .child(self.button(Action::Sync, cx)),
            )
    }

    fn gallery(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lib = &self.library;
        let pages = lib.total.div_ceil(PAGE_SIZE);
        let source = if lib.local {
            "This computer"
        } else {
            "Camera SD"
        };
        let title = format!("{source}  /  {} files", lib.total);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(self.button(Action::Scan, cx))
                    .child(self.button(Action::Local, cx))
                    .child(
                        div()
                            .pl_2()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child(title),
                    )
                    .when(lib.page > 0, |bar| {
                        bar.child(self.button(Action::Previous, cx))
                    })
                    .when(pages > 1, |bar| {
                        bar.child(format!("{} / {pages}", lib.page + 1))
                    })
                    .when(lib.page + 1 < pages, |bar| {
                        bar.child(self.button(Action::Next, cx))
                    }),
            )
            .child(
                div()
                    .id("files")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(lib.entries.is_empty(), |grid| grid.child(self.empty()))
                    .children(lib.entries.chunks(4).enumerate().map(|(row, files)| {
                        div().flex().pb_2().children(
                            files
                                .iter()
                                .enumerate()
                                .map(|(col, file)| tile(file, 4 * row + col)),
                        )
                    })),
            )
    }

    fn empty(&self) -> impl IntoElement + use<> {
        let (heading, detail) = if self.activity.busy {
            (
                "Working…",
                "Keep this window open. Close mpv to end the livestream.",
            )
        } else if self.activity.failed {
            (
                "Could not load recordings",
                "Open Activity for details, then try again.",
            )
        } else if self.library.local {
            (
                "No local recordings yet",
                "Set up a nearby camera, then choose Scan camera to preview its files.",
            )
        } else {
            (
                "No files shown",
                "Scan camera to refresh the SD card listing.",
            )
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .h(px(230.))
            .bg(rgb(0x152425))
            .rounded_lg()
            .child(div().text_lg().child(heading))
            .child(div().text_sm().text_color(rgb(MUTED)).child(detail))
    }

    fn dialog(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(690.))
                    .h_full()
                    .bg(rgb(0x192a2b))
                    .rounded_xl()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child("Camera settings"),
                    )
                    .child(div().text_sm().text_color(rgb(MUTED)).child(
                        "Choose a value to change it. Close without saving to discard edits.",
                    ))
                    .child(
                        div()
                            .id("choices")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(
                                self.settings
                                    .iter()
                                    .enumerate()
                                    .map(|(row, setting)| self.setting_row(row, setting, cx)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(self.button(Action::Cancel, cx))
                            .child(self.button(Action::Save, cx)),
                    ),
            )
    }

    fn setting_row(
        &self,
        row: usize,
        setting: &Setting,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let changed = setting.selected != setting.original;
        div()
            .flex()
            .flex_col()
            .py_3()
            .gap_2()
            .border_b_1()
            .border_color(rgb(0x354748))
            .child(
                div()
                    .text_sm()
                    .child(setting.label.clone())
                    .when(changed, |label| {
                        label.text_color(rgb(MINT)).child("   • edited")
                    }),
            )
            .child(div().flex().flex_wrap().gap_2().children(
                setting.choices.iter().enumerate().map(|(index, name)| {
                    let selected = setting.selected == index;
                    div()
                        .id(("option", row * 65536 + index))
                        .text_sm()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(if selected { MINT } else { 0x314344 }))
                        .text_color(rgb(if selected { INK } else { 0xe7f0ee }))
                        .child(name.clone())
                        .when(!self.activity.busy, |option| {
                            option
                                .cursor_pointer()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if !view.activity.busy {
                                        view.settings[row].selected = index;
                                        cx.notify();
                                    }
                                }))
                        })
                }),
            ))
    }
}

fn tile(file: &Entry, index: usize) -> impl IntoElement + use<> {
    let (label, color) = match file.state {
        State::Local => ("Saved locally", MINT),
        State::Remote => ("Camera only", 0xf7cb84),
        State::Conflict => ("Local conflict", 0xff9f95),
    };
    let path = file.destination.clone();
    let size = file
        .size
        .map(|bytes| match bytes {
            0..1000 => format!("{bytes} B"),
            1000..1_000_000 => format!("{} KB", bytes / 1000),
            _ => format!("{:.1} MB", bytes as f64 / 1e6),
        })
        .unwrap_or_default();
    let preview = div()
        .h(px(120.))
        .w_full()
        .flex()
        .justify_center()
        .items_center()
        .bg(rgb(0x0b1415))
        .text_sm()
        .text_color(rgb(MUTED));
    let preview = match file.thumbnail.as_ref() {
        Some(image) => preview.child(
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain),
        ),
        None => preview.child("Preview unavailable"),
    };
    div().w(relative(0.25)).px_1().child(
        div()
            .id(("file", index))
            .rounded_lg()
            .overflow_hidden()
            .bg(rgb(0x1d2f30))
            .when(file.state == State::Local, |card| {
                card.cursor_pointer()
                    .hover(|s| s.bg(rgb(0x334949)))
                    .on_click(move |_, _, cx| cx.reveal_path(&path))
            })
            .child(preview)
            .child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().truncate().child(file.name.clone()))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(div().text_color(rgb(color)).child(label))
                            .child(size),
                    ),
            ),
    )
}
