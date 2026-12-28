mod bluetooth;
mod camera;
mod config;
#[cfg(feature = "gui")]
mod gui;
mod network;
mod progress;

use std::io::{self, BufRead, Write};
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{ArgMatches, Args as _, Command, CommandFactory, FromArgMatches, Parser};
use clap_complete::Shell;

use crate::config::Config;
use crate::progress::Progress;

#[derive(Clone, Parser)]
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

#[derive(Clone, clap::Args)]
struct CameraArgs {
    /// Camera IPv4 address and HTTP port.
    #[arg(long, default_value = "192.168.8.120:80")]
    address: SocketAddrV4,

    /// Wi-Fi interface to use (auto-detected if omitted).
    #[arg(long, env = "WILDCAM_WIFI_INTERFACE")]
    interface: Option<String>,

    /// Camera Bluetooth MAC address, overriding the one `setup` saved in the
    /// config file.
    #[arg(long, env = "WILDCAM_BLUETOOTH_MAC", value_parser = network::parse_mac)]
    bluetooth: Option<String>,

    #[command(flatten)]
    wake: WakeArgs,
}

#[derive(Clone, clap::Args)]
struct WakeArgs {
    /// Don't send GPIO3 when waking the camera over Bluetooth, to test whether
    /// the notification handshake alone starts its Wi-Fi.
    #[arg(long)]
    no_gpio3: bool,
}

impl CameraArgs {
    fn on_wifi(self, action: impl FnOnce(SocketAddrV4) -> Result<()>) -> Result<()> {
        let bluetooth = || match self.bluetooth {
            Some(mac) => Ok(mac),
            None => Config::load()?.bluetooth_mac.context(
                "no camera Bluetooth MAC configured; run `just setup` near the camera \
                 or pass --bluetooth",
            ),
        };
        network::on_camera_wifi(
            self.interface.as_deref(),
            bluetooth,
            !self.wake.no_gpio3,
            || action(self.address),
            || camera::turn_off_wifi(self.address),
        )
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

#[derive(clap::Args)]
struct FormatArgs {
    /// Erase the SD card without prompting for confirmation.
    #[arg(long)]
    yes: bool,

    #[command(flatten)]
    camera: CameraArgs,
}

#[derive(clap::Args)]
struct CompletionsArgs {
    /// Shell to generate the completion script for.
    shell: Shell,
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
    let command = Args::command();
    #[cfg(feature = "gui")]
    let command = command.subcommand(Args::augment_args(
        Command::new("gui").about("Open the desktop camera dashboard"),
    ));
    command
        .subcommand_negates_reqs(true)
        .subcommand(WakeArgs::augment_args(
            Command::new("setup").about("Detect a nearby camera and report its Wi-Fi details"),
        ))
        .subcommand(CameraArgs::augment_args(
            Command::new("info").about("Show the camera's firmware, commands, and settings"),
        ))
        .subcommand(CameraArgs::augment_args(
            Command::new("syncdatetime")
                .about("Set the camera's date and time from this computer's local time"),
        ))
        .subcommand(CameraArgs::augment_args(Command::new("liveview").about(
            "Show the camera's live view in mpv until the player is closed",
        )))
        .subcommand(
            Command::new("config")
                .about("Change camera settings")
                .subcommand_required(true)
                .subcommand(NameArgs::augment_args(
                    Command::new("name").about("Change the camera's name"),
                )),
        )
        .subcommand(
            Command::new("action")
                .about("Run a camera action")
                .subcommand_required(true)
                .subcommand(FormatArgs::augment_args(
                    Command::new("format").about("Format the camera's SD card (erases all files)"),
                )),
        )
        .subcommand(CompletionsArgs::augment_args(
            Command::new("completions").about("Print a shell completion script to stdout"),
        ))
}

fn print_completions(args: &CompletionsArgs, output: &mut impl Write) {
    clap_complete::generate(args.shell, &mut cli(), env!("CARGO_BIN_NAME"), output);
}

fn setup(args: &WakeArgs, mut output: impl Write) -> Result<()> {
    log::info!("Looking for a camera over Bluetooth");
    let (mac, link, details) = bluetooth::detect_and_wake(!args.no_gpio3)?;
    // Setup never joins the hotspot, so it cannot use the HTTP command the
    // other commands send first.
    log::info!("Turning off camera Wi-Fi over Bluetooth");
    if let Err(error) = link.send_gpio2() {
        log::warn!("turning off camera Wi-Fi: {error:#}");
    }
    writeln!(output, "Bluetooth MAC: {mac}")?;
    writeln!(output, "Camera Wi-Fi SSID: {:?}", details.ssid)?;
    writeln!(output, "Camera Wi-Fi password: {:?}", details.password)?;
    if let Some(address) = details.address {
        writeln!(output, "Camera IP address: {address}")?;
    }
    let path = Config {
        bluetooth_mac: Some(mac),
    }
    .save()?;
    writeln!(output, "Saved the Bluetooth MAC to {}", path.display())?;
    Ok(())
}

fn sync(args: Args, progress: &Progress) -> Result<()> {
    std::fs::create_dir_all(&args.output)
        .with_context(|| format!("creating {}", args.output.display()))?;
    args.camera
        .on_wifi(|address| camera::sync(address, &args.output, progress))
}

fn confirm_format(yes: bool, mut input: impl BufRead, mut output: impl Write) -> Result<bool> {
    if yes {
        return Ok(true);
    }

    write!(output, "Erase all files on the camera's SD card? [y/N] ")?;
    output.flush()?;
    let mut answer = String::new();
    input
        .read_line(&mut answer)
        .context("reading SD card format confirmation")?;
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

fn format_card(args: FormatArgs) -> Result<()> {
    if !confirm_format(args.yes, io::stdin().lock(), io::stderr().lock())? {
        println!("SD card format cancelled.");
        return Ok(());
    }
    args.camera.on_wifi(camera::format_sd_card)?;
    println!("Camera reported success for the SD card format.");
    Ok(())
}

fn rename(args: NameArgs) -> Result<()> {
    args.camera
        .on_wifi(|address| camera::set_name(address, &args.name))?;
    println!("Camera name: {}", args.name);
    Ok(())
}

fn run(matches: &ArgMatches, progress: &Progress) -> Result<()> {
    match matches.subcommand() {
        Some(("setup", matches)) => {
            let args = WakeArgs::from_arg_matches(matches).unwrap_or_else(|error| error.exit());
            setup(&args, io::stdout())
        }
        Some((name @ ("info" | "syncdatetime" | "liveview"), matches)) => {
            run_on_camera(name, matches)
        }
        Some(("config", matches)) => {
            let name = matches
                .subcommand_matches("name")
                .context("expected config name")?;
            let args = NameArgs::from_arg_matches(name).unwrap_or_else(|error| error.exit());
            rename(args)
        }
        Some(("action", matches)) => {
            let format = matches
                .subcommand_matches("format")
                .context("expected action format")?;
            let args = FormatArgs::from_arg_matches(format).unwrap_or_else(|error| error.exit());
            format_card(args)
        }
        Some(("completions", matches)) => {
            let args =
                CompletionsArgs::from_arg_matches(matches).unwrap_or_else(|error| error.exit());
            print_completions(&args, &mut io::stdout());
            Ok(())
        }
        _ => {
            let args = Args::from_arg_matches(matches).unwrap_or_else(|error| error.exit());
            sync(args, progress)
        }
    }
}

/// Run a subcommand that takes only the camera connection flags.
fn run_on_camera(name: &str, matches: &ArgMatches) -> Result<()> {
    let args = CameraArgs::from_arg_matches(matches).unwrap_or_else(|error| error.exit());
    match name {
        "info" => args.on_wifi(|address| camera::info(address, &mut std::io::stdout().lock())),
        "syncdatetime" => {
            args.on_wifi(camera::set_date_time)?;
            println!("Camera date and time set.");
            Ok(())
        }
        "liveview" => args.on_wifi(camera::live_view),
        _ => unreachable!("{name} is not a camera subcommand"),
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

fn main() -> Result<ExitCode> {
    let matches = cli().get_matches();
    #[cfg(feature = "gui")]
    if let Some(gui) = matches.subcommand_matches("gui") {
        gui::open(Args::from_arg_matches(gui)?)?;
        return Ok(ExitCode::SUCCESS);
    }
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

    Ok(match run(&matches, &progress) {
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

    #[cfg(feature = "gui")]
    #[test]
    fn gui_accepts_sync_options() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "gui", "photos", "--interface", "wlan0"])
            .unwrap();
        let args = Args::from_arg_matches(matches.subcommand_matches("gui").unwrap()).unwrap();
        assert_eq!(args.output, PathBuf::from("photos"));
        assert_eq!(args.camera.interface.as_deref(), Some("wlan0"));
    }

    #[test]
    fn setup_parses_without_sync_arguments() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "setup"])
            .unwrap();
        assert_eq!(matches.subcommand_name(), Some("setup"));
    }

    #[test]
    fn setup_and_sync_accept_no_gpio3() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "setup", "--no-gpio3"])
            .unwrap();
        let setup = matches.subcommand_matches("setup").unwrap();
        assert!(WakeArgs::from_arg_matches(setup).unwrap().no_gpio3);

        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "--no-gpio3"])
            .unwrap();
        assert!(
            Args::from_arg_matches(&matches)
                .unwrap()
                .camera
                .wake
                .no_gpio3
        );
    }

    #[test]
    fn sync_still_parses_without_a_subcommand() {
        let matches = cli()
            .try_get_matches_from([
                "ceyomur-sync",
                "photos",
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
    fn action_format_accepts_yes_flag() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "action", "format", "--yes"])
            .unwrap();
        let format = matches
            .subcommand_matches("action")
            .unwrap()
            .subcommand_matches("format")
            .unwrap();
        assert!(FormatArgs::from_arg_matches(format).unwrap().yes);
    }

    #[test]
    fn action_format_accepts_connection_flags_without_confirmation() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "action", "format", "--interface", "wlan0"])
            .unwrap();
        let format = matches
            .subcommand_matches("action")
            .unwrap()
            .subcommand_matches("format")
            .unwrap();
        let args = FormatArgs::from_arg_matches(format).unwrap();
        assert_eq!(args.camera.interface.as_deref(), Some("wlan0"));
        assert!(!args.yes);
    }

    #[test]
    fn format_confirmation_requires_an_affirmative_answer() {
        for (answer, expected) in [
            ("y\n", true),
            (" YES \n", true),
            ("n\n", false),
            ("\n", false),
            ("", false),
        ] {
            let mut prompt = Vec::new();
            assert_eq!(
                confirm_format(false, answer.as_bytes(), &mut prompt).unwrap(),
                expected
            );
            assert!(prompt.ends_with(b"[y/N] "));
        }
    }

    #[test]
    fn format_confirmation_skips_the_prompt_with_yes() {
        let mut prompt = Vec::new();
        assert!(confirm_format(true, io::empty(), &mut prompt).unwrap());
        assert!(prompt.is_empty());
    }

    #[test]
    fn camera_commands_reject_an_invalid_bluetooth_override() {
        let error = cli()
            .try_get_matches_from(["ceyomur-sync", "info", "--bluetooth", "not-a-mac"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[test]
    fn camera_commands_reject_removed_wifi_credential_flags() {
        for flag in ["--ssid", "--wifi-password"] {
            let error = cli()
                .try_get_matches_from(["ceyomur-sync", "info", flag, "value"])
                .unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
        }
    }

    #[test]
    fn info_parses_camera_flags_without_sync_output() {
        let matches = cli()
            .try_get_matches_from([
                "ceyomur-sync",
                "info",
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
        assert_eq!(args.bluetooth.as_deref(), Some("D2:35:00:11:22:33"));
    }

    #[test]
    fn syncdatetime_parses_camera_flags() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "syncdatetime", "--interface", "wlan0"])
            .unwrap();
        let args =
            CameraArgs::from_arg_matches(matches.subcommand_matches("syncdatetime").unwrap())
                .unwrap();
        assert_eq!(args.interface.as_deref(), Some("wlan0"));
    }

    #[test]
    fn liveview_parses_camera_flags() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "liveview", "--interface", "wlan0"])
            .unwrap();
        let args =
            CameraArgs::from_arg_matches(matches.subcommand_matches("liveview").unwrap()).unwrap();
        assert_eq!(args.interface.as_deref(), Some("wlan0"));
    }

    #[test]
    fn completions_cover_the_subcommands() {
        let matches = cli()
            .try_get_matches_from(["ceyomur-sync", "completions", "bash"])
            .unwrap();
        let args =
            CompletionsArgs::from_arg_matches(matches.subcommand_matches("completions").unwrap())
                .unwrap();
        let mut script = Vec::new();
        print_completions(&args, &mut script);
        let script = String::from_utf8(script).unwrap();
        for word in ["ceyomur-sync", "setup", "liveview", "format", "--interface"] {
            assert!(script.contains(word), "missing {word}");
        }
    }

    #[test]
    fn completions_reject_an_unknown_shell() {
        let error = cli()
            .try_get_matches_from(["ceyomur-sync", "completions", "cmd"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[test]
    fn info_rejects_removed_skip_bluetooth_flag() {
        let error = cli()
            .try_get_matches_from(["ceyomur-sync", "info", "--skip-bluetooth"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
    }
}
