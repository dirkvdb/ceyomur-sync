# ceyomur-sync

Downloads photos and videos from a Ceyomur CY95 trail camera. Linux only; requires NetworkManager and BlueZ.

## Install

```sh
cargo install --path .
```

### Nix

The flake provides `packages.<system>.default` and `overlays.default`. The package installs shell completions and puts `mpv` on the `PATH` for `liveview`. In a NixOS configuration:

```nix
{
  inputs.ceyomur-sync.url = "github:dirkvdb/ceyomur-sync";

  outputs = { nixpkgs, ceyomur-sync, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem {
      modules = [
        { nixpkgs.overlays = [ ceyomur-sync.overlays.default ]; }
        ({ pkgs, ... }: { environment.systemPackages = [ pkgs.ceyomur-sync ]; })
      ];
    };
  };
}
```

Or try it without installing: `nix run github:dirkvdb/ceyomur-sync -- --help`.

## Desktop explorer (optional)

Build with a recent Rust toolchain (tested with 1.101), the Linux desktop build dependencies (pkg-config, fontconfig, libxkbcommon, XCB, Wayland and ALSA development libraries, plus NASM on x86-64), and a Vulkan-capable display. Have FFmpeg with the `fd` protocol on your PATH. Only the CLI `liveview` command needs mpv.

```sh
cargo run --locked --features gui -- gui
```

By default the GPUI Kit 1.1 window opens the local `DCIM` library without connecting to the camera. Choose **Settings → Library → Change folder…** to set the destination for local browsing and sync. The app remembers it across launches (default: `./recordings`). A folder passed to `gui` or set in `WILDCAM_OUTPUT` overrides the saved folder at startup.

- Scroll through all recordings in a single four-column gallery, whether browsing local files or the camera SD card. Previews load as recordings come into view.
- Click the play icon next to the file size on a saved MP4, M4V or MOV in either gallery. Click or drag the timeline to seek, skip five seconds in either direction, or adjust the volume. With the video area focused, use Space to play or pause and the arrow keys to skip. Use J/K/L to skip back, play or pause, and skip forward from the controls, M to mute, or Escape to close the player. Sync camera-only videos first. AVI files are listed but need an external player.
- The **CY95** title-bar menu contains **Set up camera**, **Set clock**, **Livestream** and **Camera settings**. Hover over the dot beside it for the camera Wi-Fi session status. It returns to idle when the session ends, even if the gallery still shows camera files.
- **Set up camera** saves the nearby camera's Bluetooth address. The Wi-Fi button next to **CY95** (**Connect camera**) opens the SD card and keeps the connection open for browsing, syncing and camera controls. Choose **Disconnect camera** in the same spot or close the window to end the session and restore the previous Wi-Fi network. The button is disabled during operations.
- **Local** means the expected file exists and matches the reported size, if available. **Camera only** means the file is absent. **Local conflict** means the destination is inaccessible, not a regular file, or has the wrong size. **Sync all** downloads missing files from the entire card without overwriting local files. The **Transfers** view lists the files queued for download and shows a thin progress line under each one. You can reopen the most recent batch from the status bar.
- **Livestream** shows the camera’s live MJPEG feed in the explorer. Press Escape or close the preview to stop streaming. If you used **Connect camera**, the session stays open. Otherwise the app restores the previous Wi-Fi network.
- **Set clock** uses the computer's local date and time.
- Open **Settings** with the gear in the title bar. In **Appearance**, select a preview card for each light and dark theme. Choose **Follow system** to switch between them with the desktop, or select **Light** or **Dark** to stay in one mode.
- Under **Connections**, enable **Connect on startup** to connect to the camera instead of opening local files on the next launch. This keeps camera Wi-Fi active until you disconnect and does not sync recordings. If the camera is unavailable, choose **Local files** or retry with **Connect camera**.
- **Camera settings** reads the camera's menu over Wi-Fi. Choose supported options, then **Save changes** to apply them. The app checks for stale values and reads changes back before requesting a save. **Close** discards unsaved edits. A failed operation may have already changed a running camera setting; reload before retrying.
- **Activity** shows the last operation's details. Missing previews do not prevent syncing.

The desktop uses [gpui-video 0.1.1](https://docs.rs/gpui-video/0.1.1/gpui_video/), vendored with GPUI 0.3 compatibility changes. Include its [NOTICE](vendor/gpui-video/NOTICE) and [license](vendor/gpui-video/LICENSE) when distributing the desktop build.

The normal build remains CLI-only. The `gui` subcommand accepts the same destination, environment variables and camera flags as sync.

### Updating bundled themes

Run `just sync-themes` after updating GPUI Kit. The recipe uses `uv`, downloads the crate pinned in `Cargo.lock` from crates.io, verifies its checksum, and fetches the matching GitHub source revision. Keep `themes/*.json` and `src/gui/bundled_themes.rs` together when committing the update. Rebuild the GUI to include the new themes. Normal builds and runtime theme selection do not require a theme download.

## Usage

Run setup once near the camera. It finds the camera over Bluetooth, prints its Wi-Fi details, and saves its Bluetooth MAC to `~/.config/ceyomur-sync/config.toml`:

```sh
ceyomur-sync setup
```

Then:

```sh
ceyomur-sync                          # download recordings to ./recordings
ceyomur-sync info                     # show firmware, status and settings
ceyomur-sync syncdatetime             # set the camera clock to local time
ceyomur-sync liveview                 # watch the live view in mpv
ceyomur-sync config name "New Name"   # rename the camera
ceyomur-sync action format            # erase the SD card (asks first; --yes skips)
```

**`action format` erases all files on the SD card.** If the connection drops before the camera replies, check the card before retrying.

## Options

| Option | Environment variable | Default |
| --- | --- | --- |
| `--interface <IFACE>` | `WILDCAM_WIFI_INTERFACE` | auto-detected |
| `--bluetooth <MAC>` | `WILDCAM_BLUETOOTH_MAC` | from config file |
| `[OUTPUT]` (sync only) | `WILDCAM_OUTPUT` | `./recordings` |

Auto-detection prefers a NetworkManager Wi-Fi interface already connected to the camera, then any connected Wi-Fi interface, then an available disconnected one. Ties are settled by interface name.

Camera commands use an existing `CEYOMUR-` hotspot without Bluetooth. If they
need to join it, they use its saved NetworkManager profile or try the factory
password. When no hotspot is visible, they wake the camera over Bluetooth and
turn its hotspot off again when done.

## Shell completions

`ceyomur-sync completions <SHELL>` prints a completion script for `bash`, `zsh`, `fish`, `elvish` or `powershell`:

```sh
ceyomur-sync completions bash > ~/.local/share/bash-completion/completions/ceyomur-sync
ceyomur-sync completions zsh > ~/.zfunc/_ceyomur-sync   # ~/.zfunc must be in $fpath
ceyomur-sync completions fish > ~/.config/fish/completions/ceyomur-sync.fish
```
