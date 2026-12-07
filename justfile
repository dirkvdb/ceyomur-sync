# Build and sync recordings; the camera's Bluetooth MAC and Wi-Fi credentials come from secretspec.
sync interface=env("WILDCAM_WIFI_INTERFACE", "wld0"):
    cargo build --release --locked
    ./target/release/ceyomur-sync --interface {{ quote(interface) }}

# Dump read-only camera information using the same credentials as sync.
info interface=env("WILDCAM_WIFI_INTERFACE", "wld0"):
    cargo build --release --locked
    ./target/release/ceyomur-sync info --interface {{ quote(interface) }}

# Discover the camera's Bluetooth MAC and Wi-Fi network without secretspec.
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
