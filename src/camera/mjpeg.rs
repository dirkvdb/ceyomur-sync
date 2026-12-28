//! Untimed HTTP MJPEG for the desktop preview.
use std::{io::Cursor, net::SocketAddrV4, time::Duration};

use anyhow::{Context, Result, ensure};
use async_channel::Sender;
use image::{Frame, ImageFormat, ImageReader, Limits};
use reqwest::{Client, Url, redirect::Policy};
use tokio::time::{Instant, timeout_at};

const STALL: Duration = Duration::from_secs(10);
const MAX_JPEG: usize = 2 * 1024 * 1024;

pub(crate) fn stream(address: SocketAddrV4, frames: &Sender<Frame>) -> Result<()> {
    // Dropping the request also interrupts a stalled read when the dialog closes.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::select! {
                _ = frames.closed() => Ok(()),
                result = receive(address, frames) => result,
            }
        })
}

async fn discover(client: &Client, address: SocketAddrV4) -> Result<Url> {
    let query = super::liveview::INFO_QUERY;
    let mut response = client
        .get(format!("http://{address}/?custom=1&cmd={query}"))
        .timeout(STALL)
        .send()
        .await?
        .error_for_status()?;
    let mut xml = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            xml.len() + chunk.len() <= 1024 * 1024,
            "camera information too large"
        );
        xml.extend_from_slice(&chunk);
    }
    let reported = super::liveview::stream_url(std::str::from_utf8(&xml)?, address)?;
    let url = Url::parse(&reported)?;
    ensure!(
        url.scheme() == "http" && url.host_str() == Some(&address.ip().to_string()),
        "expected an HTTP live view on the camera at {}",
        address.ip()
    );
    Ok(url)
}

async fn receive(address: SocketAddrV4, frames: &Sender<Frame>) -> Result<()> {
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(STALL)
        .read_timeout(STALL)
        .build()?;
    let url = discover(&client, address)
        .await
        .context("asking the camera for its live view URL")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .context("opening the camera livestream")?;
    ensure!(
        response.status().is_success(),
        "livestream returned {}",
        response.status()
    );

    let mut decoder = Mjpeg::default();
    let mut deadline = Instant::now() + STALL;
    while !frames.is_closed() {
        let chunk = timeout_at(deadline, response.chunk())
            .await
            .context("no usable camera frame for 10 seconds")??
            .context("camera closed the livestream")?;
        if decoder.feed(&chunk, frames) {
            deadline = Instant::now() + STALL;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Mjpeg {
    jpeg: Vec<u8>,
    after_ff: bool,
}

impl Mjpeg {
    // Use JPEG start/end markers rather than trusting MIME lengths. The camera can
    // start mid-frame, and either marker can straddle two HTTP chunks.
    fn feed(&mut self, bytes: &[u8], frames: &Sender<Frame>) -> bool {
        let mut sent = false;
        for &byte in bytes {
            let marker = self.after_ff;
            self.after_ff = byte == 0xff;
            if marker && byte == 0xd8 {
                self.jpeg.clear();
                self.jpeg.push(0xff);
            }
            if self.jpeg.is_empty() {
                continue;
            }
            self.jpeg.push(byte);
            if marker && byte == 0xd9 {
                if let Ok(frame) = decode(&self.jpeg) {
                    sent = frames.force_send(frame).is_ok();
                }
                self.jpeg.clear();
            } else if self.jpeg.len() >= MAX_JPEG {
                self.jpeg.clear();
            }
        }
        sent
    }
}

fn decode(jpeg: &[u8]) -> image::ImageResult<Frame> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(1920);
    limits.max_image_height = Some(1080);
    reader.limits(limits);
    let mut pixels = reader.decode()?.into_rgba8();
    // GPUI's RenderImage stores BGRA in an RGBA container.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Frame::new(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};

    fn jpeg(rgb: [u8; 3]) -> Vec<u8> {
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode(&rgb, 1, 1, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[test]
    fn recovers_after_damaged_frames_and_markers_split_across_reads() {
        let (tx, rx) = async_channel::bounded(1);
        let mut decoder = Mjpeg::default();
        assert!(!decoder.feed(
            b"tail\xff\xd9\r\n--part\r\n\xff\xd8bad\xff\xd9\xff\xd8partial",
            &tx
        ));
        let red = jpeg([255, 0, 0]);
        for byte in &red {
            decoder.feed(&[*byte], &tx);
        }
        let frame = rx.try_recv().unwrap();
        let [b, g, r, a] = frame.buffer().get_pixel(0, 0).0;
        assert!(r > 240 && b < 10 && g < 10 && a == 255);
    }

    #[test]
    fn closing_preview_interrupts_a_stalled_http_stream() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{SocketAddr, TcpListener};

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(address) = server.local_addr().unwrap() else {
            unreachable!()
        };
        let camera = std::thread::spawn(move || {
            let accept = |path: &str| {
                let (client, _) = server.accept().unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut lines = BufReader::new(&client).lines();
                assert_eq!(
                    lines.next().unwrap().unwrap(),
                    format!("GET {path} HTTP/1.1")
                );
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                client
            };
            let mut info = accept("/?custom=1&cmd=3012");
            write!(info, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n<Function><Status>0</Status><String>http://{address}/live</String></Function>").unwrap();
            drop(info);
            let mut feed = accept("/live");
            feed.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=cam\r\n\r\n--cam\r\nContent-Type: image/jpeg\r\n\r\n").unwrap();
            feed.write_all(&jpeg([0, 255, 0])).unwrap();
            assert_eq!(feed.read(&mut [0]).unwrap(), 0);
        });
        let (tx, rx) = async_channel::bounded(1);
        let worker = std::thread::spawn(move || stream(address, &tx));
        assert!(rx.recv_blocking().is_ok());
        rx.close();
        worker.join().unwrap().unwrap();
        camera.join().unwrap();
    }

    #[test]
    fn bounds_partial_frames_and_keeps_only_the_latest_picture() {
        let (tx, rx) = async_channel::bounded(1);
        let mut decoder = Mjpeg::default();
        decoder.feed(b"\xff\xd8", &tx);
        decoder.feed(&vec![0; MAX_JPEG], &tx);
        assert!(decoder.jpeg.is_empty());
        let pictures = [jpeg([255, 0, 0]), jpeg([0, 0, 255])].concat();
        assert!(decoder.feed(&pictures, &tx));
        assert!(rx.try_recv().unwrap().buffer().get_pixel(0, 0)[0] > 240);
        assert!(rx.is_empty());
    }
}
