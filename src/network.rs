use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use nmrs::models::SettingsSummary;
use nmrs::{
    AccessPoint, ActiveConnection, ConnectByUuidConfig, ConnectionError, DeviceState,
    NetworkManager, SettingsPatch, WifiDevice, WifiSecurity,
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

/// Join the camera's Wi-Fi, waking it over Bluetooth if needed, and run `sync` on it.
/// A hotspot this woke is turned off afterwards with `turn_off`.
pub fn on_camera_wifi(
    interface: Option<&str>,
    bluetooth_mac: impl FnOnce() -> Result<String>,
    gpio3: bool,
    sync: impl FnOnce() -> Result<()>,
    turn_off: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let wifi = Wifi::new(interface)?;
    let interface = &wifi.interface;
    let device = wifi
        .runtime
        .block_on(wifi.nm.wifi_device_by_interface(interface))?;
    if is_on_camera_wifi(&device) {
        return sync();
    }

    let previous = wifi.active_profile()?;
    let result = (|| {
        let link = wifi.connect_camera(&device, bluetooth_mac, gpio3)?;
        wifi.disable_autoconnect()?;
        // Keep the link alive during sync in case the hotspot depends on it.
        let synced = sync();
        if let Some(link) = link {
            turn_off_camera_wifi(&link, turn_off);
        }
        synced
    })();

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

/// Turn off the camera's hotspot as the vendor app does: over HTTP, then with
/// GPIO2 over Bluetooth once the camera has confirmed.
fn turn_off_camera_wifi(link: &bluetooth::Link, turn_off: impl FnOnce() -> Result<()>) {
    log::info!("Turning off camera Wi-Fi");
    let result = turn_off()
        .context("asking the camera to turn off its Wi-Fi")
        .and_then(|()| link.send_gpio2());
    if let Err(error) = result {
        log::warn!("turning off camera Wi-Fi: {error:#}");
    }
}

const CAMERA_SSID_PREFIX: &str = "CEYOMUR-";

fn is_camera_ssid(ssid: &str) -> bool {
    ssid.get(..CAMERA_SSID_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(CAMERA_SSID_PREFIX))
}

fn is_on_camera_wifi(device: &WifiDevice) -> bool {
    device.state == DeviceState::Activated
        && device.active_ssid.as_deref().is_some_and(is_camera_ssid)
}

fn detect_wifi_interface(devices: &[WifiDevice]) -> Result<&str> {
    devices
        .iter()
        .filter(|device| {
            device.managed
                && !device.interface.is_empty()
                && matches!(device.state, DeviceState::Activated | DeviceState::Disconnected)
        })
        .min_by_key(|device| {
            (
                !is_on_camera_wifi(device),
                device.state != DeviceState::Activated,
                device.interface.as_str(),
            )
        })
        .map(|device| device.interface.as_str())
        .context("no available Wi-Fi interface managed by NetworkManager; check that Wi-Fi is enabled or pass --interface")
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
    fn new(interface: Option<&str>) -> Result<Self> {
        let (runtime, nm) = wifi_client()?;
        let interface = match interface {
            Some(interface) => {
                runtime
                    .block_on(nm.wifi_device_by_interface(interface))
                    .with_context(|| format!("finding Wi-Fi interface {interface}"))?;
                interface.to_owned()
            }
            None => {
                let devices = runtime
                    .block_on(nm.list_wifi_devices())
                    .context("listing NetworkManager Wi-Fi interfaces")?;
                let interface = detect_wifi_interface(&devices)?;
                log::info!("Using Wi-Fi interface {interface}");
                interface.to_owned()
            }
        };
        Ok(Self {
            runtime,
            nm,
            interface,
        })
    }

    fn connect_camera(
        &self,
        device: &WifiDevice,
        bluetooth_mac: impl FnOnce() -> Result<String>,
        gpio3: bool,
    ) -> Result<Option<bluetooth::Link>> {
        let interface = &self.interface;
        if let Some(hotspot) = self.find_camera_hotspot(device)? {
            let ssid = &hotspot.ssid;
            log::info!("Joining existing camera Wi-Fi {ssid:?} on {interface}");
            self.join_existing(&hotspot)?;
            log::info!("Connected to camera Wi-Fi {ssid:?} on {interface}");
            return Ok(None);
        }

        let mac = bluetooth_mac()?;
        log::info!("Waking camera at {mac} over Bluetooth");
        let (link, details) =
            retry(|| bluetooth::wake(&mac, gpio3)).context("waking camera over Bluetooth")?;
        let ssid = &details.ssid;
        log::info!("Waiting for camera Wi-Fi {ssid} on {interface}");
        self.join(ssid, &details.password)
            .context("joining camera Wi-Fi")?;
        log::info!("Connected to camera Wi-Fi {ssid:?} on {interface}");
        Ok(Some(link))
    }

    fn find_camera_hotspot(&self, device: &WifiDevice) -> Result<Option<AccessPoint>> {
        let interface = Some(self.interface.as_str());
        let last_scan = self.wait_for_scan(device, interface)?;
        let access_points = self
            .runtime
            .block_on(self.nm.list_access_points(interface))
            .context("listing visible Wi-Fi access points")?;
        Ok(access_points
            .into_iter()
            .filter(|ap| is_camera_ssid(&ap.ssid))
            .filter(|ap| last_scan.is_none_or(|scan| ap.last_seen_secs > Some(scan / 1000)))
            .max_by(|a, b| {
                a.strength
                    .cmp(&b.strength)
                    .then_with(|| a.ssid.cmp(&b.ssid))
            }))
    }

    /// Return the previous scan timestamp if a fresh scan completed. NetworkManager
    /// can retain access points that weren't seen in the latest scan.
    fn wait_for_scan(&self, device: &WifiDevice, interface: Option<&str>) -> Result<Option<i64>> {
        let proxy = self.runtime.block_on(async {
            zbus::proxy::Builder::<zbus::Proxy<'_>>::new(self.nm.dbus_connection())
                .destination("org.freedesktop.NetworkManager")?
                .path(device.path.as_str())?
                .interface("org.freedesktop.NetworkManager.Device.Wireless")?
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .await
        })?;
        let previous = self
            .runtime
            .block_on(proxy.get_property::<i64>("LastScan"))?;
        // A scan already in progress can complete even if the request was refused.
        let _ = self.runtime.block_on(self.nm.scan_networks(interface));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let current = self
                .runtime
                .block_on(proxy.get_property::<i64>("LastScan"))?;
            if current > previous {
                return Ok(Some(previous));
            }
            thread::sleep(Duration::from_millis(250));
        }
        Ok(None)
    }

    fn join_existing(&self, hotspot: &AccessPoint) -> Result<()> {
        let ssid = &hotspot.ssid;
        self.runtime
            .block_on(async {
                let profiles = self.nm.list_saved_connections().await?;
                let saved = profiles.iter().find(|profile| {
                    matches!(&profile.summary, SettingsSummary::Wifi { ssid: saved, .. } if saved == ssid)
                        && profile.interface_name.as_deref().is_none_or(|name| name == self.interface)
                });
                if let Some(profile) = saved {
                    let config = ConnectByUuidConfig::default().with_interface(&self.interface);
                    return self.nm.connect_by_uuid(&profile.uuid, config).await;
                }
                let security = if hotspot.security.is_open() {
                    WifiSecurity::Open
                } else {
                    WifiSecurity::WpaPsk { psk: "12345678".to_owned() }
                };
                self.nm.connect(ssid, Some(&self.interface), security).await
            })
            .with_context(|| format!("joining existing camera Wi-Fi {ssid:?}; check its saved NetworkManager credentials"))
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
    /// The camera occasionally rejects its own password right after waking, so a
    /// rejection is retried a few times before it is reported.
    fn join(&self, ssid: &str, password: &str) -> Result<()> {
        const ATTEMPTS_PER_PASSWORD: u32 = 3;
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut rejections = 0;
        loop {
            let error = match self.try_join(ssid, password).map_err(|error| *error) {
                Ok(()) => return Ok(()),
                Err(ConnectionError::AuthFailed) => {
                    rejections += 1;
                    ensure!(
                        rejections < ATTEMPTS_PER_PASSWORD,
                        "the Wi-Fi password for {ssid} was rejected {rejections} times"
                    );
                    log::warn!("the Wi-Fi password for {ssid} was rejected; retrying");
                    ConnectionError::AuthFailed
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

    fn try_join(&self, ssid: &str, password: &str) -> Result<(), Box<ConnectionError>> {
        let interface = Some(self.interface.as_str());
        self.runtime
            .block_on(async {
                // NetworkManager may refuse a scan while one is running; the listing
                // below still reflects the latest results.
                let _ = self.nm.scan_networks(interface).await;
                let networks = self.nm.list_networks(interface).await?;
                if !networks.iter().any(|network| network.ssid == ssid) {
                    return Err(ConnectionError::NotFound);
                }
                let security = WifiSecurity::WpaPsk {
                    psk: password.to_owned(),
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
        for ssid in ["CEYOMUR-", "CEYOMUR-a05e6ce6c32c", "cEyOmUr-123"] {
            assert!(is_camera_ssid(ssid), "did not match {ssid:?}");
        }
    }

    #[test]
    fn camera_ssid_prefix_must_be_at_the_start() {
        assert!(!is_camera_ssid("other-CEYOMUR-123"));
        assert!(!is_camera_ssid("CEYOMUR"));
        assert!(!is_camera_ssid("CEYOMOUR-123"));
    }

    #[test]
    fn camera_ssid_prefix_rejects_the_old_misspelling() {
        assert!(!is_camera_ssid("CEYMOUR-123"));
    }
}
