# ceyomur-sync

Downloads photos and videos from a Ceyomur CY95 trail camera to `./recordings` on Linux. Requires NetworkManager and BlueZ.

```sh
devenv shell
secretspec check  # first run only
just sync
```

If your Secretspec provider stores secrets by project name, run `secretspec check`
again after upgrading to `ceyomur-sync` to configure the renamed project.

To discover the camera before configuring sync, run this near the camera:

```sh
just setup
```

`setup` looks for a Bluetooth MAC starting with `D2:35`, wakes the camera's hotspot,
and scans for an SSID starting with `CEYOMUR` (case-insensitive). It prints the MAC
and SSID without joining the network. The camera's Wi-Fi password is usually `12345678`.
