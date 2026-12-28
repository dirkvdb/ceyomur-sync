# Build and sync recordings; the camera's Bluetooth MAC comes from the config file saved by setup.
sync $interface="":
    cargo build --release
    ./target/release/ceyomur-sync ${interface:+--interface "$interface"}

run $interface="":
    cargo run --release --features gui -- gui

# Dump read-only camera information using the same credentials as sync.
info $interface="":
    cargo build --release
    ./target/release/ceyomur-sync info ${interface:+--interface "$interface"}

# Set the camera's date and time from this computer's local time.
syncdatetime $interface="":
    cargo build --release
    ./target/release/ceyomur-sync syncdatetime ${interface:+--interface "$interface"}

# Show the camera's live view in mpv; the camera's Wi-Fi is turned off once the player closes.
liveview $interface="":
    cargo build --release
    ./target/release/ceyomur-sync liveview ${interface:+--interface "$interface"}

# Find the camera, show its Wi-Fi details, and save its Bluetooth MAC to the config file.
setup:
    cargo run --release -- setup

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

# Refresh embedded themes from the GPUI Kit revision pinned in Cargo.lock.
sync-themes:
    SSL_CERT_FILE="${SSL_CERT_FILE:-/etc/ssl/certs/ca-certificates.crt}" uv run --no-project --python '>=3.11' scripts/sync_themes.py
