# ceyomur-sync

Downloads photos and videos from a Ceyomur CY95 trail camera to `./recordings` on Linux. Requires NetworkManager and BlueZ.

## Getting started

1. Near the camera, enter the development shell and run setup before configuring secrets:

   ```sh
   devenv shell
   just setup
   ```

   Setup wakes the camera's hotspot over Bluetooth and prints its Bluetooth MAC
   address and Wi-Fi network name (SSID) without joining the network.

2. Run `secretspec check` and fill in the missing values when prompted:

   - `WILDCAM_BLUETOOTH_MAC`: the Bluetooth MAC address printed by setup.
   - `WILDCAM_WIFI_SSID`: the Wi-Fi network name printed by setup, without the surrounding quotes.
   - `WILDCAM_WIFI_PASSWORD`: the camera's Wi-Fi password (usually `12345678`).

   `secretspec.toml` declares the required fields; store the values in the
   configured keyring, not in the file. To update an existing value, run
   `secretspec set WILDCAM_WIFI_PASSWORD` (or use the name of the field you want
   to change) and enter the new value at the prompt. If you upgraded from the
   old project name, rerun `secretspec check` to fill in any missing entries.

3. Run `just sync` to download recordings.

## Camera information

Run `just info` after configuring Secretspec. The `info` subcommand uses the
same camera connection as sync and prints firmware, supported command IDs, and
current settings with their available options. When the menu does not provide a
name, `info` shows the numeric ID with a known label if available.


When the camera advertises them, `info` also queries the file count (3015),
connectivity (3016), remaining storage (3017), battery (3019), hardware
capabilities (3022), SD card status (3024), and video modes (3030). The storage
row shows free space in GiB. The battery row shows `0%` when the camera reports
`Value=0`; otherwise, it shows `100 - Value` as the remaining AA battery
percentage. Other status values are shown as reported by the firmware. A failed
diagnostic is marked `Unavailable` without hiding the rest of the report. `info`
does not fetch Wi-Fi credentials, change settings, or download recordings.

## Change the camera name

With Secretspec configured, run from the project directory:

```sh
cargo run --release -- config name "New Name"
```

The CLI reads camera credentials from the configured keyring without a
`secretspec run` wrapper. The Wi-Fi interface defaults to `wld0`; set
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
