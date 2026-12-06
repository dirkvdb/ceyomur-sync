mod bluetooth;
mod camera;
mod network;
mod progress;

use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{Command, CommandFactory, FromArgMatches, Parser};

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

fn cli() -> Command {
    Args::command().subcommand_negates_reqs(true).subcommand(
        Command::new("setup").about("Detect a nearby camera and report its Wi-Fi details"),
    )
}

fn setup() -> Result<()> {
    log::info!("Looking for a camera over Bluetooth");
    let (mac, _link) = bluetooth::detect_and_wake()?;
    println!("Bluetooth MAC: {mac}");
    log::info!("Scanning for camera Wi-Fi");
    let ssid = network::detect_camera_ssid()?;
    println!("Camera Wi-Fi SSID: {ssid:?}");
    println!("Camera Wi-Fi password is usually 12345678");
    Ok(())
}

fn sync(args: Args, progress: &Progress) -> Result<()> {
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
        env_logger::Env::default().default_filter_or("ceyomur_sync=info"),
    )
    .build();
    let max_level = logger.filter();
    log::set_boxed_logger(Box::new(ProgressLogger {
        logger,
        progress: Arc::clone(&progress),
    }))?;
    log::set_max_level(max_level);

    let matches = cli().get_matches();
    let result = if matches.subcommand_name() == Some("setup") {
        setup()
    } else {
        let args = Args::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
        sync(args, &progress)
    };
    Ok(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error:#}");
            ExitCode::FAILURE
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_parses_without_sync_arguments() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "setup"])
            .unwrap();
        assert_eq!(matches.subcommand_name(), Some("setup"));
    }

    #[test]
    fn sync_still_parses_without_a_subcommand() {
        let matches = cli()
            .try_get_matches_from([
                "ceyomur-sync",
                "photos",
                "--ssid",
                "CEYOMUR-test",
                "--interface",
                "wlan0",
                "--bluetooth",
                "d23500112233",
            ])
            .unwrap();
        let args = Args::from_arg_matches(&matches).unwrap();
        assert_eq!(args.bluetooth, "D2:35:00:11:22:33");
    }
}
