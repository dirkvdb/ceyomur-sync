mod bluetooth;
mod camera;
mod network;

use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;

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

fn run(args: Args) -> Result<()> {
    std::fs::create_dir_all(&args.output)
        .with_context(|| format!("creating {}", args.output.display()))?;
    network::on_camera_wifi(
        &args.interface,
        &args.ssid,
        args.wifi_password.as_deref(),
        &args.bluetooth,
        || camera::sync(args.address, &args.output),
    )
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ceymour-sync: {error:#}");
            ExitCode::FAILURE
        }
    }
}
