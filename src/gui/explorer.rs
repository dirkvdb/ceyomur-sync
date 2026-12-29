use super::{Action, Dashboard, Entry, Panel, activity::Connection, local, playback};
use crate::camera::gallery::{PAGE_SIZE, State};
use gpui_kit::TestSupportExt;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::{
    ActiveTheme, Disableable, IconName, Sizable, TitleBar,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    spinner::Spinner,
    status_bar::StatusBar,
    tag::Tag,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{App, Context, ObjectFit, Role, Window, div, img, prelude::*, relative};

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.title_bar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_4()
                    .map(|body| match self.panel {
                        Panel::Files => body.child(self.gallery(cx)),
                        Panel::History => body.pt_3().child(self.history_panel(cx)),
                        Panel::Transfers => body.pt_3().child(self.transfers_panel(cx)),
                    }),
            )
            .child(self.status_bar(cx))
    }
}

impl Dashboard {
    pub(super) fn button(&self, action: Action, cx: &mut Context<Self>) -> Button {
        Button::new(("command", action as usize))
            .small()
            .label(action.label())
            .when_some(command_icon(action), |button, icon| button.icon(icon))
            .disabled(self.activity.busy && !action.is_panel_navigation())
            .when(action.is_panel_navigation(), |button| button.ghost())
            .on_click(cx.listener(move |view, _, _, cx| view.start(action, cx)))
    }

    fn history_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child("Activity (newest first)")
                    .child(self.button(Action::Cancel, cx)),
            )
            .child(
                v_flex()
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
            )
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> StatusBar {
        let status_color = if self.activity.failed {
            cx.theme().danger
        } else {
            cx.theme().foreground
        };

        StatusBar::new()
            .child(
                h_flex()
                    .gap_2()
                    .overflow_hidden()
                    .when(self.activity.busy, |line| {
                        line.child(Spinner::new().xsmall())
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(status_color)
                            .child(self.activity.status),
                    )
                    .child(
                        div()
                            .truncate()
                            .child(self.activity.lines.front().cloned().unwrap_or_default()),
                    ),
            )
            .when(
                self.panel != Panel::Transfers && self.activity.transfers.is_some(),
                |bar| bar.right(self.button(Action::Transfers, cx)),
            )
            .when(self.panel != Panel::History, |bar| {
                bar.right(self.button(Action::History, cx))
            })
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (action, icon) = if self.activity.connection == Connection::Connected {
            (Action::Disconnect, AssetIcon::WifiOff)
        } else {
            (Action::Connect, AssetIcon::Wifi)
        };
        TitleBar::new()
            .on_close_window(cx.listener(|view, _, window, cx| {
                if view.request_close(cx) {
                    window.remove_window();
                }
            }))
            .child(
                h_flex()
                    .size_full()
                    .pr_2()
                    .gap_2()
                    .min_w_0()
                    .child(div().flex_1())
                    .child(self.camera_menu(cx))
                    .child(
                        Button::new("camera-connection")
                            .small()
                            .ghost()
                            .icon(icon)
                            .accessibility_label(action.label())
                            .tooltip(action.label())
                            .disabled(self.activity.busy)
                            .on_click(cx.listener(move |view, _, _, cx| view.start(action, cx))),
                    )
                    .child(self.connection_indicator(cx))
                    .child(
                        Button::new("app-settings")
                            .small()
                            .ghost()
                            .icon(IconName::Settings)
                            .accessibility_label("Settings")
                            .tooltip("Settings")
                            .disabled(self.activity.busy)
                            .on_click(cx.listener(|_, _, window, cx| {
                                Self::open_preferences(cx.weak_entity(), window, cx);
                            })),
                    ),
            )
    }

    fn camera_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let camera = self.camera.clone();
        let connected = self.activity.session.is_some();
        Button::new("camera-menu")
            .small()
            .ghost()
            .label("CY95")
            .accessibility_label("CY95 camera actions")
            .dropdown_caret(true)
            .disabled(self.activity.busy)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.label(camera.clone());
                for action in [Action::Setup, Action::Clock, Action::Live, Action::Settings] {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(action.label())
                            .disabled(connected && action == Action::Setup)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| view.start(action, cx));
                            }),
                    );
                }
                menu
            })
    }

    fn connection_indicator(&self, cx: &App) -> impl IntoElement + use<> {
        let (label, color) = match self.activity.connection {
            Connection::Idle => ("No active camera session", cx.theme().muted_foreground),
            Connection::Connecting => ("Connecting to camera Wi-Fi", cx.theme().warning),
            Connection::Connected => ("Connected to camera Wi-Fi", cx.theme().success),
            Connection::Failed => ("Camera connection failed", cx.theme().danger),
        };
        div()
            .id("connection-indicator")
            .test_support()
            .role(Role::Status)
            .aria_label(label)
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .flex_none()
            .py_2()
            .child(div().size_1p5().rounded_full().bg(color))
    }

    fn gallery(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(self.gallery_toolbar(cx))
            .child(
                v_flex()
                    .id("files")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_2()
                    .when(self.library.entries.is_empty(), |grid| {
                        grid.child(self.empty())
                    })
                    .children(self.library.entries.chunks(4).map(|files| {
                        h_flex()
                            .items_start()
                            .children(files.iter().map(|file| tile(file, self.activity.busy, cx)))
                    })),
            )
    }

    fn gallery_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lib = &self.library;
        let pages = lib.total.div_ceil(PAGE_SIZE);
        let source = if lib.local {
            "This computer"
        } else {
            "Camera SD"
        };
        h_flex()
            .gap_2()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(self.button(Action::Local, cx))
            .child(
                div()
                    .pl_2()
                    .flex_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{source} · {} files", lib.total)),
            )
            .when(lib.page > 0, |bar| {
                bar.child(self.button(Action::Previous, cx))
            })
            .when(pages > 1, |bar| {
                bar.child(format!("{} / {pages}", lib.page + 1))
            })
            .when(lib.page + 1 < pages, |bar| {
                bar.child(self.button(Action::Next, cx))
            })
            .child(self.button(Action::Sync, cx).outline())
    }

    fn empty(&self) -> Empty {
        let (heading, detail) = if self.activity.busy {
            ("Working…", "Keep this window open.")
        } else if self.activity.failed {
            (
                "Could not load recordings",
                "Open Activity for details, then try again.",
            )
        } else if self.library.local && self.activity.session.is_some() {
            (
                "No local recordings yet",
                "Use Sync all to download recordings from the camera.",
            )
        } else if self.library.local {
            (
                "No local recordings yet",
                "Set up a nearby camera, then use the Wi-Fi button next to CY95 to connect.",
            )
        } else {
            ("No files shown", "The camera reported no recordings.")
        };
        Empty::new().header(
            EmptyHeader::new()
                .title(EmptyTitle::new().child(heading))
                .description(EmptyDescription::new().child(detail)),
        )
    }
}

fn command_icon(action: Action) -> Option<IconName> {
    Some(match action {
        Action::Live => IconName::Play,
        Action::Sync => IconName::ArrowDown,
        Action::Previous => IconName::ChevronLeft,
        Action::Next => IconName::ChevronRight,
        _ => return None,
    })
}

fn tile(file: &Entry, busy: bool, cx: &App) -> impl IntoElement + use<> {
    let (tag, label) = match file.state {
        State::Local => (Tag::secondary(), "Local"),
        State::Remote => (Tag::secondary(), "Camera only"),
        State::Conflict => (Tag::danger(), "Local conflict"),
    };
    let bytes = file.size.map(format_size).unwrap_or_default();
    div().w(relative(0.25)).min_w_0().px_1().child(
        v_flex()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .child(preview(file, cx))
            .child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .child(div().text_sm().truncate().child(file.name.clone()))
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(tag.xsmall().child(label))
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_2()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(bytes),
                                    )
                                    .child(div().size_6().flex_shrink_0().when(
                                        file.state == State::Local
                                            && local::playable(&file.destination),
                                        |slot| slot.child(play_button(file, busy)),
                                    )),
                            ),
                    ),
            ),
    )
}

fn play_button(file: &Entry, busy: bool) -> Button {
    let path = file.destination.clone();
    Button::new(format!("play-{}", path.display()))
        .small()
        .icon(IconName::Play)
        .accessibility_label(format!("Play {}", file.name))
        .disabled(busy)
        .on_click(move |_, window, cx| playback::open(&path, window, cx))
}

fn preview(file: &Entry, cx: &App) -> impl IntoElement + use<> {
    div()
        .h_32()
        .w_full()
        .flex()
        .justify_center()
        .items_center()
        .rounded_t(cx.theme().radius)
        .overflow_hidden()
        .bg(cx.theme().muted)
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .map(|preview| match &file.thumbnail {
            Some(image) => preview.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            None => preview.child("Preview unavailable"),
        })
}

#[cfg(all(test, feature = "gui-test"))]
#[gpui_kit::test]
async fn only_saved_movies_open_playback_and_escape_dismisses_errors(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::Args;
    use clap::Parser;
    use gpui_kit::{component::WindowExt, test::TestWindowExt};

    let folder = tempfile::tempdir().unwrap();
    let entries = [
        ("missing.MP4", State::Local),
        ("photo.jpg", State::Local),
        ("remote.mp4", State::Remote),
        ("conflict.mov", State::Conflict),
    ]
    .map(|(name, state)| Entry {
        name: name.into(),
        destination: folder.path().join(name),
        thumbnail: None,
        state,
        size: None,
    });
    let play = |name| format!("play-{}", folder.path().join(name).display());
    cx.update(gpui_kit::init);
    let (window, _) = cx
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
                    library: super::Library {
                        total: entries.len(),
                        entries: entries.into(),
                        ..Default::default()
                    },
                    settings: Vec::new(),
                    panel: Panel::Files,
                })
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for name in ["photo.jpg", "remote.mp4", "conflict.mov"] {
            assert!(window.try_find(play(name)).is_none());
        }
        for name in ["missing.MP4", "photo.jpg"] {
            let id = format!("reveal-{}", folder.path().join(name).display());
            assert!(window.try_find(id).is_none());
        }
        assert_eq!(
            window.find(play("missing.MP4")).label(),
            Some("Play missing.MP4")
        );
        window.click(play("missing.MP4"), cx);
        assert!(window.has_active_dialog(cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("playback-error").visible());
        window.press("escape", cx);
        assert!(!window.has_active_dialog(cx));
    })
    .unwrap();
}

pub(super) fn format_size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{} KB", bytes / 1000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}
