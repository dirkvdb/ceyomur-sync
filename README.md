# ceymour-sync

A Rust CLI that downloads photos and videos from the **Ceyomur CY95** trail
camera to a local directory. It uses the CY95 protocol documented by
[CameraExperiments](https://github.com/mikeirvingweb/CameraExperiments).

## Build and run

Run `just sync` inside `devenv shell` to build and sync with the camera on
interface `wld0`. To use another interface, pass `just sync <interface>` or
set `WILDCAM_WIFI_INTERFACE`.

The camera's Bluetooth MAC, Wi-Fi SSID and Wi-Fi password are managed with
[SecretSpec](https://secretspec.dev), declared in `secretspec.toml` and stored
in the system keyring (configured in `devenv.yaml`). Store them once:

```sh
secretspec check   # prompts for any missing secrets
# or individually:
secretspec set WILDCAM_BLUETOOTH_MAC
secretspec set WILDCAM_WIFI_SSID
secretspec set WILDCAM_WIFI_PASSWORD
```

`just sync` runs the CLI through `secretspec run`, so the secrets are only
exposed to that process, not to your shell.

To build and run without `just`:

```sh
cargo build --release --locked
./target/release/ceymour-sync --interface wlan0 --ssid 'CEYOMUR-XXXXXXXXXXXX' \
  --bluetooth CE:12:34:56:78:90
```

The build produces an executable at `target/release/ceymour-sync`. Run it
directly on Linux. It wakes the camera over Bluetooth, asks NetworkManager over
D-Bus to scan for and join the camera's Wi-Fi, then downloads the recordings. It
restores the previous Wi-Fi connection when the sync finishes or reports an
error. If the interface is already connected to the camera's Wi-Fi, the sync
starts immediately. No external network tools are needed, but NetworkManager
and BlueZ must be running.

The camera's Wi-Fi is WPA2-protected. Set `WILDCAM_WIFI_PASSWORD` in the
environment for the first sync; NetworkManager saves the password with the
new connection profile, so later syncs work without it. Use `nmcli device
status` to find
your interface name. The Bluetooth address can be a colon-delimited MAC or a
12-digit hexadecimal ID. To run without command-line arguments, set the camera
and interface details in the environment:

```sh
export WILDCAM_WIFI_INTERFACE=wlan0
export WILDCAM_WIFI_SSID='CEYOMUR-XXXXXXXXXXXX'
export WILDCAM_BLUETOOTH_MAC=CE:12:34:56:78:90
./target/release/ceymour-sync
```

Bluetooth wake talks to the running BlueZ daemon over the system D-Bus, so run
as your normal user; raw Bluetooth adapter permissions are not required. The
system D-Bus policy must allow your user to use BlueZ. The CLI subscribes to
the camera's notifications, sends the wake command, and keeps the Bluetooth
link open until the sync finishes. The camera's Wi-Fi usually appears about
20 seconds after the wake command; the CLI waits up to 2 minutes for it.

The default camera address is `192.168.8.120:80`; use `--address IP:PORT` to
override it. Recordings are saved under `./recordings` unless you pass a
different directory as a positional argument or set `WILDCAM_OUTPUT`. Inside
that directory, the CLI saves recordings under `DCIM` (`DCIM/MOVIE` by default)
with the camera's timestamp prefixed when available.
Repeated runs skip existing recordings. When the camera lists a file size, the
CLI checks it and reports any mismatch without overwriting the local copy. A
download appears at its final path only after it has completed. Files on the
camera are left intact.
