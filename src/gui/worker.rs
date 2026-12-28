use std::path::Path;

use anyhow::Result;
use async_channel::Sender;

use super::{Action, Event, activity::Connection, local};
use crate::camera::{
    self,
    gallery::{self, Entry, PAGE_SIZE, State},
    settings::{self, Setting},
};
use crate::{Args, Progress, setup};

pub(super) struct Job {
    pub action: Action,
    pub args: Args,
    pub events: Sender<Event>,
    pub settings: Vec<Setting>,
    pub page: usize,
}

impl Job {
    pub fn spawn(self) -> std::io::Result<()> {
        // NetworkManager creates its own Tokio runtime; keep it off GPUI's event loop.
        std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| self.run())
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Camera worker stopped unexpectedly")));
                let _ = self
                    .events
                    .send_blocking(Event::Done(result.map_err(|error| format!("{error:#}"))));
            })?;
        Ok(())
    }

    fn run(&self) -> Result<String> {
        match self.action {
            Action::Local => return self.list_local(),
            Action::Scan | Action::Sync => return self.list_camera(),
            Action::Setup => setup(&self.args.camera.wake, std::io::sink()),
            Action::Clock => self.on_wifi(camera::set_date_time),
            Action::Live => self.on_wifi(camera::live_view),
            Action::Settings | Action::Save => self.on_wifi(|address| self.settings_at(address)),
            _ => unreachable!("local UI controls are handled by the view"),
        }?;
        Ok(format!("{} complete", self.action.label()))
    }

    fn on_wifi(&self, operation: impl FnOnce(std::net::SocketAddrV4) -> Result<()>) -> Result<()> {
        self.events
            .send_blocking(Event::Connection(Connection::Connecting))?;
        self.args.camera.clone().on_wifi(|address| {
            self.events
                .send_blocking(Event::Connection(Connection::Connected))?;
            let result = operation(address);
            let _ = self.events.try_send(Event::Connection(Connection::Idle));
            result
        })
    }

    fn settings_at(&self, address: std::net::SocketAddrV4) -> Result<()> {
        let values = if self.action == Action::Save {
            settings::save(address, &self.settings)?
        } else {
            settings::load(address)?
        };
        anyhow::ensure!(
            !values.is_empty(),
            "No editable settings reported by camera"
        );
        self.events.send_blocking(Event::Settings(values))?;
        Ok(())
    }

    fn list_camera(&self) -> Result<String> {
        let mut total = 0;
        let output = &self.args.output;
        let cache = tempfile::tempdir()?;
        self.on_wifi(|address| {
            if self.action == Action::Sync {
                std::fs::create_dir_all(output)?;
                camera::sync(address, output, &Progress::new())?;
            }
            total = gallery::list(address, output, self.page, cache.path(), |entry| {
                let _ = self.events.try_send(Event::File(entry));
            })?;
            Ok(())
        })?;
        self.events.send_blocking(Event::Listed(total, cache))?;
        Ok(format!("{total} files on camera"))
    }

    fn list_local(&self) -> Result<String> {
        let files = local::files(&self.args.output)?;
        let cache = tempfile::tempdir()?;
        for path in files.iter().skip(self.page * PAGE_SIZE).take(PAGE_SIZE) {
            self.events
                .send_blocking(Event::File(local_entry(path, cache.path())))?;
        }
        self.events
            .send_blocking(Event::Listed(files.len(), cache))?;
        Ok(format!("{} files on this computer", files.len()))
    }
}

fn local_entry(path: &Path, cache: &Path) -> Entry {
    Entry {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        destination: path.to_owned(),
        size: path.metadata().ok().map(|m| m.len()),
        thumbnail: gallery::local_thumbnail(path, cache),
        state: State::Local,
    }
}
