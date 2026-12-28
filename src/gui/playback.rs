use std::{path::Path, time::Duration};

use gpui_kit::component::{
    ActiveTheme, Sizable, WindowExt, button::Button, h_flex, spinner::Spinner, v_flex,
};
use gpui_kit::{App, Context, Div, Entity, Role, TestSupportExt, Window, div, prelude::*};
use gpui_video::{PlayerConfig, PlayerState, Source, VideoPlayer, video_view};

pub(super) fn open(path: &Path, window: &mut Window, cx: &mut App) {
    let title = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let config = PlayerConfig {
        autoplay: true,
        ..Default::default()
    };
    let player = cx.new(|cx| VideoPlayer::new(Source::File(path.to_owned()), config, cx));
    let playback = cx.new(|cx| {
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        Playback { player }
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let size = window.viewport_size();
        let view = playback.clone();
        dialog
            .title(div().truncate().child(title.clone()))
            .width(size.width * 0.9)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, cx| {
                view.read(cx).player.clone().update(cx, VideoPlayer::pause);
            })
            .child(div().h(size.height * 0.65).child(playback.clone()))
    });
}

struct Playback {
    player: Entity<VideoPlayer>,
}

impl Render for Playback {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.player.read(cx);
        let surface = v_flex().size_full().gap_3();
        let frame = h_flex()
            .flex_1()
            .min_h_0()
            .justify_center()
            .bg(cx.theme().muted);
        match player.state() {
            PlayerState::Loading => surface.child(frame.gap_2().child(Spinner::new()).child("Opening video…")),
            PlayerState::Error(error) => surface.child(frame.child(
                div().id("playback-error").test_support().role(Role::Alert).p_4()
                    .child(format!("Couldn’t play this recording: {error}. Check the file and your FFmpeg installation.")),
            )),
            _ => surface
                .child(frame.child(video_view(self.player.clone()).size_full()))
                .child(self.controls(cx)),
        }
    }
}

impl Playback {
    fn controls(&self, cx: &App) -> Div {
        let player = self.player.read(cx);
        let toggle = self.player.clone();
        let label = match player.state() {
            PlayerState::Ended => "Replay",
            PlayerState::Playing | PlayerState::Buffering => "Pause",
            _ => "Play",
        };
        let mut time = timestamp(player.position());
        if let Some(duration) = player.duration() {
            time.push_str(&format!(" / {}", timestamp(duration)));
        }
        h_flex()
            .gap_2()
            .child(
                Button::new("toggle-playback")
                    .small()
                    .label(label)
                    .on_click(move |_, _, cx| toggle.update(cx, VideoPlayer::toggle)),
            )
            .when(player.is_seekable(), |row| {
                row.child(self.skip_button(false))
                    .child(self.skip_button(true))
            })
            .child(div().text_sm().child(time))
            .child(div().flex_1())
            .when(player.state() == PlayerState::Buffering, |row| {
                row.child(Spinner::new().small())
            })
            .when(player.has_audio(), |row| {
                let audio = self.player.clone();
                row.child(
                    Button::new("mute-playback")
                        .small()
                        .label(if player.is_muted() { "Unmute" } else { "Mute" })
                        .on_click(move |_, _, cx| {
                            audio.update(cx, |player, cx| player.set_muted(!player.is_muted(), cx));
                        }),
                )
            })
    }

    fn skip_button(&self, forward: bool) -> Button {
        let player = self.player.clone();
        let (id, label) = if forward {
            ("seek-forward", "Forward 5 s")
        } else {
            ("seek-back", "Back 5 s")
        };
        Button::new(id)
            .small()
            .label(label)
            .on_click(move |_, _, cx| {
                player.update(cx, |player, cx| {
                    let step = Duration::from_secs(5);
                    let target = if forward {
                        player
                            .position()
                            .saturating_add(step)
                            .min(player.duration().unwrap_or(Duration::MAX))
                    } else {
                        player.position().saturating_sub(step)
                    };
                    player.seek(target, cx);
                });
            })
    }
}

fn timestamp(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
