use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use nmrs::{
    ActiveConnection, ConnectByUuidConfig, ConnectionError, DeviceState, NetworkManager,
    SettingsPatch, WifiSecurity,
};
use tokio::runtime::Runtime;

use crate::bluetooth;

pub fn parse_mac(value: &str) -> Result<String, String> {
    let hex = value.replace(':', "");
    if hex.len() != 12 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("expected 12 hexadecimal digits, optionally separated by colons".into());
    }
    Ok((0..12)
        .step_by(2)
        .map(|index| hex[index..index + 2].to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":"))
}

pub fn on_camera_wifi(
    interface: &str,
    ssid: &str,
    password: Option<&str>,
    bluetooth: &str,
    sync: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let wifi = Wifi::new(interface)?;
    if wifi.connected_to(ssid)? {
        return sync();
    }

    let previous = wifi.active_profile()?;
    log::info!("Waking camera at {bluetooth} over Bluetooth");
    let link = retry(|| bluetooth::wake(bluetooth)).context("waking camera over Bluetooth")?;

    let result = (|| {
        log::info!("Waiting for camera Wi-Fi {ssid} on {interface}");
        wifi.join(ssid, password).context("joining camera Wi-Fi")?;
        log::info!("Connected to camera Wi-Fi {ssid:?} on {interface}");
        wifi.disable_autoconnect()?;
        sync()
    })();
    // Hold the Bluetooth link for the whole sync: it is unknown whether the
    // camera keeps its hotspot up once the link drops.
    drop(link);

    let restored = wifi
        .restore(previous.as_deref())
        .context("restoring previous Wi-Fi state");
    match (result, restored) {
        (Err(sync_error), Err(restore_error)) => {
            log::error!("{restore_error:#}");
            Err(sync_error)
        }
        (result, restored) => result.and(restored),
    }
}

const CAMERA_SSID_PREFIX: &str = "CEYOMUR";

/// Scan for the camera's hotspot without joining it.
pub fn detect_camera_ssid() -> Result<String> {
    let (runtime, nm) = wifi_client()?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        // RequestScan is asynchronous and may be refused if a scan is already running.
        if let Err(error) = runtime.block_on(nm.scan_networks(None)) {
            log::debug!("requesting Wi-Fi scan: {error}");
        }
        thread::sleep(Duration::from_secs(3));
        let networks = runtime
            .block_on(nm.list_networks(None))
            .context("listing Wi-Fi networks")?;
        if let Some(network) = networks.into_iter().find(|n| is_camera_ssid(&n.ssid)) {
            return Ok(network.ssid);
        }
        if Instant::now() >= deadline {
            bail!("no Wi-Fi SSID starting with {CAMERA_SSID_PREFIX} found within 60 s");
        }
    }
}

fn is_camera_ssid(ssid: &str) -> bool {
    ssid.get(..CAMERA_SSID_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(CAMERA_SSID_PREFIX))
}

fn wifi_client() -> Result<(Runtime, NetworkManager)> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .context("starting the NetworkManager client")?;
    let nm = runtime
        .block_on(NetworkManager::new())
        .context("connecting to NetworkManager")?;
    Ok((runtime, nm))
}

/// NetworkManager, driven over D-Bus through `nmrs` on a private runtime so the
/// rest of the CLI can stay synchronous.
struct Wifi {
    runtime: Runtime,
    nm: NetworkManager,
    interface: String,
}

impl Wifi {
    fn new(interface: &str) -> Result<Self> {
        let (runtime, nm) = wifi_client()?;
        runtime
            .block_on(nm.wifi_device_by_interface(interface))
            .with_context(|| format!("finding Wi-Fi interface {interface}"))?;
        Ok(Self {
            runtime,
            nm,
            interface: interface.to_owned(),
        })
    }

    fn connected_to(&self, ssid: &str) -> Result<bool> {
        let device = self
            .runtime
            .block_on(self.nm.wifi_device_by_interface(&self.interface))?;
        Ok(device.state == DeviceState::Activated && device.active_ssid.as_deref() == Some(ssid))
    }

    /// UUID of the profile currently active on the interface, if any.
    fn active_profile(&self) -> Result<Option<String>> {
        let active = self
            .runtime
            .block_on(self.nm.list_active_connections())
            .context("listing active NetworkManager connections")?;
        Ok(active.into_iter().find_map(|connection| {
            let (uuid, interface) = match connection {
                ActiveConnection::Wifi(c) => (c.uuid, c.interface),
                ActiveConnection::Wired(c) => (c.uuid, c.interface),
                ActiveConnection::Other(c) => (c.uuid, c.interface),
                _ => return None,
            };
            (interface.as_deref() == Some(&self.interface)).then_some(uuid)
        }))
    }

    /// Keep NetworkManager from joining the camera's hotspot on its own, for
    /// example when the usual network drops while the hotspot happens to be up.
    /// Called right after connecting, so the active profile is the camera's.
    fn disable_autoconnect(&self) -> Result<()> {
        let uuid = self
            .active_profile()?
            .context("no active profile for the camera's Wi-Fi")?;
        let mut patch = SettingsPatch::default();
        patch.autoconnect = Some(false);
        self.runtime
            .block_on(self.nm.update_saved_connection(&uuid, patch))
            .context("turning off auto-connect for the camera's Wi-Fi profile")
    }

    fn restore(&self, previous: Option<&str>) -> Result<()> {
        if self.active_profile()?.as_deref() == previous {
            return Ok(());
        }
        let restore = self.runtime.block_on(async {
            match previous {
                Some(uuid) => {
                    let config = ConnectByUuidConfig::default().with_interface(&self.interface);
                    self.nm.connect_by_uuid(uuid, config).await
                }
                None => self.nm.disconnect(Some(&self.interface)).await,
            }
        });
        restore?;
        let interface = &self.interface;
        match previous {
            Some(uuid) => log::info!("Restored previous Wi-Fi profile {uuid} on {interface}"),
            None => log::info!("Disconnected Wi-Fi on {interface}"),
        }
        Ok(())
    }

    /// The hotspot took about 20 s to appear in testing; join it as soon as it does.
    fn join(&self, ssid: &str, password: Option<&str>) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let error = match self.try_join(ssid, password).map_err(|error| *error) {
                Ok(()) => return Ok(()),
                Err(ConnectionError::MissingPassword) => bail!(
                    "NetworkManager has no saved password for {ssid}; \
                     set WILDCAM_WIFI_PASSWORD or save the camera's Wi-Fi in NetworkManager"
                ),
                Err(ConnectionError::AuthFailed) => {
                    bail!("the Wi-Fi password for {ssid} was rejected")
                }
                Err(error) => error,
            };
            if Instant::now() >= deadline {
                return Err(
                    anyhow::Error::new(error).context("camera Wi-Fi did not come up within 120 s")
                );
            }
            thread::sleep(Duration::from_secs(3));
        }
    }

    fn try_join(&self, ssid: &str, password: Option<&str>) -> Result<(), Box<ConnectionError>> {
        let interface = Some(self.interface.as_str());
        self.runtime
            .block_on(async {
                // NetworkManager may refuse a scan while one is running; the listing
                // below still reflects the latest results.
                let _ = self.nm.scan_networks(interface).await;
                let networks = self.nm.list_networks(interface).await?;
                let network = networks
                    .iter()
                    .find(|network| network.ssid == ssid)
                    .ok_or(ConnectionError::NotFound)?;
                let security = match password {
                    Some(password) => WifiSecurity::WpaPsk {
                        psk: password.to_owned(),
                    },
                    None if !network.secured => WifiSecurity::Open,
                    // An empty key tells nmrs to use the password saved in NetworkManager.
                    None => WifiSecurity::WpaPsk { psk: String::new() },
                };
                self.nm.connect(ssid, interface, security).await
            })
            .map_err(Box::new)
    }
}

fn retry<T>(mut action: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 0..2 {
        match action() {
            Ok(value) => return Ok(value),
            Err(error) => log::warn!("{error:#}; retrying"),
        }
        thread::sleep(Duration::from_secs(3));
    }
    action()
}

#[cfg(test)]
mod tests {
    use super::is_camera_ssid;

    #[test]
    fn camera_ssid_prefix_matches_regardless_of_case() {
        for ssid in ["ceyomur", "CEYOMUR-a05e6ce6c32c", "cEyOmUr-123"] {
            assert!(is_camera_ssid(ssid), "did not match {ssid:?}");
        }
    }

    #[test]
    fn camera_ssid_prefix_must_be_at_the_start() {
        assert!(!is_camera_ssid("other-CEYOMUR"));
    }

    #[test]
    fn camera_ssid_prefix_rejects_the_old_misspelling() {
        assert!(!is_camera_ssid("CEYMOUR-123"));
    }
}
