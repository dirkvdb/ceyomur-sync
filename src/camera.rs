use std::fs;
use std::io::ErrorKind;
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use roxmltree::{Document, Node};
use tempfile::NamedTempFile;
use ureq::http::Response;
use ureq::{Agent, Body};

use crate::progress::TransferProgress;

mod action;
mod config;
#[cfg(feature = "gui")]
pub(crate) mod gallery;
mod info;
mod liveview;
#[cfg(feature = "gui")]
pub(crate) mod mjpeg;
#[cfg(feature = "gui")]
pub(crate) mod settings;
pub use action::{format_sd_card, turn_off_wifi};
pub use config::{set_date_time, set_name};
pub use info::dump as info;
pub use liveview::show as live_view;

const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn camera_agent(body_timeout: Duration) -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(body_timeout))
        .build()
        .into()
}

pub fn sync(
    address: SocketAddrV4,
    output: &Path,
    mut progress: impl TransferProgress,
) -> Result<()> {
    let base = format!("http://{address}");
    let agent = camera_agent(Duration::from_secs(300));

    let xml = get(&agent, &format!("{base}/?custom=1&cmd=3015"))
        .context("requesting the camera file list")?
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .context("reading the camera file list")?;
    let listing = Document::parse(&xml).context("parsing the camera file list")?;
    let root = listing.root_element();
    if let Some(status) = field(root, "Status") {
        ensure!(status == "0", "camera returned file-list status {status}");
    }
    let mut entries = root
        .descendants()
        .filter(|node| node.has_tag_name("File"))
        .peekable();
    ensure!(
        entries.peek().is_some() || root.has_tag_name("LIST"),
        "unrecognized camera file-list response: <{}>",
        root.tag_name().name()
    );

    let mut counts = SyncCounts::default();
    let pending = plan_downloads(entries, output, &mut counts);
    progress.queued(pending.iter().map(|file| file.name));
    for (index, file) in pending.iter().enumerate() {
        progress.started(index);
        let result = file.download(&agent, &base, output, index, &mut progress);
        progress.finished(index, &result);
        counts.record(file.name, result);
    }
    counts.finish()?;
    info::log_battery_status(address);
    Ok(())
}

fn plan_downloads<'a, 'input: 'a>(
    entries: impl Iterator<Item = Node<'a, 'input>>,
    output: &Path,
    counts: &mut SyncCounts,
) -> Vec<Recording<'a>> {
    let mut pending = Vec::new();
    for entry in entries {
        let candidate = Recording::from_entry(entry).and_then(|file| {
            let (_, destination) = file.local_path(output)?;
            Ok((file.already_present(&destination)?, file))
        });
        match candidate {
            Ok((false, file)) => pending.push(file),
            Ok((true, _)) => counts.skipped += 1,
            Err(error) => {
                counts.record(field(entry, "NAME").unwrap_or("<missing NAME>"), Err(error))
            }
        }
    }
    pending
}

#[derive(Default)]
struct SyncCounts {
    downloaded: usize,
    skipped: usize,
    failed: usize,
}

impl SyncCounts {
    fn record(&mut self, name: &str, result: Result<bool>) {
        match result {
            Ok(true) => {
                self.downloaded += 1;
                log::info!("Downloaded {name:?}");
            }
            Ok(false) => self.skipped += 1,
            Err(error) => {
                self.failed += 1;
                log::error!("Recording {name:?}: {error:#}");
            }
        }
    }

    fn finish(self) -> Result<()> {
        let Self {
            downloaded,
            skipped,
            failed,
        } = self;
        log::info!("{downloaded} downloaded, {skipped} already present, {failed} failed");
        ensure!(failed == 0, "could not sync {failed} recording(s)");
        Ok(())
    }
}

fn read_command(agent: &Agent, address: SocketAddrV4, query: &str) -> Result<String> {
    get(agent, &format!("http://{address}/?custom=1&cmd={query}"))?
        .into_body()
        .with_config()
        .limit(1024 * 1024)
        .read_to_string()
        .context("reading XML response")
}

fn check_status(xml: &str, command: &str) -> Result<()> {
    let document = Document::parse(xml).context("parsing camera command response")?;
    let root = document.root_element();
    ensure!(
        root.has_tag_name("Function") && field(root, "Cmd") == Some(command),
        "unexpected response to command {command}"
    );
    let status = field(root, "Status").context("camera response is missing Status")?;
    ensure!(
        status == "0",
        "camera command {command} returned status {status}"
    );
    Ok(())
}

fn get(agent: &Agent, url: &str) -> Result<Response<Body>> {
    let response = agent.get(url).call()?;
    ensure!(
        response.status() == 200,
        "unexpected HTTP status {}",
        response.status()
    );
    Ok(response)
}

struct Recording<'a> {
    name: &'a str,
    path: Vec<&'a str>,
    timestamp: Option<String>,
    size: Option<u64>,
}

impl<'a> Recording<'a> {
    fn from_entry(node: Node<'a, '_>) -> Result<Self> {
        let name = field(node, "NAME").context("missing NAME")?;
        ensure!(valid_segment(name), "invalid recording name {name:?}");
        let path = field(node, "FPATH")
            .and_then(|path| dcim_path(path, name))
            .unwrap_or_else(|| vec!["DCIM", "MOVIE", name]);
        let timestamp = field(node, "TIME")
            .filter(|time| !time.is_empty())
            .map(|time| {
                utf8_percent_encode(&time.replace(['/', ':', ' '], "-"), PATH_SEGMENT).to_string()
            });
        let size = field(node, "SIZE")
            .map(str::parse)
            .transpose()
            .context("invalid SIZE in file list")?;
        Ok(Self {
            name,
            path,
            timestamp,
            size,
        })
    }

    fn download(
        &self,
        agent: &Agent,
        base: &str,
        output: &Path,
        index: usize,
        progress: &mut impl TransferProgress,
    ) -> Result<bool> {
        let (directory, destination) = self.local_path(output)?;
        if self.already_present(&destination)? {
            return Ok(false);
        }

        fs::create_dir_all(&directory)?;
        let temporary = self.fetch(agent, base, &directory, index, progress)?;
        match temporary.persist_noclobber(&destination) {
            Ok(_) => Ok(true),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                ensure!(
                    self.already_present(&destination)?,
                    "destination disappeared during sync"
                );
                Ok(false)
            }
            Err(error) => {
                Err(error.error).with_context(|| format!("saving {}", destination.display()))
            }
        }
    }

    /// The local directory and file name for this recording under `output`.
    fn local_path(&self, output: &Path) -> Result<(PathBuf, PathBuf)> {
        let (name, folders) = self.path.split_last().context("missing recording path")?;
        let directory = output.join(folders.iter().collect::<PathBuf>());
        let local_name = match &self.timestamp {
            Some(timestamp) => format!("{timestamp}_{name}"),
            None => (*name).to_owned(),
        };
        let destination = directory.join(local_name);
        Ok((directory, destination))
    }

    /// Download the recording into a temporary file in `directory`, synced to disk.
    fn fetch(
        &self,
        agent: &Agent,
        base: &str,
        directory: &Path,
        index: usize,
        progress: &mut impl TransferProgress,
    ) -> Result<NamedTempFile> {
        let url_path = self
            .path
            .iter()
            .map(|part| utf8_percent_encode(part, PATH_SEGMENT).to_string())
            .collect::<Vec<_>>()
            .join("/");
        let mut temporary = NamedTempFile::with_prefix_in(".ceyomur-sync-", directory)?;
        let body = get(agent, &format!("{base}/{url_path}"))
            .context("requesting recording")?
            .into_body();
        let size = self.size.or_else(|| body.content_length());
        let bytes = progress
            .copy(
                index,
                self.name,
                size,
                body.into_reader(),
                temporary.as_file_mut(),
            )
            .context("reading recording")?;
        if let Some(size) = self.size {
            ensure!(bytes == size, "expected {size} bytes, got {bytes}");
        }
        temporary
            .as_file()
            .sync_all()
            .context("flushing recording to disk")?;
        Ok(temporary)
    }

    fn already_present(&self, destination: &Path) -> Result<bool> {
        let metadata = match fs::symlink_metadata(destination) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).with_context(|| format!("checking {}", destination.display()));
            }
        };
        ensure!(
            metadata.is_file(),
            "{} is not a regular file",
            destination.display()
        );
        if let Some(size) = self.size {
            ensure!(
                metadata.len() == size,
                "{} exists with {} bytes; camera lists {size} bytes",
                destination.display(),
                metadata.len()
            );
        }
        Ok(true)
    }
}

fn field<'a>(node: Node<'a, '_>, tag: &str) -> Option<&'a str> {
    node.children()
        .find(|child| child.has_tag_name(tag))?
        .text()
        .map(str::trim)
}

fn dcim_path<'a>(path: &'a str, name: &str) -> Option<Vec<&'a str>> {
    let path = match path.split_once(':') {
        Some((drive, rest)) if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() => {
            rest
        }
        _ => path,
    };
    let segments: Vec<_> = path
        .trim_start_matches(['/', '\\'])
        .split(['/', '\\'])
        .collect();
    (segments.len() >= 2
        && segments[0].eq_ignore_ascii_case("DCIM")
        && segments.last()?.eq_ignore_ascii_case(name)
        && segments.iter().all(|segment| valid_segment(segment)))
    .then_some(segments)
}

fn valid_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && !segment.contains(['/', '\\', ':'])
        && !segment.chars().any(char::is_control)
}
