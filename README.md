# ceyomur-sync

Downloads photos and videos from a Ceyomur CY95 trail camera to `./recordings` on Linux. Requires NetworkManager and BlueZ.

## Getting started

1. Near the camera, enter the development shell and run setup:

   ```sh
   devenv shell
   just setup
   ```

   Setup wakes the camera's hotspot over Bluetooth and prints its Bluetooth MAC
   address and the Wi-Fi network name (SSID) and password the camera reports
   over Bluetooth, without joining the network. It saves the MAC address to
   `$XDG_CONFIG_HOME/ceyomur-sync/config.toml` (`~/.config/ceyomur-sync/config.toml`
   by default):

   ```toml
   bluetooth_mac = "D2:35:34:36:69:2B"
   ```

   To use another camera without changing the file, pass `--bluetooth <MAC>` or
   set `WILDCAM_BLUETOOTH_MAC`. The Wi-Fi network name and password are not
   stored: each command reads them from the camera over Bluetooth.

2. Run `just sync` to download recordings.

When a command has woken the camera's hotspot, it turns the hotspot off again
when done, as the vendor app does: over HTTP, then with `GPIO2` over Bluetooth.
Setup never joins the hotspot, so it only sends `GPIO2`. If turning the hotspot
off fails, the command logs a warning and still succeeds.

After waking the camera, setup and the camera commands acknowledge the Wi-Fi
details it reports over Bluetooth, as the vendor app does, and also send the
`GPIO3` wake command. Pass `--no-gpio3` to test whether the camera's hotspot
starts without it.

## Camera information

Run `just info` after setup. The `info` subcommand uses the
same camera connection as sync and prints firmware, supported command IDs, and
current settings with their available options. When the menu does not provide a
name, `info` shows the numeric ID with a known label if available.


When the camera advertises them, `info` also queries the file count (3015),
camera mode (3016), remaining storage (3017), battery (3019), hardware
capabilities (3022), SD card status (3024), and video modes (3030). The storage
row shows free space in GiB. The battery row shows the camera's `Value` as the
remaining AA battery percentage. Other status values are shown as reported by the firmware. A failed
diagnostic is marked `Unavailable` without hiding the rest of the report. `info`
does not fetch Wi-Fi credentials, change settings, or download recordings.

## Set the camera's date and time

After setup, set the camera's clock to this computer's local time:

```sh
just syncdatetime wlan0
```

The command reads the clock only once it has joined the camera's Wi-Fi, so the
time spent waking the camera does not make the camera late. It sends the date,
then the time, to the second, as the vendor app does.

## Live view

To watch the camera's live view, run in the development shell (which provides
[mpv](https://mpv.io)):

```sh
just liveview wlan0
```

The command joins the camera's Wi-Fi, uses the first stream URL the camera
reports in its information (`3012`), or `http://<camera>:8192` as the vendor
app does, and opens it in mpv. It waits until you close the player, then turns
off the camera's Wi-Fi.

## Change the camera name

After setup, run from the project directory:

```sh
cargo run --release -- config name "New Name"
```

The Wi-Fi interface defaults to `wld0`; set
`WILDCAM_WIFI_INTERFACE` or pass `--interface wlan0` if yours differs.

`name` is the only supported configuration change. The command checks that the
camera reports the requested name before asking it to save the settings.

## Format the camera's SD card

**This erases all files on the camera's SD card.** Back up your recordings first.
The command asks for confirmation before connecting to the camera. Enter `y` or
`yes` to continue; pressing Enter alone cancels.

```sh
cargo run --release -- action format --interface wlan0
```

Pass `--yes` to skip the prompt. The command still checks that the camera
advertises SD-card formatting before sending the request.

If the connection drops before the camera replies, the format may still have
started. Check the card on the camera before retrying.
