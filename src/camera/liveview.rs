//! Showing the camera's live view in a video player.

use std::net::SocketAddrV4;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use roxmltree::Document;

use super::{camera_agent, field, read_command};

pub(super) const INFO_QUERY: &str = "3012";
/// Where the vendor app opens the live view when the camera reports no URL.
const DEFAULT_PORT: u16 = 8192;
const PLAYER: &str = "mpv";

/// Show the camera's live view in mpv and return once the player is closed.
pub fn show(address: SocketAddrV4) -> Result<()> {
    let agent = camera_agent(Duration::from_secs(10));
    let xml = read_command(&agent, address, INFO_QUERY)
        .context("asking the camera for its live view URL")?;
    let url = stream_url(&xml, address)?;
    log::info!("Opening the live view {url} in {PLAYER}; close the player to finish");
    let status = Command::new(PLAYER)
        .args([
            "--profile=low-latency",
            // The MJPEG stream has no timestamps: show each frame as it arrives
            // instead of letting FFmpeg invent timing and warn about it.
            "--untimed",
            "--no-correct-pts",
            "--msg-level=lavf=error,ffmpeg/demuxer=error",
            "--title=Camera live view",
        ])
        .arg(&url)
        .status()
        .with_context(|| format!("starting {PLAYER}; is it installed (see `devenv shell`)?"))?;
    ensure!(status.success(), "{PLAYER} {status}");
    Ok(())
}

/// The first URL among the camera's information strings, or the vendor app's
/// default live view address.
pub(super) fn stream_url(xml: &str, address: SocketAddrV4) -> Result<String> {
    let document = Document::parse(xml).context("parsing the camera information")?;
    let root = document.root_element();
    let status = field(root, "Status").unwrap_or("missing");
    ensure!(
        status == "0",
        "camera information query returned status {status}"
    );
    let reported = root
        .children()
        .filter(|node| node.has_tag_name("String"))
        .filter_map(|node| node.text())
        .map(str::trim)
        .find(|text| text.contains("://"));
    Ok(match reported {
        Some(url) => url.to_owned(),
        None => format!("http://{}:{DEFAULT_PORT}", address.ip()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAMERA: SocketAddrV4 = SocketAddrV4::new(std::net::Ipv4Addr::new(192, 168, 8, 120), 80);

    #[test]
    fn uses_the_first_url_the_camera_reports() {
        let xml = "<Function><Cmd>3012</Cmd><Status>0</Status>\
                   <String>v1.2</String>\
                   <String> rtsp://192.168.8.120/live </String>\
                   <String>http://192.168.8.120:8192</String></Function>";
        assert_eq!(
            stream_url(xml, CAMERA).unwrap(),
            "rtsp://192.168.8.120/live"
        );
    }

    #[test]
    fn falls_back_to_the_vendor_default_on_the_camera_address() {
        let xml = "<Function><Status>0</Status><String>v1.2</String></Function>";
        assert_eq!(
            stream_url(xml, SocketAddrV4::new([10, 0, 0, 5].into(), 8080)).unwrap(),
            "http://10.0.0.5:8192"
        );
    }

    #[test]
    fn rejects_a_failed_information_query() {
        let xml = "<Function><Status>-1</Status></Function>";
        assert!(stream_url(xml, CAMERA).is_err());
    }
}
