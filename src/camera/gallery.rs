use std::fs::File;
use std::io::{self, Read, Seek};
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use percent_encoding::utf8_percent_encode;
use roxmltree::Document;
use ureq::Agent;

use super::{PATH_SEGMENT, Recording, camera_agent, field, get};

pub(crate) const PAGE_SIZE: usize = 12;
const PREVIEW_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum State {
    Local,
    Remote,
    Conflict,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub name: String,
    pub destination: PathBuf,
    pub size: Option<u64>,
    pub thumbnail: Option<PathBuf>,
    pub state: State,
}

impl Entry {
    fn inspect(file: &Recording<'_>, output: &Path) -> Result<Self> {
        let (_, destination) = file.local_path(output)?;
        let state = match file.already_present(&destination) {
            Ok(true) => State::Local,
            Ok(false) => State::Remote,
            Err(_) => State::Conflict,
        };
        Ok(Self {
            name: file
                .path
                .last()
                .context("missing recording path")?
                .to_string(),
            destination,
            size: file.size,
            thumbnail: None,
            state,
        })
    }
}

pub(crate) fn list(
    address: SocketAddrV4,
    output: &Path,
    page: usize,
    cache: &Path,
    mut emit: impl FnMut(Entry),
) -> Result<usize> {
    let agent = camera_agent(Duration::from_secs(30));
    let base = format!("http://{address}");
    let xml = get(&agent, &format!("{base}/?custom=1&cmd=3015"))?
        .into_body()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .context("reading the camera file list")?;
    let doc = Document::parse(&xml).context("parsing the camera file list")?;
    let (total, files) = recordings(&doc, page)?;
    for file in files {
        let mut entry = Entry::inspect(&file, output)?;
        entry.thumbnail = match entry.state {
            State::Local => local_thumbnail(&entry.destination, cache),
            State::Remote => remote_thumbnail(&agent, &base, &file, cache).ok(),
            State::Conflict => None,
        };
        emit(entry);
    }
    Ok(total)
}

fn recordings<'a>(doc: &'a Document<'_>, page: usize) -> Result<(usize, Vec<Recording<'a>>)> {
    let root = doc.root_element();
    if let Some(status) = field(root, "Status") {
        ensure!(status == "0", "camera returned file-list status {status}");
    }
    let files = root.descendants().filter(|node| node.has_tag_name("File"));
    let total = files.clone().count();
    ensure!(
        total > 0 || root.has_tag_name("LIST"),
        "unrecognized camera file list"
    );
    let entries = files
        .skip(page.saturating_mul(PAGE_SIZE))
        .take(PAGE_SIZE)
        .map(Recording::from_entry)
        .collect::<Result<_>>()?;
    Ok((total, entries))
}

fn remote_thumbnail(
    agent: &Agent,
    base: &str,
    file: &Recording<'_>,
    cache: &Path,
) -> Result<PathBuf> {
    let name = file.path.last().context("missing recording path")?;
    let mut url = base.to_owned();
    for segment in &file.path {
        url.push('/');
        url.extend(utf8_percent_encode(segment, PATH_SEGMENT));
    }
    // Wildlife Cam's PlaybackActivity treats A.JPG as an existing preview.
    if !name.contains("A.JPG") {
        url.push_str("?custom=1&cmd=4001");
    }
    let response = get(agent, &url)?;
    // Bound the read in case the camera ignores the query and returns a movie.
    let mut reader = response.into_body().into_reader().take(PREVIEW_BYTES);
    let mut input = tempfile::tempfile_in(cache)?;
    ensure!(io::copy(&mut reader, &mut input)? > 0, "empty thumbnail");
    input.rewind()?;
    thumbnail(input, "mjpeg", cache)
}

pub(crate) fn local_thumbnail(source: &Path, cache: &Path) -> Option<PathBuf> {
    let format = demuxer(source)?;
    let input = File::open(source).ok()?;
    thumbnail(input, format, cache).ok()
}

fn demuxer(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("mjpeg"),
        "avi" => Some("avi"),
        "mp4" | "mov" | "m4v" => Some("mov"),
        _ => None,
    }
}

fn thumbnail(input: File, format: &str, cache: &Path) -> Result<PathBuf> {
    let image = tempfile::Builder::new().suffix(".jpg").tempfile_in(cache)?;
    // Never let camera data select a playlist demuxer or open other URLs.
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-protocol_whitelist",
            "fd",
            "-f",
            format,
            "-i",
            // A seekable descriptor also handles MP4s with a trailing moov atom.
            "fd:",
        ])
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=256:144:force_original_aspect_ratio=decrease",
        ])
        .args(["-f", "mjpeg", "pipe:1"])
        .stdin(input)
        .stdout(image.as_file().try_clone()?)
        .stderr(Stdio::null())
        .status()?;
    ensure!(
        status.success() && image.as_file().metadata()?.len() > 0,
        "no preview frame"
    );
    Ok(image.into_temp_path().keep()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_playback_previews_for_both_media_types() {
        use std::io::{BufRead, BufReader, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = match server.local_addr().unwrap() {
            std::net::SocketAddr::V4(addr) => addr,
            _ => unreachable!(),
        };
        let (send, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for i in 0..4 {
                let (mut client, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&client);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                requests.push(line.trim().to_owned());
                for header in reader.lines() {
                    if header.unwrap().is_empty() {
                        break;
                    }
                }
                let body = if i == 0 {
                    "<LIST><File><NAME>clip 1.MP4</NAME></File><File><NAME>photo.JPG</NAME></File><File><NAME>001A.JPG</NAME></File></LIST>"
                } else {
                    ""
                };
                write!(
                    client,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            send.send(requests).unwrap();
        });
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            list(address, root.path(), 0, root.path(), |_| {}).unwrap(),
            3
        );
        assert_eq!(
            received.recv_timeout(Duration::from_secs(3)).unwrap(),
            [
                "GET /?custom=1&cmd=3015 HTTP/1.1",
                "GET /DCIM/MOVIE/clip%201.MP4?custom=1&cmd=4001 HTTP/1.1",
                "GET /DCIM/MOVIE/photo.JPG?custom=1&cmd=4001 HTTP/1.1",
                "GET /DCIM/MOVIE/001A.JPG HTTP/1.1"
            ]
        );
    }

    #[test]
    fn detects_local_recording_at_sync_destination() {
        let output = tempfile::tempdir().unwrap();
        let doc = Document::parse(r"<File><NAME>pic.JPG</NAME><FPATH>A:\DCIM\PHOTO\pic.JPG</FPATH><TIME>12:34</TIME><SIZE>3</SIZE></File>").unwrap();
        let file = Recording::from_entry(doc.root_element()).unwrap();
        let inspect = || Entry::inspect(&file, output.path()).unwrap();
        let entry = inspect();
        assert_eq!(entry.state, State::Remote);
        assert_eq!(
            entry.destination,
            output.path().join("DCIM/PHOTO/12-34_pic.JPG")
        );
        std::fs::create_dir_all(entry.destination.parent().unwrap()).unwrap();
        std::fs::write(&entry.destination, b"abc").unwrap();
        assert_eq!(inspect().state, State::Local);
        std::fs::write(&entry.destination, b"a").unwrap();
        assert_eq!(inspect().state, State::Conflict);
    }

    #[test]
    fn pages_camera_xml_and_counts_all_files() {
        let files = "<File><NAME>clip.AVI</NAME></File>".repeat(12);
        let xml = format!("<LIST>{files}<File><NAME>end.JPG</NAME></File></LIST>");
        let doc = Document::parse(&xml).unwrap();
        let (total, files) = recordings(&doc, 1).unwrap();
        assert_eq!(total, 13);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path.last(), Some(&"end.JPG"));
        assert!(recordings(&doc, usize::MAX).unwrap().1.is_empty());
        for xml in ["<LIST><Status>1</Status></LIST>", "<Other/>"] {
            assert!(recordings(&Document::parse(xml).unwrap(), 0).is_err());
        }
    }
}
