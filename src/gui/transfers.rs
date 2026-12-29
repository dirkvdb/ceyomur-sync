use gpui_kit::component::{
    ActiveTheme, StyledExt, h_flex, progress::Progress, tooltip::Tooltip, v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Role, SharedString, TestSupportExt, div, prelude::*, rems,
    uniform_list,
};

use super::{Action, Dashboard, explorer::format_size};

pub(super) enum Update {
    Queue(Vec<SharedString>),
    File(usize, FileState),
}

pub(super) enum Transfers {
    Preparing,
    Listed(Vec<Transfer>),
    Unavailable,
}

pub(super) struct Transfer {
    name: SharedString,
    state: FileState,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FileState {
    Queued,
    Starting,
    Downloading { bytes: u64, size: Option<u64> },
    Saved,
    AlreadyPresent,
    Failed,
    NotTransferred,
}

impl Transfers {
    pub(super) fn queued(names: Vec<SharedString>) -> Self {
        Self::Listed(
            names
                .into_iter()
                .map(|name| Transfer {
                    name,
                    state: FileState::Queued,
                })
                .collect(),
        )
    }

    pub(super) fn update(&mut self, index: usize, state: FileState) {
        if let Self::Listed(files) = self
            && let Some(file) = files.get_mut(index)
        {
            file.state = state;
        }
    }

    pub(super) fn finish(&mut self) {
        match self {
            Self::Preparing => *self = Self::Unavailable,
            Self::Listed(files) => {
                for file in files {
                    file.state = match file.state {
                        FileState::Queued => FileState::NotTransferred,
                        FileState::Starting | FileState::Downloading { .. } => FileState::Failed,
                        state => state,
                    };
                }
            }
            Self::Unavailable => {}
        }
    }
}

impl FileState {
    fn percent(self) -> f32 {
        match self {
            Self::Downloading {
                bytes,
                size: Some(size),
            } if size > 0 => (100. * bytes as f32 / size as f32).min(100.),
            Self::Saved => 100.,
            _ => 0.,
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::Queued => "Queued".into(),
            Self::Starting => "Starting…".into(),
            Self::Downloading {
                size: Some(size), ..
            } if size > 0 => format!("{}%", self.percent().floor()).into(),
            Self::Downloading { bytes, .. } => format!("{} downloaded", format_size(bytes)).into(),
            Self::Saved => "Saved".into(),
            Self::AlreadyPresent => "Already present".into(),
            Self::Failed => "Failed".into(),
            Self::NotTransferred => "Not transferred".into(),
        }
    }

    fn indeterminate(self) -> bool {
        matches!(
            self,
            Self::Starting
                | Self::Downloading {
                    size: None | Some(0),
                    ..
                }
        )
    }
}

impl Dashboard {
    pub(super) fn transfers_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .justify_between()
                    .pb_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().font_semibold().child("Transfers"))
                    .child(self.button(Action::Cancel, cx)),
            )
            .child(self.transfer_list(cx))
    }

    fn transfer_list(&self, cx: &Context<Self>) -> AnyElement {
        let message = match &self.activity.transfers {
            Some(Transfers::Preparing) => "Preparing download list…",
            Some(Transfers::Listed(files)) if !files.is_empty() => {
                return uniform_list(
                    "transfer-list",
                    files.len(),
                    cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                        let Some(Transfers::Listed(files)) = &view.activity.transfers else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|slot| {
                                files.get(slot).map(|file| transfer_row(file, slot, cx))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .into_any_element();
            }
            Some(Transfers::Listed(_)) => "No files queued for download",
            _ => "No download list available",
        };
        div()
            .py_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(message)
            .into_any_element()
    }
}

#[cfg(all(test, feature = "gui-test"))]
#[gpui_kit::test]
async fn sync_shows_file_progress_and_keeps_transfers_accessible_while_busy(
    cx: &mut gpui_kit::TestAppContext,
) {
    use super::{Event, Panel, worker::SessionRequest};
    use crate::Args;
    use clap::Parser;
    use gpui_kit::test::TestWindowExt;

    let (session, jobs) = async_channel::unbounded();
    let (events, received) = async_channel::unbounded();
    cx.update(gpui_kit::init);
    let (window, _) = cx
        .update(|cx| {
            let events = events.clone();
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| {
                    Dashboard::listen(received, window, cx);
                    Dashboard {
                        args: Args::parse_from(["test"]),
                        activity: super::Activity {
                            session: Some(session),
                            ..Default::default()
                        },
                        events,
                        camera: "Test camera".into(),
                        preferences: Default::default(),
                        page: Default::default(),
                        preference_error: None,
                        library: Default::default(),
                        settings: Vec::new(),
                        panel: Panel::Files,
                    }
                })
            })
        })
        .await
        .unwrap();
    let button = |action| ("command", action as usize);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(button(Action::Sync), cx);
    })
    .unwrap();
    assert!(matches!(jobs.try_recv(), Ok(SessionRequest::Job(job)) if job.action == Action::Sync));
    events
        .try_send(Event::Transfer(Update::Queue(vec![
            "sample.MP4".into(),
            "photo.JPG".into(),
        ])))
        .unwrap();
    events
        .try_send(Event::Transfer(Update::File(
            0,
            FileState::Downloading {
                bytes: 42,
                size: Some(100),
            },
        )))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let progress = window.find(("file-progress", 0usize));
        let row = window.find(("transfer-file", 0usize));
        assert_eq!(row.label(), Some("sample.MP4"));
        assert_eq!(progress.role(), Some(Role::ProgressIndicator));
        assert_eq!(progress.numeric_value(), Some(42.));
        assert!(
            progress.visible() && progress.bounds().size.height < row.bounds().size.height / 4.,
            "row: {:?}, progress: {:?}",
            row.bounds(),
            progress.bounds()
        );
        assert_eq!(
            window
                .within(("transfer-file", 0usize))
                .find("transfer-state")
                .label(),
            Some("42%")
        );
        assert_eq!(
            window
                .within(("transfer-file", 1usize))
                .find("transfer-state")
                .label(),
            Some("Queued")
        );
        window.click(button(Action::Cancel), cx);
        assert!(window.try_find(("file-progress", 0usize)).is_none());
        window.click(button(Action::Transfers), cx);
        window.render_frame(cx);
        assert!(window.find(("transfer-file", 0usize)).visible());
    })
    .unwrap();
}

fn transfer_row(file: &Transfer, slot: usize, cx: &App) -> impl IntoElement + use<> {
    let name = file.name.clone();
    let state = file.state;
    let label = state.label();
    // Queue slots are assigned once per batch and never reordered, even for duplicate names.
    v_flex()
        .id(("transfer-file", slot))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .w_full()
        .gap_1()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .gap_3()
                .child(
                    div()
                        .id("name")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                        .child(file.name.clone()),
                )
                .child(
                    div()
                        .id("transfer-state")
                        .test_support()
                        .aria_label(label.clone())
                        .flex_none()
                        .text_sm()
                        .text_color(if state == FileState::Failed {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(label),
                ),
        )
        .child(
            Progress::new(("file-progress", slot))
                .accessibility_label(format!("Download progress for {}", file.name))
                .value(state.percent())
                .loading(state.indeterminate())
                .h(rems(0.125)),
        )
}
