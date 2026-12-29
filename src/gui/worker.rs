use std::{
    io::{self, Read, Write},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use async_channel::Sender;

use super::{
    Action, Event,
    activity::Connection,
    local,
    transfers::{FileState, Update},
};
use crate::camera::{
    self,
    gallery::{self, Entry, Preview, State},
    settings::{self, Setting},
};
use crate::{
    Args,
    progress::{TransferProgress, copy_with_progress},
    setup,
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub(super) struct Job {
    pub action: Action,
    pub args: Args,
    pub events: Sender<Event>,
    pub settings: Vec<Setting>,
}

pub(super) enum SessionRequest {
    Job(Box<Job>),
    Preview {
        path: String,
        cache: Arc<tempfile::TempDir>,
        reply: Sender<Option<PathBuf>>,
    },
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
            Action::Sync => return self.list_camera(address),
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
        while let Ok(request) = jobs.recv_blocking() {
            match request {
                SessionRequest::Job(job) => job.complete(job.run_connected(address)),
                SessionRequest::Preview { path, cache, reply } => {
                    if !reply.is_closed() {
                        let preview = gallery::remote_thumbnail(address, &path, cache.path()).ok();
                        let _ = reply.try_send(preview);
                    }
                }
            }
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
        if self.action == Action::Sync {
            std::fs::create_dir_all(output)?;
            camera::sync(address, output, self)?;
        }
        self.listed(gallery::list(address, output)?, "camera")
    }

    fn transfer_state(&self, index: usize, state: FileState) {
        let _ = self
            .events
            .try_send(Event::Transfer(Update::File(index, state)));
    }

    fn list_local(&self) -> Result<String> {
        let files = local::files(&self.args.output)?;
        self.listed(
            files.iter().map(|path| local_entry(path)).collect(),
            "this computer",
        )
    }

    fn listed(&self, entries: Vec<Entry>, source: &str) -> Result<String> {
        let count = entries.len();
        self.events
            .send_blocking(Event::Listed(entries, tempfile::tempdir()?))?;
        Ok(format!("{count} files on {source}"))
    }
}

impl TransferProgress for &Job {
    fn queued<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        let _ = self.events.try_send(Event::Transfer(Update::Queue(
            names.map(Into::into).collect(),
        )));
    }

    fn started(&mut self, index: usize) {
        self.transfer_state(index, FileState::Starting);
    }

    fn copy(
        &mut self,
        index: usize,
        _name: &str,
        size: Option<u64>,
        reader: impl Read,
        writer: impl Write,
    ) -> io::Result<u64> {
        let publish = |bytes| self.transfer_state(index, FileState::Downloading { bytes, size });
        let mut bytes = 0;
        let mut last_update = Instant::now();
        publish(bytes);
        let result = copy_with_progress(reader, writer, |written| {
            bytes += written as u64;
            if last_update.elapsed() >= PROGRESS_INTERVAL {
                publish(bytes);
                last_update = Instant::now();
            }
        });
        if bytes > 0 {
            publish(bytes);
        }
        result
    }

    fn finished(&mut self, index: usize, result: &Result<bool>) {
        let state = match result {
            Ok(true) => FileState::Saved,
            Ok(false) => FileState::AlreadyPresent,
            Err(_) => FileState::Failed,
        };
        self.transfer_state(index, state);
    }
}

#[test]
fn camera_session_serves_local_requests_until_disconnected() {
    use clap::Parser;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{SocketAddr, TcpListener};

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let SocketAddr::V4(address) = server.local_addr().unwrap() else {
        unreachable!()
    };
    let camera = std::thread::spawn(move || {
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
    });
    let (events, received) = async_channel::unbounded();
    let output = tempfile::tempdir().unwrap();
    let dcim = output.path().join("DCIM");
    std::fs::create_dir(&dcim).unwrap();
    for index in 0..16 {
        std::fs::write(dcim.join(format!("{index:02}.MP4")), []).unwrap();
    }
    let job = |action| Job {
        action,
        args: Args::parse_from(["test", output.path().to_str().unwrap()]),
        settings: Vec::new(),
        events: events.clone(),
    };
    let connect = job(Action::Connect);
    let worker = std::thread::spawn(move || {
        let result = connect.session(address);
        connect.complete(result);
    });
    assert!(
        matches!(received.recv_blocking(), Ok(Event::Listed(entries, _)) if entries.is_empty())
    );
    let Ok(Event::Session(session)) = received.recv_blocking() else {
        panic!("expected a session")
    };
    assert!(matches!(received.recv_blocking(), Ok(Event::Done(Ok(_)))));
    session
        .try_send(SessionRequest::Job(Box::new(job(Action::Local))))
        .unwrap();
    let Ok(Event::Listed(entries, _)) = received.recv_blocking() else {
        panic!("expected a local listing");
    };
    assert_eq!(entries.len(), 16);
    assert_eq!(entries[0].name, "15.MP4");
    assert!(entries.iter().all(|entry| entry.preview == Preview::Local));
    assert!(matches!(received.recv_blocking(), Ok(Event::Done(Ok(_)))));
    session.close();
    worker.join().unwrap();
    assert!(
        matches!(received.recv_blocking(), Ok(Event::Done(Ok(message))) if message == "Camera disconnected")
    );
    camera.join().unwrap();
}

#[test]
fn sync_reports_pending_files_and_bytes_before_finishing_each_download() {
    use clap::Parser;
    use std::{net::TcpListener, sync::mpsc, thread};

    let output = tempfile::tempdir().unwrap();
    let folder = output.path().join("DCIM/MOVIE");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("saved.JPG"), b"yes").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let std::net::SocketAddr::V4(address) = server.local_addr().unwrap() else {
        unreachable!()
    };
    let (release, chunks) = mpsc::channel();
    let camera = thread::spawn(move || serve_sync_recordings(&server, &chunks));
    let (events, received) = async_channel::unbounded();
    let job = Job {
        action: Action::Sync,
        args: Args::parse_from(["test", output.path().to_str().unwrap()]),
        events,
        settings: Vec::new(),
    };
    let worker = thread::spawn(move || camera::sync(address, &job.args.output, &job));
    let next = || {
        received
            .recv_blocking()
            .expect("sync event before worker exits")
    };
    let Event::Transfer(Update::Queue(names)) = next() else {
        panic!("expected the queue before any file updates");
    };
    assert_eq!(names, ["new.JPG", "short.JPG"]);
    assert!(matches!(
        next(),
        Event::Transfer(Update::File(0, FileState::Starting))
    ));
    assert!(matches!(
        next(),
        Event::Transfer(Update::File(
            0,
            FileState::Downloading {
                bytes: 0,
                size: Some(32768)
            }
        ))
    ));
    thread::sleep(PROGRESS_INTERVAL);
    release.send(()).unwrap();
    assert!(matches!(
        next(),
        Event::Transfer(Update::File(
            0,
            FileState::Downloading {
                bytes: 1..=16384,
                size: Some(32768)
            }
        ))
    ));
    assert!(!folder.join("new.JPG").exists());
    release.send(()).unwrap();
    let changes: Vec<_> = std::iter::from_fn(|| received.recv_blocking().ok()).collect();
    assert!(
        changes
            .iter()
            .any(|event| matches!(event, Event::Transfer(Update::File(0, FileState::Saved))))
    );
    assert!(matches!(
        changes.last(),
        Some(Event::Transfer(Update::File(1, FileState::Failed)))
    ));
    assert!(worker.join().unwrap().is_err());
    camera.join().unwrap();
    assert_eq!(std::fs::read(folder.join("saved.JPG")).unwrap(), b"yes");
    assert_eq!(std::fs::read(folder.join("new.JPG")).unwrap().len(), 32768);
    assert!(!folder.join("short.JPG").exists());
}

#[cfg(test)]
fn serve_sync_recordings(server: &std::net::TcpListener, chunks: &std::sync::mpsc::Receiver<()>) {
    use std::io::{BufRead, BufReader};

    let listing = concat!(
        "<LIST><File><NAME>saved.JPG</NAME><SIZE>3</SIZE></File>",
        "<File><NAME>new.JPG</NAME></File>",
        "<File><NAME>short.JPG</NAME><SIZE>5</SIZE></File></LIST>"
    );
    for (path, len) in [
        ("/?custom=1&cmd=3015", listing.len()),
        ("/DCIM/MOVIE/new.JPG", 32768),
        ("/DCIM/MOVIE/short.JPG", 1),
    ] {
        let (mut client, _) = server.accept().unwrap();
        let mut lines = BufReader::new(&client).lines();
        assert_eq!(
            lines.next().unwrap().unwrap(),
            format!("GET {path} HTTP/1.1")
        );
        for header in lines {
            if header.unwrap().is_empty() {
                break;
            }
        }
        write!(
            client,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {len}\r\n\r\n"
        )
        .unwrap();
        match path {
            "/DCIM/MOVIE/new.JPG" => {
                for _ in 0..2 {
                    chunks.recv_timeout(Duration::from_secs(5)).unwrap();
                    client.write_all(&[0; 16384]).unwrap();
                }
            }
            "/DCIM/MOVIE/short.JPG" => client.write_all(b"x").unwrap(),
            _ => client.write_all(listing.as_bytes()).unwrap(),
        }
    }
}

fn local_entry(path: &Path) -> Entry {
    Entry {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        destination: path.to_owned(),
        size: path.metadata().ok().map(|m| m.len()),
        preview: Preview::Local,
        state: State::Local,
    }
}
