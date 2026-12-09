# CY95 Bluetooth LE protocol

The Ceyomur CY95 uses Bluetooth LE to wake its Wi-Fi hotspot, report the
hotspot's network name and password, and turn the hotspot off again. The
camera is then controlled over Wi-Fi as described in
[wifi-http-protocol.md](wifi-http-protocol.md).

## Device

The camera advertises over Bluetooth LE with a name containing `CMT`, `JGHT-` or
`HTC-` (ignoring case); a CY95 advertises as `HTC-` followed by the last four
bytes of its address, for example `HTC-3436692b`. `setup` finds the camera by
its name during an LE scan; other commands connect to the address saved in the
config file.

## GATT

All characteristics are in the main service.

| Purpose | UUID | Properties |
| --- | --- | --- |
| Main service | `0000ffe0-0000-1000-8000-00805f9b34fb` | |
| Commands | `0000ffe9-0000-1000-8000-00805f9b34fb` | write, write without response |
| Firmware version | `0000ffea-0000-1000-8000-00805f9b34fb` | read |
| Notifications | `0000ffeb-0000-1000-8000-00805f9b34fb` | notify |

Commands are ASCII strings written to `ffe9` **without response**, with no
terminator or framing. The camera ignores commands written with response.

| Command | Hex | Meaning |
| --- | --- | --- |
| `GPIO3` | `47 50 49 4f 33` | Start the Wi-Fi hotspot. |
| `GPIO2` | `47 50 49 4f 32` | Turn off the Wi-Fi hotspot. |
| `GETSD` | `47 45 54 53 44` | Acknowledge `[SD]`. |
| `GETPD` | `47 45 54 50 44` | Acknowledge `[PD]`. |
| `GETBT` | `47 45 54 42 54` | Acknowledge `[BT]`. |

## Waking the hotspot

1. Connect and wait until the camera's GATT services are resolved.
2. Wait until 10 seconds have passed since connecting.
3. Subscribe to notifications on `ffeb` (write `01 00` to its CCCD). The
   camera ignores `GPIO3` without this subscription.
4. Read the firmware version from `ffea`: ASCII, padded with zero bytes, for
   example `v1.2 2022072900`.
5. Write `GPIO3` to `ffe9`.
6. Exchange the Wi-Fi details (below).
7. Keep the Bluetooth connection open while the hotspot is in use.

The hotspot comes up about 20 seconds after `GPIO3`.

## Wi-Fi details

Once subscribed, the camera notifies each Wi-Fi detail on `ffeb` and repeats
it about once a second until it is acknowledged with the matching `GET`
command. Every notification starts with a four-character tag.

| Notification | Format | Acknowledgement |
| --- | --- | --- |
| `[SD]` | Tag, then the SSID prefix as ASCII, padded with zero bytes. | `GETSD` |
| `[PD]` | Tag, then the 8-character Wi-Fi password, optionally followed by 4 more characters, padded with zero bytes. | `GETPD` |
| `[BT]` | Binary, 11 or 15 bytes (below). | `GETBT` |

In text notifications, zero bytes are padding and are dropped. Without them,
`[PD]` is 12 or 16 characters long; the password is characters 4–11.

`[BT]` layout:

| Bytes | Content |
| --- | --- |
| 0–3 | `[BT]` |
| 4 | Status character, for example `1`. |
| 5–10 | Six bytes that end the SSID, written as 12 lowercase hexadecimal digits. |
| 11–14 | Only in the 15-byte form: the camera's IPv4 address, one octet per byte. |

The SSID is the `[SD]` text followed by the hexadecimal digits from `[BT]`,
unless the `[SD]` text already contains them. The exchange is complete once
all three notifications have been received; allow up to 20 seconds.

Example from a CY95:

```text
[SD]  5b 53 44 5d 43 45 59 4f 4d 55 52 2d 00 00 00 00   "[SD]CEYOMUR-"
[PD]  5b 50 44 5d 31 32 33 34 35 36 37 38 00 00 00 00   "[PD]12345678"
[BT]  5b 42 54 5d 31 a0 5e 6c e6 c3 2c                   status "1", a05e6ce6c32c
```

This gives the SSID `CEYOMUR-a05e6ce6c32c` with password `12345678`. The
11-byte `[BT]` carries no address, so the camera is at its default address
`192.168.8.120`.

## Turning off the hotspot

When connected to the hotspot, first send the Wi-Fi off command over HTTP
(`9018`, see [wifi-http-protocol.md](wifi-http-protocol.md)); once the camera
replies with status `0`, write `GPIO2` to `ffe9`. Without access to the
hotspot, write `GPIO2` alone. Then disconnect.
