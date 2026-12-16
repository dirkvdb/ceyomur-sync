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
