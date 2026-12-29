use super::{Action, Dashboard, Setting};
use gpui_kit::component::{
    ActiveTheme, Disableable, WindowExt,
    button::{Button, ButtonVariants},
    dialog::Dialog,
    h_flex,
    radio::{Radio, RadioGroup},
    v_flex,
};
use gpui_kit::{App, Div, Entity, FontWeight, WeakEntity, Window, div, prelude::*};

pub(super) fn settings_surface(dialog: Dialog, title: &'static str, window: &Window) -> Dialog {
    dialog
        .title(title)
        .width(window.rem_size() * 38.)
        .overlay_closable(false)
}

pub(super) fn settings_group(cx: &App) -> Div {
    v_flex()
        .gap_3()
        .p_3()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .text_sm()
}

pub(super) fn heading(title: impl IntoElement) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(title)
}

impl Dashboard {
    pub(super) fn open_settings_dialog(view: WeakEntity<Self>, window: &mut Window, cx: &mut App) {
        window.open_dialog(cx, move |dialog, window, cx| {
            let Some(view) = view.upgrade() else {
                return dialog;
            };
            view.read(cx).settings_dialog(
                settings_surface(dialog, "Camera settings", window),
                &view,
                cx,
            )
        });
    }

    fn settings_dialog(&self, dialog: Dialog, view: &Entity<Self>, cx: &App) -> Dialog {
        let weak = view.downgrade();
        let save = weak.clone();
        let cancel = weak.clone();
        let close = weak.clone();
        let busy = self.activity.busy;
        let can_save = self.can_save_settings();
        dialog
            .close_button(!busy)
            .on_cancel(move |_, _, cx| {
                cancel
                    .upgrade()
                    .is_some_and(|view| !view.read(cx).activity.busy)
            })
            .on_close(move |_, _, cx| {
                let _ = close.update(cx, |view, cx| {
                    view.settings.clear();
                    cx.notify();
                });
            })
            .on_ok(move |_, _, cx| {
                save_settings(&save, cx);
                false
            })
            .child(self.settings_fields(view, cx))
            .footer(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("close-settings")
                            .label("Close")
                            .disabled(busy)
                            .on_click({
                                let weak = weak.clone();
                                move |_, window, cx| {
                                    let _ = weak.update(cx, |view, cx| {
                                        if !view.activity.busy {
                                            view.settings.clear();
                                            window.close_dialog(cx);
                                            cx.notify();
                                        }
                                    });
                                }
                            }),
                    )
                    .child(
                        Button::new("save-settings")
                            .primary()
                            .label("Save changes")
                            .disabled(!can_save)
                            .on_click(move |_, _, cx| save_settings(&weak, cx)),
                    ),
            )
    }

    fn settings_fields(&self, view: &Entity<Self>, cx: &App) -> impl IntoElement + use<> {
        let status_color = if self.activity.failed {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Changes are sent to the camera only when you save."),
            )
            .child(settings_group(cx).children(
                self.settings.iter().map(|setting| {
                    setting_field(setting, view.downgrade(), self.activity.busy, cx)
                }),
            ))
            .when_some(self.activity.lines.front(), |body, line| {
                body.child(div().text_sm().text_color(status_color).child(line.clone()))
            })
    }

    fn can_save_settings(&self) -> bool {
        !self.activity.busy
            && self
                .settings
                .iter()
                .any(|setting| setting.selected != setting.original)
    }
}

#[cfg(all(test, feature = "gui-test"))]
#[gpui_kit::test]
async fn settings_dialog_tracks_edits_and_escape_discards_them(cx: &mut gpui_kit::TestAppContext) {
    use crate::{Args, camera::settings::sample_setting};
    use clap::Parser;
    use gpui_kit::test::TestWindowExt;

    cx.update(gpui_kit::init);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Dashboard {
                    args: Args::parse_from(["test"]),
                    activity: Default::default(),
                    events: async_channel::unbounded().0,
                    camera: "Test camera".into(),
                    preferences: Default::default(),
                    page: Default::default(),
                    preference_error: None,
                    library: Default::default(),
                    settings: vec![sample_setting()],
                    panel: Default::default(),
                })
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        Dashboard::open_settings_dialog(view.downgrade(), window, cx);
        window.render_frame(cx);
        assert_eq!(window.find("save-settings").disabled(), Some(true));

        window.click(("2007", 1usize), cx);
        assert_eq!(view.read(cx).settings[0].selected, 1);
        assert_ne!(window.find("save-settings").disabled(), Some(true));

        window.press("escape", cx);
        assert!(view.read(cx).settings.is_empty());
    })
    .unwrap();
}

fn save_settings(view: &WeakEntity<Dashboard>, cx: &mut App) {
    let _ = view.update(cx, |view, cx| {
        if view.can_save_settings() {
            view.start(Action::Save, cx);
        }
    });
}

fn setting_field(
    setting: &Setting,
    view: WeakEntity<Dashboard>,
    busy: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let command = setting.command();
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(heading(setting.label.clone()))
                .when(setting.selected != setting.original, |row| {
                    row.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("Edited"),
                    )
                }),
        )
        .child(
            RadioGroup::horizontal(command)
                .disabled(busy)
                .selected_index(Some(setting.selected))
                .children(setting.options().map(|(value, label)| {
                    Radio::new((command, usize::from(value))).label(label.to_owned())
                }))
                .on_change(move |index, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if !view.activity.busy
                            && let Some(setting) = view
                                .settings
                                .iter_mut()
                                .find(|setting| setting.command() == command)
                        {
                            setting.selected = *index;
                            cx.notify();
                        }
                    });
                }),
        )
}
