mod bluetooth;
mod camera;
mod network;
mod progress;

use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;

use crate::progress::Progress;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Local directory for recordings.
    #[arg(
        value_name = "OUTPUT",
        env = "WILDCAM_OUTPUT",
        default_value = "./recordings"
    )]
    output: PathBuf,

    /// Camera IPv4 address and HTTP port.
    #[arg(long, default_value = "192.168.8.120:80")]
    address: SocketAddrV4,

    /// Join this camera Wi-Fi network using NetworkManager.
    #[arg(long, env = "WILDCAM_WIFI_SSID")]
    ssid: String,

    /// Wi-Fi interface to use, e.g. wlan0.
    #[arg(long, env = "WILDCAM_WIFI_INTERFACE")]
    interface: String,

    /// Camera Wi-Fi password (omit to use a saved profile or open network).
    #[arg(long, env = "WILDCAM_WIFI_PASSWORD", hide_env_values = true)]
    wifi_password: Option<String>,

    /// Wake the camera over Bluetooth if its Wi-Fi is not already connected.
    #[arg(long, env = "WILDCAM_BLUETOOTH_MAC", value_parser = network::parse_mac)]
    bluetooth: String,
}

fn run(args: Args, progress: &Progress) -> Result<()> {
    std::fs::create_dir_all(&args.output)
        .with_context(|| format!("creating {}", args.output.display()))?;
    network::on_camera_wifi(
        &args.interface,
        &args.ssid,
        args.wifi_password.as_deref(),
        &args.bluetooth,
        || camera::sync(args.address, &args.output, progress),
    )
}

struct ProgressLogger {
    logger: env_logger::Logger,
    progress: Arc<Progress>,
}

impl log::Log for ProgressLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.logger.enabled(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            self.progress.suspend(|| self.logger.log(record));
        }
    }

    fn flush(&self) {
        self.logger.flush();
    }
}

fn main() -> Result<ExitCode, log::SetLoggerError> {
    let progress = Arc::new(Progress::new());
    let logger = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("ceymour_sync=info"),
    )
    .build();
    let max_level = logger.filter();
    log::set_boxed_logger(Box::new(ProgressLogger {
        logger,
        progress: Arc::clone(&progress),
    }))?;
    log::set_max_level(max_level);

    Ok(match run(Args::parse(), &progress) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error:#}");
            ExitCode::FAILURE
        }
    })
}
