use std::{net::SocketAddrV4, path::Path};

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
                self.complete(result);
            })?;
        Ok(())
    }

    fn complete(&self, result: Result<String>) {
        let _ = self
            .events
            .try_send(Event::Done(result.map_err(|error| format!("{error:#}"))));
    }

    fn run(&self) -> Result<String> {
        match self.action {
            Action::Local => return self.list_local(),
            Action::Setup => {
                setup(&self.args.camera.wake, std::io::sink())?;
                return Ok(format!("{} complete", self.action.label()));
            }
            _ => {}
        }
        self.events
            .send_blocking(Event::Connection(Connection::Connecting))?;
        let mut message = String::new();
        self.args.camera.clone().on_wifi(|address| {
            self.events
                .send_blocking(Event::Connection(Connection::Connected))?;
            // Return errors through on_wifi so it can restore the previous network.
            let result = std::panic::catch_unwind(|| {
                if self.action == Action::Connect {
                    self.session(address)
                } else {
                    self.run_connected(address)
                }
            })
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Camera worker stopped unexpectedly")));
            let _ = self.events.try_send(Event::Connection(Connection::Idle));
            message = result?;
            Ok(())
        })?;
        Ok(message)
    }

    fn run_connected(&self, address: SocketAddrV4) -> Result<String> {
        match self.action {
            Action::Local => return self.list_local(),
            Action::Scan | Action::Sync => return self.list_camera(address),
            Action::Clock => camera::set_date_time(address),
            Action::Live => {
                let (frames, preview) = async_channel::bounded(1);
                self.events.send_blocking(Event::Live(preview))?;
                camera::mjpeg::stream(address, &frames)
            }
            Action::Settings | Action::Save => self.settings_at(address),
            _ => anyhow::bail!("{} is unavailable while connected", self.action.label()),
        }?;
        Ok(format!("{} complete", self.action.label()))
    }

    fn session(&self, address: SocketAddrV4) -> Result<String> {
        let listing = self.list_camera(address)?;
        let (session, jobs) = async_channel::unbounded();
        self.events.send_blocking(Event::Session(session))?;
        self.complete(Ok(listing));
        // Keep the Bluetooth link and Wi-Fi guard alive until the UI closes the channel.
        while let Ok(job) = jobs.recv_blocking() {
            job.complete(job.run_connected(address));
        }
        Ok("Camera disconnected".into())
    }

    fn settings_at(&self, address: SocketAddrV4) -> Result<()> {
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

    fn list_camera(&self, address: SocketAddrV4) -> Result<String> {
        let output = &self.args.output;
        let cache = tempfile::tempdir()?;
        if self.action == Action::Sync {
            std::fs::create_dir_all(output)?;
            camera::sync(address, output, &Progress::new())?;
        }
        let total = gallery::list(address, output, self.page, cache.path(), |entry| {
            let _ = self.events.try_send(Event::File(entry));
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

#[test]
fn camera_session_serves_another_page_until_disconnected() {
    use clap::Parser;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{SocketAddr, TcpListener};

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let SocketAddr::V4(address) = server.local_addr().unwrap() else {
        unreachable!()
    };
    let camera = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut client, _) = server.accept().unwrap();
            for header in BufReader::new(&client).lines() {
                if header.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 7\r\n\r\n<LIST/>"
            )
            .unwrap();
        }
    });
    let (events, received) = async_channel::unbounded();
    let job = |action, page| Job {
        action,
        page,
        args: Args::parse_from(["test"]),
        settings: Vec::new(),
        events: events.clone(),
    };
    let connect = job(Action::Connect, 0);
    let worker = std::thread::spawn(move || {
        let result = connect.session(address);
        connect.complete(result);
    });
    assert!(matches!(received.recv_blocking(), Ok(Event::Listed(0, _))));
    let Ok(Event::Session(session)) = received.recv_blocking() else {
        panic!("expected a session")
    };
    assert!(matches!(received.recv_blocking(), Ok(Event::Done(Ok(_)))));
    session.try_send(job(Action::Scan, 1)).unwrap();
    assert!(matches!(received.recv_blocking(), Ok(Event::Listed(0, _))));
    assert!(matches!(received.recv_blocking(), Ok(Event::Done(Ok(_)))));
    session.close();
    worker.join().unwrap();
    assert!(
        matches!(received.recv_blocking(), Ok(Event::Done(Ok(message))) if message == "Camera disconnected")
    );
    camera.join().unwrap();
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
