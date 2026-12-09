# Build and sync recordings; the camera's Bluetooth MAC comes from the config file saved by setup.
sync interface=env("WILDCAM_WIFI_INTERFACE", "wlan0"):
    cargo build --release --locked
    ./target/release/ceyomur-sync --interface {{ quote(interface) }}

# Dump read-only camera information using the same credentials as sync.
info interface=env("WILDCAM_WIFI_INTERFACE", "wlan0"):
    cargo build --release --locked
    ./target/release/ceyomur-sync info --interface {{ quote(interface) }}

# Set the camera's date and time from this computer's local time.
syncdatetime interface=env("WILDCAM_WIFI_INTERFACE", "wlan0"):
    cargo build --release --locked
    ./target/release/ceyomur-sync syncdatetime --interface {{ quote(interface) }}

# Show the camera's live view in mpv; the camera's Wi-Fi is turned off once the player closes.
liveview interface=env("WILDCAM_WIFI_INTERFACE", "wlan0"):
    cargo build --release --locked
    ./target/release/ceyomur-sync liveview --interface {{ quote(interface) }}

# Find the camera, show its Wi-Fi details, and save its Bluetooth MAC to the config file.
setup:
    cargo run --release --locked -- setup

build_debug:
    cargo build

build_release:
    cargo build --release

build: build_release

test_debug test_name='' $RUST_LOG="debug":
    cargo nextest run --workspace --no-tests=pass --no-capture {{ test_name }}

test_release test_name='':
    cargo nextest run --workspace --no-tests=pass --release {{ test_name }}

test: test_release
