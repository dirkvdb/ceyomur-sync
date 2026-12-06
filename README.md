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
