mod bluetooth;
mod camera;
mod network;
mod progress;

use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{ArgMatches, Args as _, Command, CommandFactory, FromArgMatches, Parser};
use secretspec::{NamedResolution, Secrets};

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

    #[command(flatten)]
    camera: CameraArgs,
}

#[derive(clap::Args)]
struct CameraArgs {
    /// Camera IPv4 address and HTTP port.
    #[arg(long, default_value = "192.168.8.120:80")]
    address: SocketAddrV4,

    /// Camera Wi-Fi network (defaults to the value in Secretspec).
    #[arg(long, env = "WILDCAM_WIFI_SSID")]
    ssid: Option<String>,

    /// Wi-Fi interface to use, e.g. wlan0.
    #[arg(long, env = "WILDCAM_WIFI_INTERFACE", default_value = "wld0")]
    interface: String,

    /// Camera Wi-Fi password (omit to use a saved profile or open network).
    #[arg(long, env = "WILDCAM_WIFI_PASSWORD", hide_env_values = true)]
    wifi_password: Option<String>,

    /// Camera Bluetooth MAC address (defaults to the value in Secretspec).
    #[arg(long, env = "WILDCAM_BLUETOOTH_MAC", value_parser = network::parse_mac)]
    bluetooth: Option<String>,
}

impl CameraArgs {
    fn on_wifi(mut self, action: impl FnOnce(SocketAddrV4) -> Result<()>) -> Result<()> {
        if self.ssid.is_none() || self.bluetooth.is_none() {
            let mut secrets = match std::env::var_os("SECRETSPEC_FILE") {
                Some(path) => Secrets::load_from(std::path::Path::new(&path)),
                None => Secrets::load(),
            }
            .context("loading Secretspec manifest; run from the project directory")?;
            let provider =
                std::env::var("SECRETSPEC_PROVIDER").unwrap_or_else(|_| "keyring".into());
            secrets.set_provider(provider);
            self.fill_credentials(|key| resolve_secret(&secrets, key))?;
        }
        let ssid = self
            .ssid
            .as_deref()
            .context("missing WILDCAM_WIFI_SSID; run `secretspec check`")?;
        let bluetooth = self
            .bluetooth
            .as_deref()
            .context("missing WILDCAM_BLUETOOTH_MAC; run `secretspec check`")?;
        network::on_camera_wifi(
            &self.interface,
            ssid,
            self.wifi_password.as_deref(),
            bluetooth,
            || action(self.address),
        )
    }

    fn fill_credentials(&mut self, lookup: impl Fn(&str) -> Result<Option<String>>) -> Result<()> {
        if self.ssid.is_none() {
            self.ssid = lookup("WILDCAM_WIFI_SSID")?;
        }
        if self.bluetooth.is_none() {
            self.bluetooth = lookup("WILDCAM_BLUETOOTH_MAC")?
                .map(|value| network::parse_mac(&value).map_err(anyhow::Error::msg))
                .transpose()
                .context("invalid WILDCAM_BLUETOOTH_MAC in Secretspec")?;
        }
        if self.wifi_password.is_none() {
            self.wifi_password = lookup("WILDCAM_WIFI_PASSWORD")?;
        }
        Ok(())
    }
}

fn resolve_secret(secrets: &Secrets, key: &str) -> Result<Option<String>> {
    match secrets
        .resolve_named(key)
        .with_context(|| format!("resolving {key} with Secretspec"))?
    {
        NamedResolution::Resolved(secret) => Ok(secret.value),
        NamedResolution::Missing { .. } | NamedResolution::Undeclared => Ok(None),
    }
}

#[derive(clap::Args)]
struct NameArgs {
    /// New name displayed by the camera.
    #[arg(value_parser = parse_camera_name)]
    name: String,

    #[command(flatten)]
    camera: CameraArgs,
}

fn parse_camera_name(name: &str) -> Result<String, String> {
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(
            "use a non-empty name with no surrounding whitespace or control characters".into(),
        );
    }
    Ok(name.to_owned())
}

fn cli() -> Command {
    Args::command()
        .subcommand_negates_reqs(true)
        .subcommand(
            Command::new("setup").about("Detect a nearby camera and report its Wi-Fi details"),
        )
        .subcommand(CameraArgs::augment_args(
            Command::new("info").about("Show the camera's firmware, commands, and settings"),
        ))
        .subcommand(
            Command::new("config")
                .about("Change camera settings")
                .subcommand_required(true)
                .subcommand(NameArgs::augment_args(
                    Command::new("name").about("Change the camera's name"),
                )),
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
    args.camera
        .on_wifi(|address| camera::sync(address, &args.output, progress))
}

fn run(matches: &ArgMatches, progress: &Progress) -> Result<()> {
    match matches.subcommand() {
        Some(("setup", _)) => setup(),
        Some(("info", matches)) => {
            let args = CameraArgs::from_arg_matches(matches).unwrap_or_else(|error| error.exit());
            args.on_wifi(|address| camera::info(address, &mut std::io::stdout().lock()))
        }
        Some(("config", matches)) => {
            let name = matches
                .subcommand_matches("name")
                .context("expected config name")?;
            let args = NameArgs::from_arg_matches(name).unwrap_or_else(|error| error.exit());
            args.camera
                .on_wifi(|address| camera::set_name(address, &args.name))?;
            println!("Camera name: {}", args.name);
            Ok(())
        }
        _ => {
            let args = Args::from_arg_matches(matches).unwrap_or_else(|error| error.exit());
            sync(args, progress)
        }
    }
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

    Ok(match run(&cli().get_matches(), &progress) {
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
        assert_eq!(args.camera.bluetooth.as_deref(), Some("D2:35:00:11:22:33"));
    }

    #[test]
    fn config_name_parses_the_name_and_connection_flags() {
        let matches = cli()
            .try_get_matches_from([
                "ceyomur-sync",
                "config",
                "name",
                "New Name",
                "--ssid",
                "CEYOMUR-test",
                "--interface",
                "wlan0",
                "--bluetooth",
                "d23500112233",
            ])
            .unwrap();
        let name = matches
            .subcommand_matches("config")
            .unwrap()
            .subcommand_matches("name")
            .unwrap();
        assert_eq!(NameArgs::from_arg_matches(name).unwrap().name, "New Name");
    }

    #[test]
    fn secretspec_fills_missing_credentials_without_replacing_overrides() {
        let mut args = CameraArgs {
            address: SocketAddrV4::new([192, 168, 8, 120].into(), 80),
            ssid: Some("explicit-ssid".into()),
            interface: "wlan0".into(),
            wifi_password: None,
            bluetooth: None,
        };
        args.fill_credentials(|key| match key {
            "WILDCAM_BLUETOOTH_MAC" => Ok(Some("d23500112233".into())),
            "WILDCAM_WIFI_PASSWORD" => Ok(Some("test-password".into())),
            _ => panic!("unexpected lookup: {key}"),
        })
        .unwrap();
        assert_eq!(args.ssid.as_deref(), Some("explicit-ssid"));
        assert_eq!(args.bluetooth.as_deref(), Some("D2:35:00:11:22:33"));
        assert_eq!(args.wifi_password.as_deref(), Some("test-password"));
    }

    #[test]
    fn info_parses_camera_flags_without_sync_output() {
        let matches = cli()
            .try_get_matches_from([
                "ceyomur-sync",
                "info",
                "--ssid",
                "CEYOMUR-test",
                "--interface",
                "wlan0",
                "--bluetooth",
                "d23500112233",
                "--address",
                "127.0.0.1:8080",
            ])
            .unwrap();
        let args =
            CameraArgs::from_arg_matches(matches.subcommand_matches("info").unwrap()).unwrap();
        assert_eq!(args.address, SocketAddrV4::new([127, 0, 0, 1].into(), 8080));
    }

    #[test]
    fn info_rejects_removed_skip_bluetooth_flag() {
        let error = cli()
            .try_get_matches_from(["ceyomur-sync", "info", "--skip-bluetooth"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
    }
}
