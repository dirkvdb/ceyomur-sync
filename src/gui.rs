//! Desktop UI. Only the worker touches Bluetooth, NetworkManager or HTTP.
mod activity;
mod appearance;
mod bundled_themes;
mod explorer;
mod liveview;
mod local;
mod playback;
mod preferences;
mod settings_dialog;
mod transfers;
mod worker;

use crate::camera::{gallery::Entry, settings::Setting};
use crate::{Args, Config, config::Preferences};
use activity::Activity;
use anyhow::{Result, ensure};
use async_channel::Sender;
use clap::{ArgMatches, FromArgMatches, parser::ValueSource};
use gpui_kit::{
    App, Bounds, Context, PathPromptOptions, Window, WindowBounds, WindowOptions, prelude::*, px,
    size,
};

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Sync,
    Setup,
    Clock,
    Live,
    Connect,
    Disconnect,
    Scan,
    Local,
    Settings,
    Save,
    Browse,
    Previous,
    Next,
    Cancel,
    History,
    Transfers,
}

impl Action {
    fn navigation_label(self) -> &'static str {
        match self {
            Self::Browse => "Change folder…",
            Self::Local => "Local files",
            Self::Scan => "Load camera page",
            Self::Previous => "Previous",
            Self::Next => "Next",
            Self::Cancel => "Back to files",
            Self::History => "Activity",
            Self::Transfers => "Transfers",
            _ => unreachable!("not a navigation control"),
        }
    }

    fn is_panel_navigation(self) -> bool {
        matches!(self, Self::Cancel | Self::History | Self::Transfers)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sync => "Sync all",
            Self::Setup => "Set up camera",
            Self::Clock => "Set clock",
            Self::Live => "Livestream",
            Self::Connect => "Connect camera",
            Self::Disconnect => "Disconnect camera",
            Self::Settings => "Camera settings…",
            Self::Save => "Save changes",
            _ => self.navigation_label(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Panel {
    #[default]
    Files,
    History,
    Transfers,
}

enum Event {
    Connection(activity::Connection),
    Session(Sender<worker::Job>),
    Live(async_channel::Receiver<image::Frame>),
    Message(String),
    File(Entry),
    Listed(usize, tempfile::TempDir),
    Settings(Vec<Setting>),
    Transfer(transfers::Update),
    Done(Result<String, String>),
}

struct CameraLog(Sender<Event>);
impl log::Log for CameraLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target().starts_with("ceyomur_sync") && metadata.level() <= log::Level::Info
    }
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let _ = self.0.try_send(Event::Message(record.args().to_string()));
        }
    }
    fn flush(&self) {}
}

#[derive(Default)]
struct Library {
    entries: Vec<Entry>,
    page: usize,
    total: usize,
    local: bool,
    cache: Option<tempfile::TempDir>,
}

struct Dashboard {
    args: Args,
    activity: Activity,
    events: Sender<Event>,
    camera: String,
    preferences: Preferences,
    page: preferences::Page,
    preference_error: Option<String>,
    library: Library,
    settings: Vec<Setting>,
    panel: Panel,
}

fn camera_label(args: &Args) -> String {
    if let Some(mac) = &args.camera.bluetooth {
        return format!("Override: {mac}");
    }
    match Config::load() {
        Ok(Config {
            bluetooth_mac: Some(mac),
            ..
        }) => format!("Saved: {mac}"),
        Ok(_) => "No saved camera".into(),
        Err(error) => format!("Configuration error: {error:#}"),
    }
}

impl Dashboard {
    fn listen(receiver: async_channel::Receiver<Event>, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(view) = this.upgrade() else { break };
                let update = cx.update(|window, cx| Self::handle_event(&view, event, window, cx));
                if update.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_event(
        view: &gpui_kit::Entity<Self>,
        event: Event,
        window: &mut Window,
        cx: &mut App,
    ) {
        let open_settings =
            matches!(&event, Event::Settings(_)) && view.read(cx).settings.is_empty();
        let close =
            matches!(&event, Event::Done(Ok(_))) && view.read(cx).activity.close_after_disconnect;
        if let Event::Live(frames) = &event {
            liveview::open(frames.clone(), window, cx);
        }
        view.update(cx, |view, cx| {
            view.receive(event);
            cx.notify();
        });
        if close && view.update(cx, Dashboard::request_close) {
            window.remove_window();
        }
        if open_settings {
            Self::open_settings_dialog(view.downgrade(), window, cx);
        }
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Connection(state) => self.activity.set_connection(state),
            Event::Session(session) => self.activity.session = Some(session),
            Event::Live(frames) => self.activity.live = Some(frames),
            Event::File(entry) => self.library.entries.push(entry),
            Event::Listed(count, cache) => {
                self.library.total = count;
                self.library.cache = Some(cache);
            }
            Event::Settings(values) => self.settings = values,
            Event::Message(line) => self.activity.push(line),
            Event::Transfer(update) => self.activity.update_transfers(update),
            Event::Done(result) => self.finish_operation(result),
        }
    }

    fn finish_operation(&mut self, result: Result<String, String>) {
        if result.is_err() && self.library.cache.is_none() {
            self.library.entries.clear();
        }
        self.activity.finish(result);
        self.camera = camera_label(&self.args);
    }

    fn request_close(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(frames) = &self.activity.live {
            self.activity.close_after_disconnect = true;
            frames.close();
        } else if !self.activity.busy && self.activity.session.is_some() {
            self.activity.close_after_disconnect = true;
            self.start(Action::Disconnect, cx);
        }
        !self.activity.busy
    }

    fn disconnect(&mut self) {
        if let Some(session) = self.activity.session.take() {
            self.activity.begin(Action::Disconnect.label());
            session.close();
        }
    }

    fn start(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.activity.busy && !action.is_panel_navigation() {
            return;
        }
        cx.notify();
        match action {
            Action::Disconnect => self.disconnect(),
            Action::Browse => self.browse(cx),
            Action::History => self.panel = Panel::History,
            Action::Transfers => self.panel = Panel::Transfers,
            Action::Cancel => self.panel = Panel::Files,
            Action::Previous | Action::Next => self.change_page(action),
            _ => self.run(action, 0),
        }
    }

    fn change_page(&mut self, action: Action) {
        let page = if action == Action::Previous {
            self.library.page.saturating_sub(1)
        } else {
            self.library.page + 1
        };
        let source = if self.library.local {
            Action::Local
        } else {
            Action::Scan
        };
        self.run(source, page);
    }

    fn run(&mut self, action: Action, page: usize) {
        if !self.activity.begin(action.label()) {
            return;
        }
        if matches!(
            action,
            Action::Local | Action::Connect | Action::Scan | Action::Sync | Action::Setup
        ) {
            self.panel = Panel::Files;
            self.library = Library {
                page,
                local: action == Action::Local,
                ..Default::default()
            };
        }
        if action == Action::Sync {
            self.panel = Panel::Transfers;
            self.activity.transfers = Some(transfers::Transfers::Preparing);
        }
        let job = worker::Job {
            action,
            page,
            args: self.args.clone(),
            settings: self.settings.clone(),
            events: self.events.clone(),
        };
        if let Some(session) = &self.activity.session {
            if session.try_send(job).is_err() {
                self.activity.session = None;
                self.activity
                    .finish(Err("Camera session ended. Connect again.".into()));
            }
        } else if let Err(error) = job.spawn() {
            self.activity.finish(Err(error.to_string()));
        }
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let choice = picker.await;
            let _ = this.update(cx, |view, cx| {
                if view.activity.busy {
                    return;
                }
                match choice {
                    Ok(Ok(Some(mut paths))) => {
                        let Some(path) = paths.pop() else { return };
                        let next = Preferences {
                            destination: Some(path.clone()),
                            ..view.preferences.clone()
                        };
                        if view.save_preferences(next) {
                            view.args.output = path;
                            view.run(Action::Local, 0);
                        }
                    }
                    Ok(Ok(None)) => return,
                    Ok(Err(error)) => {
                        view.preference_error = Some(format!("Folder picker: {error:#}"))
                    }
                    Err(_) => view.preference_error = Some("Folder picker unavailable".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn startup_args(matches: &ArgMatches, preferences: &Preferences) -> Result<Args> {
    let mut args = Args::from_arg_matches(matches)?;
    if matches.value_source("output") == Some(ValueSource::DefaultValue)
        && let Some(path) = &preferences.destination
    {
        args.output.clone_from(path);
    }
    Ok(args)
}

pub(super) fn open(matches: &ArgMatches) -> Result<()> {
    ensure!(
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some(),
        "The desktop requires a Wayland or X11 display"
    );
    let preferences = Config::load()
        .map(|config| config.desktop)
        .unwrap_or_default();
    let args = startup_args(matches, &preferences)?;
    let (events, receiver) = async_channel::unbounded();
    log::set_boxed_logger(Box::new(CameraLog(events.clone())))?;
    log::set_max_level(log::LevelFilter::Info);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            playback::init(cx);
            preferences::load_themes(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1080.), px(780.)),
                    cx,
                ))),
                window_min_size: Some(size(px(860.), px(560.))),
                ..gpui_kit::component::TitleBar::window_options()
            };
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("Ceyomur Sync");
                let view = cx.new(|cx: &mut Context<Dashboard>| {
                    Dashboard::listen(receiver, window, cx);
                    let mut view = Dashboard {
                        camera: camera_label(&args),
                        preferences,
                        preference_error: None,
                        page: Default::default(),
                        args,
                        events,
                        activity: Activity::default(),
                        settings: Vec::new(),
                        panel: Panel::Files,
                        library: Library::default(),
                    };
                    view.initialize_preferences(window, cx);
                    view.run(view.preferences.startup_action(), 0);
                    view
                });
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.upgrade()
                        .is_none_or(|view| view.update(cx, Dashboard::request_close))
                });
                view
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    Ok(())
}

#[test]
fn saved_destination_only_replaces_the_default_output() {
    use clap::{CommandFactory, builder::Resettable};

    let preferences = Preferences {
        destination: Some("/saved".into()),
        ..Default::default()
    };
    let command = Args::command().mut_arg("output", |arg| arg.env(Resettable::Reset));
    let default = command.clone().get_matches_from(["test"]);
    let explicit = command.get_matches_from(["test", "./recordings"]);
    assert_eq!(
        startup_args(&default, &preferences).unwrap().output,
        std::path::Path::new("/saved")
    );
    assert_eq!(
        startup_args(&explicit, &preferences).unwrap().output,
        std::path::Path::new("./recordings")
    );
}

#[test]
fn errors_clear_only_partial_listings() {
    use clap::Parser;

    let mut view = Dashboard {
        args: Args::parse_from(["test", "--bluetooth", "00:11:22:33:44:55"]),
        activity: Activity::default(),
        events: async_channel::unbounded().0,
        camera: String::new(),
        preferences: Preferences::default(),
        page: Default::default(),
        preference_error: None,
        library: Library::default(),
        settings: Vec::new(),
        panel: Panel::Files,
    };
    let entry = Entry {
        name: "photo.jpg".into(),
        destination: "photo.jpg".into(),
        size: None,
        thumbnail: None,
        state: crate::camera::gallery::State::Remote,
    };
    view.receive(Event::File(entry.clone()));
    view.receive(Event::Done(Err("scan failed".into())));
    assert!(view.library.entries.is_empty());

    view.receive(Event::File(entry.clone()));
    view.receive(Event::Listed(1, tempfile::tempdir().unwrap()));
    view.receive(Event::Done(Ok("scan complete".into())));
    view.receive(Event::Done(Err("clock failed".into())));
    assert_eq!(view.library.entries, [entry]);
}
