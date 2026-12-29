use std::{path::Path, time::Duration};

use gpui_kit::component::{
    ActiveTheme, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    slider::{Slider, SliderEvent, SliderState},
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, KeyBinding, Role, Task, TestSupportExt, Window,
    actions, assets::IconName, div, prelude::*,
};
use gpui_video::{PlayerConfig, PlayerState, Source, VideoPlayer, video_view};

const CONTEXT: &str = "RecordingPlayback";
const SURFACE_CONTEXT: &str = "PlaybackSurface";
const SKIP: Duration = Duration::from_secs(5);
const TIMELINE_REFRESH: Duration = Duration::from_millis(100);

actions!(
    recording_playback,
    [TogglePlayback, SkipBack, SkipForward, ToggleMute]
);

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("space", TogglePlayback, Some(SURFACE_CONTEXT)),
        KeyBinding::new("left", SkipBack, Some(SURFACE_CONTEXT)),
        KeyBinding::new("right", SkipForward, Some(SURFACE_CONTEXT)),
        KeyBinding::new("k", TogglePlayback, Some(CONTEXT)),
        KeyBinding::new("j", SkipBack, Some(CONTEXT)),
        KeyBinding::new("l", SkipForward, Some(CONTEXT)),
        KeyBinding::new("m", ToggleMute, Some(CONTEXT)),
    ]);
}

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
    let playback = cx.new(|cx| Playback::new(player, window, cx));
    let focus = playback.read(cx).surface_focus.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let size = window.viewport_size();
        let view = playback.clone();
        dialog
            .centered()
            .title(div().truncate().child(title.clone()))
            .width(size.width * 0.9)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, cx| {
                view.read(cx).player.clone().update(cx, VideoPlayer::pause);
            })
            .child(div().h(size.height * 0.65).child(playback.clone()))
    });
    focus.focus(window, cx);
}

struct Playback {
    player: Entity<VideoPlayer>,
    timeline: Entity<SliderState>,
    volume: Entity<SliderState>,
    scrubbing: bool,
    surface_focus: FocusHandle,
    ticker: Option<Task<()>>,
}

impl Render for Playback {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.player.read(cx).state();
        let surface = v_flex()
            .size_full()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &TogglePlayback, _, cx| this.toggle(cx)))
            .on_action(cx.listener(|this, _: &SkipBack, _, cx| this.skip(false, cx)))
            .on_action(cx.listener(|this, _: &SkipForward, _, cx| this.skip(true, cx)))
            .on_action(cx.listener(|this, _: &ToggleMute, _, cx| this.toggle_mute(cx)));
        let frame = h_flex()
            .id("playback-surface")
            .track_focus(&self.surface_focus)
            .key_context(SURFACE_CONTEXT)
            .flex_1()
            .min_h_0()
            .justify_center()
            .bg(cx.theme().muted);
        match state {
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
    fn new(player: Entity<VideoPlayer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let timeline = cx.new(|_| SliderState::new().max(1.0).step(0.1));
        let volume = cx.new(|_| SliderState::new().step(5.0).default_value(100.0));
        cx.observe_in(&player, window, |this, _, window, cx| {
            this.player_changed(window, cx)
        })
        .detach();
        cx.subscribe(&timeline, |this, _, event, cx| this.scrub(event, cx))
            .detach();
        cx.subscribe(&volume, |this, _, event, cx| {
            if let SliderEvent::Change(value) = event {
                this.player.update(cx, |player, cx| {
                    player.set_volume(value.start() / 100.0, cx);
                    player.set_muted(false, cx);
                });
            }
        })
        .detach();
        Self {
            player,
            timeline,
            volume,
            scrubbing: false,
            surface_focus: cx.focus_handle(),
            ticker: None,
        }
    }

    fn player_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_timeline(window, cx);
        cx.notify();
        if self.player.read(cx).state() != PlayerState::Playing {
            self.ticker = None;
            return;
        }
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn_in(window, async |view, cx| {
            loop {
                cx.background_executor().timer(TIMELINE_REFRESH).await;
                if view.update_in(cx, Self::sync_timeline).is_err() {
                    break;
                }
            }
        }));
    }

    fn sync_timeline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrubbing {
            return;
        }
        let player = self.player.read(cx);
        let duration = player.duration();
        let position = if player.state() == PlayerState::Ended {
            duration.unwrap_or_else(|| player.position())
        } else {
            player.position().min(duration.unwrap_or(Duration::MAX))
        };
        let seconds = position.as_secs_f32();
        let max = duration.map_or(1.0, |time| time.as_secs_f32());
        let timeline = self.timeline.read(cx);
        if timeline.max_value() == max && timeline.value().start() == seconds {
            return;
        }
        self.timeline.update(cx, |timeline, cx| {
            if timeline.max_value() != max {
                timeline.set_max(max, window, cx);
            }
            timeline.set_value(seconds, window, cx);
        });
        cx.notify();
    }

    fn scrub(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
        self.scrubbing = matches!(event, SliderEvent::Change(_));
        if let SliderEvent::Release(value) = event {
            self.player.update(cx, |player, cx| {
                player.seek(Duration::from_secs_f32(value.start()), cx);
            });
        }
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.player.update(cx, VideoPlayer::toggle);
    }

    fn skip(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.player.update(cx, |player, cx| {
            if !player.is_seekable() {
                return;
            }
            let position = player.position();
            let target = if forward {
                position
                    .saturating_add(SKIP)
                    .min(player.duration().unwrap_or(Duration::MAX))
            } else {
                position.saturating_sub(SKIP)
            };
            if target != position {
                player.seek(target, cx);
            }
        });
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.player.update(cx, |player, cx| {
            if player.has_audio() {
                player.set_muted(!player.is_muted(), cx);
            }
        });
    }

    fn controls(&self, cx: &Context<Self>) -> Div {
        let player = self.player.read(cx);
        let duration = player.duration().filter(|duration| !duration.is_zero());
        let seekable = player.is_seekable();
        v_flex()
            .flex_none()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .when(duration.is_some(), |bar| {
                bar.child(
                    div().px_2().child(
                        Slider::new(&self.timeline)
                            .accessibility_label("Playback position in seconds")
                            .disabled(!seekable),
                    ),
                )
            })
            .child(self.transport(duration, cx))
    }

    fn transport(&self, duration: Option<Duration>, cx: &Context<Self>) -> Div {
        let player = self.player.read(cx);
        let state = player.state();
        let (label, icon) = match state {
            PlayerState::Ended => ("Replay", IconName::RotateCcw),
            PlayerState::Playing | PlayerState::Buffering => ("Pause", IconName::Pause),
            _ => ("Play", IconName::Play),
        };
        let time = Duration::from_secs_f32(self.timeline.read(cx).value().start());
        let time = match duration {
            Some(duration) => format!("{} / {}", timestamp(time), timestamp(duration)),
            None => timestamp(time),
        };
        h_flex()
            .gap_2()
            .child(
                Button::new("toggle-playback")
                    .icon(icon)
                    .accessibility_label(label)
                    .tooltip_with_action(label, &TogglePlayback, Some(CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .when(player.is_seekable(), |row| {
                row.child(self.skip_controls(cx))
            })
            .child(
                div()
                    .id("playback-time")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(time.clone())
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(time),
            )
            .when(state == PlayerState::Buffering, |row| {
                row.child(
                    div()
                        .id("playback-buffering")
                        .role(Role::Status)
                        .aria_label("Buffering")
                        .child(Spinner::new().small()),
                )
            })
            .child(div().flex_1())
            .when(player.has_audio(), |row| row.child(self.audio_controls(cx)))
    }

    fn skip_controls(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .gap_1()
            .child(
                Button::new("seek-back")
                    .ghost()
                    .icon(IconName::Rewind)
                    .accessibility_label("Back 5 seconds")
                    .tooltip_with_action("Back 5 seconds", &SkipBack, Some(CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.skip(false, cx))),
            )
            .child(
                Button::new("seek-forward")
                    .ghost()
                    .icon(IconName::FastForward)
                    .accessibility_label("Forward 5 seconds")
                    .tooltip_with_action("Forward 5 seconds", &SkipForward, Some(CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.skip(true, cx))),
            )
    }

    fn audio_controls(&self, cx: &Context<Self>) -> Div {
        let player = self.player.read(cx);
        let (label, icon) = if player.is_muted() {
            ("Unmute", IconName::VolumeX)
        } else if player.volume() == 0.0 {
            ("Mute", IconName::Volume)
        } else if player.volume() <= 0.5 {
            ("Mute", IconName::Volume1)
        } else {
            ("Mute", IconName::Volume2)
        };
        h_flex()
            .gap_1()
            .pr_2()
            .child(
                Button::new("mute-playback")
                    .ghost()
                    .icon(icon)
                    .accessibility_label(label)
                    .tooltip_with_action(label, &ToggleMute, Some(CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
            )
            .child(
                div()
                    .w_24()
                    .child(Slider::new(&self.volume).accessibility_label("Volume percent")),
            )
    }
}

fn timestamp(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(all(test, feature = "gui-test"))]
mod tests {
    use super::*;
    use gpui_kit::{
        MouseButton, TestAppContext, WindowOptions, point,
        test::{TestEventExt, TestQueryExt, TestWindowExt},
    };
    use gpui_video::video_core::{
        Player,
        audio::{AudioOutputConfig, NullOutput},
    };
    use std::{process::Command, thread, time::Instant};

    fn write_recording(path: &Path) {
        // A high frame rate fills the video packet queue before the FFmpeg AAC decoder
        // has enough input to advance the audio clock, reproducing the stall in a small file.
        let encode = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=128x72:rate=240",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=32000:cl=mono",
                "-t",
                "10",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-c:a",
                "aac",
            ])
            .arg(path)
            .output()
            .expect("FFmpeg with libx264 is required for the playback regression test");
        assert!(
            encode.status.success(),
            "{}",
            String::from_utf8_lossy(&encode.stderr)
        );
    }

    #[test]
    fn local_video_with_aac_plays_to_the_end() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("recording.mp4");
        write_recording(&path);
        let output = NullOutput::new(48_000, 2);
        let config = PlayerConfig {
            autoplay: true,
            audio_output: AudioOutputConfig::Null(output.clone()),
            ..Default::default()
        };
        let player = Player::open(Source::File(path), config).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while matches!(
            player.state(),
            PlayerState::Buffering | PlayerState::Playing
        ) && Instant::now() < deadline
        {
            // Drive the audio device at 2× and consume frames as the view would.
            output.pull(960);
            player.current_frame();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            player.state(),
            PlayerState::Ended,
            "stopped at {:?}",
            player.position()
        );
        assert!(
            player.has_audio(),
            "playback must not fall back to video-only"
        );
        assert!(player.current_frame().unwrap().pts() >= Duration::from_millis(9_800));
    }

    #[gpui_kit::test]
    async fn playback_controls_commit_a_seek_and_adjust_audio(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("recording.mp4");
        write_recording(&path);
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let (handle, view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                    let config = PlayerConfig {
                        audio_output: AudioOutputConfig::Null(NullOutput::new(48_000, 2)),
                        ..Default::default()
                    };
                    let player = cx.new(|cx| VideoPlayer::new(Source::File(path), config, cx));
                    let view = cx.new(|cx| Playback::new(player, window, cx));
                    view.read(cx).surface_focus.clone().focus(window, cx);
                    view
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        let player = cx.update(|cx| view.read(cx).player.clone());

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("toggle-playback").label(), Some("Play"));
            window.press("space", cx);
            assert!(player.read(cx).is_playing());
            window.press("space", cx);
            assert_eq!(player.read(cx).state(), PlayerState::Paused);
        })
        .unwrap();

        let target = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let bounds = window
                    .find_by_label("Playback position in seconds")
                    .bounds();
                let start = bounds.center();
                let target = point(start.x + bounds.size.width / 4.0, start.y);
                window.pointer_move(start, None, cx);
                window.pointer_down(start, MouseButton::Left, cx);
                window.pointer_move(
                    point((start.x + target.x) / 2.0, start.y),
                    Some(MouseButton::Left),
                    cx,
                );
                window.pointer_move(target, Some(MouseButton::Left), cx);
                target
            })
            .unwrap();
        cx.update(|cx| {
            assert!(view.read(cx).scrubbing);
            let timeline = view.read(cx).timeline.read(cx);
            assert_eq!(
                timeline.value().start(),
                7.5,
                "max {}, slider bounds {:?}, target {target:?}",
                timeline.max_value(),
                timeline.bounds()
            );
            assert_eq!(player.read(cx).position(), Duration::ZERO);
        });
        cx.update_window(handle, |_, window, cx| {
            window.pointer_up(target, MouseButton::Left, cx)
        })
        .unwrap();
        cx.update(|cx| {
            assert!(
                !view.read(cx).scrubbing,
                "the pointer release must commit the seek"
            );
            assert_eq!(player.read(cx).position(), Duration::from_millis(7_500));
            assert_eq!(player.read(cx).state(), PlayerState::Paused);
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("mute-playback", cx);
            assert!(player.read(cx).is_muted());
            let volume = window.find_by_label("Volume percent").bounds().center();
            window.pointer_move(volume, None, cx);
            window.pointer_down(volume, MouseButton::Left, cx);
            window.pointer_up(volume, MouseButton::Left, cx);
        })
        .unwrap();
        cx.update(|cx| {
            assert_eq!(player.read(cx).volume(), 0.5);
            assert!(!player.read(cx).is_muted());
        });
    }
}
