//! Waking the CY95's Wi-Fi hotspot over Bluetooth LE through BlueZ's D-Bus API.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use zbus::blocking::fdo::{ObjectManagerProxy, PropertiesProxy};
use zbus::blocking::proxy::Builder;
use zbus::blocking::{Connection, Proxy, connection};
use zbus::fdo::ManagedObjects;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const BLUEZ: &str = "org.bluez";
const SERVICE: &str = "0000ffe0-0000-1000-8000-00805f9b34fb";
const COMMAND: &str = "0000ffe9-0000-1000-8000-00805f9b34fb";
/// Once subscribed, the camera repeats each Wi-Fi detail here until it is
/// acknowledged. Without a subscription, the camera ignores GPIO3.
const NOTIFY: &str = "0000ffeb-0000-1000-8000-00805f9b34fb";
/// The vendor app reads the firmware version here before sending GPIO3.
const VERSION: &str = "0000ffea-0000-1000-8000-00805f9b34fb";

/// An open Bluetooth link to the camera. BlueZ ends the notification
/// subscriptions when this D-Bus connection closes, so keep the link until the
/// camera's Wi-Fi is no longer needed.
pub struct Link {
    connection: Connection,
    device: OwnedObjectPath,
}

impl Drop for Link {
    fn drop(&mut self) {
        let disconnect = proxy(&self.connection, &self.device, "org.bluez.Device1")
            .and_then(|device| Ok(device.call::<_, _, ()>("Disconnect", &())?));
        if let Err(error) = disconnect {
            log::warn!("disconnecting camera Bluetooth link: {error:#}");
        }
    }
}

/// The camera's Wi-Fi details, as it reports them over Bluetooth.
pub struct WifiDetails {
    pub ssid: String,
    pub password: String,
    pub address: Option<Ipv4Addr>,
}

/// Ask the camera at `mac` to start its Wi-Fi hotspot and return the Wi-Fi
/// details it reports. Sending GPIO3 can be skipped to test whether the
/// notification handshake alone wakes the camera.
pub fn wake(mac: &str, gpio3: bool) -> Result<(Link, WifiDetails)> {
    let connection = connect_to_bluez()?;
    let (device, _) = find_camera(&connection, |address, _| address.eq_ignore_ascii_case(mac))?
        .with_context(|| format!("camera {mac} is not advertising over Bluetooth"))?;
    wake_device(connection, device, gpio3)
}

/// Find a nearby CY95, ask it to start its Wi-Fi hotspot, and return its MAC
/// with the Wi-Fi details it reports.
pub fn detect_and_wake(gpio3: bool) -> Result<(String, Link, WifiDetails)> {
    let connection = connect_to_bluez()?;
    let (device, mac) = find_camera(&connection, |_, name| name.is_some_and(is_camera_name))?
        .with_context(|| {
            format!(
                "no camera found over Bluetooth (looking for a name containing {})",
                CAMERA_NAMES.join(", ")
            )
        })?;
    log::info!("Waking camera at {mac} over Bluetooth");
    let (link, details) = wake_device(connection, device, gpio3)
        .with_context(|| format!("waking camera {mac} over Bluetooth"))?;
    Ok((mac, link, details))
}

/// Parts of the Bluetooth names the vendor app accepts as cameras.
const CAMERA_NAMES: [&str; 3] = ["CMT", "JGHT-", "HTC-"];

fn is_camera_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    CAMERA_NAMES.iter().any(|part| name.contains(part))
}

fn connect_to_bluez() -> Result<Connection> {
    connection::Builder::system()?
        .method_timeout(Duration::from_secs(40))
        .build()
        .context("connecting to the system D-Bus")
}

fn wake_device(
    connection: Connection,
    device: OwnedObjectPath,
    gpio3: bool,
) -> Result<(Link, WifiDetails)> {
    let link = Link { connection, device };

    link.connect()?;
    let objects = managed_objects(&link.connection)?;
    let service = gatt_child(&objects, &link.device, "org.bluez.GattService1", SERVICE)?;
    let notifications = link.subscribe(&objects, &service)?;
    link.read_version(&objects, &service)?;

    let command = link.characteristic(&objects, &service, COMMAND)?;
    if gpio3 {
        write(&command, b"GPIO3")?;
    } else {
        log::info!("Not sending GPIO3 to the camera");
    }
    let details = handshake(&notifications, |reply| write(&command, reply))
        .context("reading the camera's Wi-Fi details over Bluetooth")?;
    Ok((link, details))
}

/// Send `bytes` to the camera's command characteristic. The camera only
/// reacts to commands written without response.
fn write(command: &Proxy<'_>, bytes: &[u8]) -> Result<()> {
    let options = HashMap::from([("type", Value::from("command"))]);
    command
        .call::<_, _, ()>("WriteValue", &(bytes.to_vec(), options))
        .with_context(|| format!("sending {} to the camera", String::from_utf8_lossy(bytes)))
}

/// Acknowledge each Wi-Fi detail the camera notifies until it has reported
/// all of them, as the vendor app does.
fn handshake(
    notifications: &Receiver<Vec<u8>>,
    mut send: impl FnMut(&[u8]) -> Result<()>,
) -> Result<WifiDetails> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut reported = Reported::default();
    loop {
        if let Some(details) = reported.details() {
            return Ok(details);
        }
        let value = notifications
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("camera did not report all of its Wi-Fi details")?;
        log::debug!("camera notification {value:02x?}");
        if let Some(reply) = reported.record(&value) {
            send(&reply)?;
        }
    }
}

/// The Wi-Fi details the camera has notified so far.
#[derive(Default)]
struct Reported {
    ssid: Option<String>,
    ssid_suffix: Option<String>,
    password: Option<String>,
    address: Option<Ipv4Addr>,
}

impl Reported {
    /// Record a notification and return the command that acknowledges it, or
    /// `None` if it is not one the vendor app accepts.
    fn record(&mut self, value: &[u8]) -> Option<[u8; 5]> {
        let tag = value.get(..4)?;
        match tag {
            b"[SD]" => self.ssid = Some(text(&value[4..])),
            b"[PD]" => self.password = Some(password(value)?),
            b"[BT]" => self.record_bt(value)?,
            _ => return None,
        }
        Some([b'G', b'E', b'T', tag[1], tag[2]])
    }

    /// `[BT]` is binary: a status byte, six bytes the SSID ends with in hex,
    /// and optionally the camera's IPv4 address.
    fn record_bt(&mut self, value: &[u8]) -> Option<()> {
        if !matches!(value.len(), 11 | 15) {
            return None;
        }
        log::debug!("camera [BT] status {:?}", char::from(value[4]));
        self.ssid_suffix = Some(
            value[5..11]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );
        self.address = value
            .get(11..15)
            .and_then(|octets| <[u8; 4]>::try_from(octets).ok())
            .map(Ipv4Addr::from);
        Some(())
    }

    fn details(&self) -> Option<WifiDetails> {
        let ssid = self.ssid.as_deref()?;
        let suffix = self.ssid_suffix.as_deref()?;
        Some(WifiDetails {
            ssid: if ssid.contains(suffix) {
                ssid.to_owned()
            } else {
                format!("{ssid}{suffix}")
            },
            password: self.password.clone()?,
            address: self.address,
        })
    }
}

/// The camera pads its text notifications with zero bytes.
fn text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter(|&&byte| byte != 0)
        .map(|&byte| char::from(byte))
        .collect()
}

/// `[PD]` holds the eight-character Wi-Fi password, optionally followed by
/// four characters the vendor app compares against its saved password.
fn password(value: &[u8]) -> Option<String> {
    let text = text(value);
    matches!(text.chars().count(), 12 | 16).then(|| text.chars().skip(4).take(8).collect())
}

impl Link {
    /// Send GPIO2 to turn off the camera's Wi-Fi. The vendor app sends it
    /// after asking the camera over HTTP to turn off its Wi-Fi.
    pub fn send_gpio2(&self) -> Result<()> {
        let objects = managed_objects(&self.connection)?;
        let service = gatt_child(&objects, &self.device, "org.bluez.GattService1", SERVICE)?;
        write(&self.characteristic(&objects, &service, COMMAND)?, b"GPIO2")
    }

    /// Connect to the camera and wait until BlueZ has resolved its GATT services.
    fn connect(&self) -> Result<()> {
        let device = proxy(&self.connection, &self.device, "org.bluez.Device1")?;
        if !device.get_property::<bool>("Connected")? {
            device
                .call::<_, _, ()>("Connect", &())
                .context("connecting to camera over Bluetooth")?;
        }
        let connected = Instant::now();
        ensure!(
            wait_until(Duration::from_secs(20), || Ok(
                device.get_property::<bool>("ServicesResolved")?
            ))?,
            "BlueZ did not resolve the camera's GATT services"
        );
        // Pace the steps like the sequence that woke the camera in testing.
        thread::sleep(Duration::from_secs(10).saturating_sub(connected.elapsed()));
        Ok(())
    }

    /// Subscribe to the notifications the camera requires before waking, and
    /// return the values it notifies.
    fn subscribe(
        &self,
        objects: &ManagedObjects,
        service: &OwnedObjectPath,
    ) -> Result<Receiver<Vec<u8>>> {
        let path = gatt_child(objects, service, "org.bluez.GattCharacteristic1", NOTIFY)?;
        // Listen before subscribing so that no notification is missed.
        let notifications = self.notifications(&path)?;
        let characteristic = proxy(&self.connection, &path, "org.bluez.GattCharacteristic1")?;
        characteristic
            .call::<_, _, ()>("StartNotify", &())
            .with_context(|| format!("subscribing to camera characteristic {NOTIFY}"))?;
        ensure!(
            wait_until(Duration::from_secs(5), || Ok(
                characteristic.get_property::<bool>("Notifying")?
            ))?,
            "camera characteristic {NOTIFY} did not start notifying"
        );
        thread::sleep(Duration::from_secs(1));
        Ok(notifications)
    }

    /// Forward the values BlueZ reports for the characteristic at `path` until
    /// the receiver is dropped.
    fn notifications(&self, path: &OwnedObjectPath) -> Result<Receiver<Vec<u8>>> {
        let signals = PropertiesProxy::builder(&self.connection)
            .destination(BLUEZ)?
            .path(path.clone().into_inner())?
            .cache_properties(CacheProperties::No)
            .build()?
            .receive_properties_changed()
            .context("listening for camera notifications")?;
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for signal in signals {
                let value = signal.args().ok().and_then(|args| {
                    let value = args.changed_properties().get("Value")?.try_clone().ok()?;
                    Vec::<u8>::try_from(value).ok()
                });
                if let Some(value) = value
                    && sender.send(value).is_err()
                {
                    break;
                }
            }
        });
        Ok(receiver)
    }

    /// Read the firmware version, as the vendor app does before waking.
    fn read_version(&self, objects: &ManagedObjects, service: &OwnedObjectPath) -> Result<()> {
        let options = HashMap::<&str, Value>::new();
        let version = self
            .characteristic(objects, service, VERSION)?
            .call::<_, _, Vec<u8>>("ReadValue", &(options,))
            .context("reading the camera firmware version")?;
        log::info!(
            "Camera firmware version: {:?}",
            String::from_utf8_lossy(&version).trim_end_matches('\0')
        );
        thread::sleep(Duration::from_secs(1));
        Ok(())
    }

    fn characteristic(
        &self,
        objects: &ManagedObjects,
        service: &OwnedObjectPath,
        uuid: &str,
    ) -> Result<Proxy<'static>> {
        let path = gatt_child(objects, service, "org.bluez.GattCharacteristic1", uuid)?;
        proxy(&self.connection, &path, "org.bluez.GattCharacteristic1")
    }
}

/// Find a BlueZ device whose address and name (if it has one) `matches`, that
/// is connected or seen during an LE scan.
fn find_camera(
    connection: &Connection,
    matches: impl Fn(&str, Option<&str>) -> bool,
) -> Result<Option<(OwnedObjectPath, String)>> {
    Ok(search(connection, matches)?.map(|device| {
        match &device.name {
            Some(name) => log::info!("Found camera {name:?} at {}", device.address),
            None => log::info!("Found camera at {} (no Bluetooth name)", device.address),
        }
        (device.path, device.address)
    }))
}

/// A BlueZ device and what it reports about itself.
struct Device {
    path: OwnedObjectPath,
    address: String,
    name: Option<String>,
}

fn search(
    connection: &Connection,
    matches: impl Fn(&str, Option<&str>) -> bool,
) -> Result<Option<Device>> {
    let objects = managed_objects(connection)?;
    if let Some(connected) = device(&objects, &matches, |properties| {
        properties
            .get("Connected")
            .and_then(|v| v.downcast_ref::<bool>().ok())
            == Some(true)
    }) {
        return Ok(Some(connected));
    }

    let mut adapters: Vec<_> = objects
        .iter()
        .filter(|(_, interfaces)| interface(interfaces, "org.bluez.Adapter1").is_some())
        .map(|(path, _)| path.clone())
        .collect();
    adapters.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let adapter = adapters.first().context("no Bluetooth adapter found")?;
    let adapter = proxy(connection, adapter, "org.bluez.Adapter1")?;
    adapter
        .call::<_, _, ()>(
            "SetDiscoveryFilter",
            &HashMap::from([("Transport", Value::from("le"))]),
        )
        .context("setting the Bluetooth LE scan filter")?;
    adapter
        .call::<_, _, ()>("StartDiscovery", &())
        .context("starting a Bluetooth LE scan")?;

    // BlueZ only reports RSSI for devices heard during this scan.
    let mut found = None;
    let scan = wait_until(Duration::from_secs(20), || {
        found = device(&managed_objects(connection)?, &matches, |properties| {
            properties.contains_key("RSSI")
        });
        Ok(found.is_some())
    });
    // Stop scanning before connecting; an active scan can abort LE connections.
    let stopped = adapter.call::<_, _, ()>("StopDiscovery", &());
    scan?;
    stopped.context("stopping the Bluetooth LE scan")?;
    Ok(found)
}

fn device(
    objects: &ManagedObjects,
    matches: &impl Fn(&str, Option<&str>) -> bool,
    available: impl Fn(&HashMap<String, OwnedValue>) -> bool,
) -> Option<Device> {
    objects.iter().find_map(|(path, interfaces)| {
        let properties = interface(interfaces, "org.bluez.Device1")?;
        let address = properties.get("Address")?.downcast_ref::<&str>().ok()?;
        let name = properties
            .get("Name")
            .and_then(|name| name.downcast_ref::<&str>().ok());
        (matches(address, name) && available(properties)).then(|| Device {
            path: path.clone(),
            address: address.to_owned(),
            name: name.map(str::to_owned),
        })
    })
}

fn gatt_child(
    objects: &ManagedObjects,
    parent: &OwnedObjectPath,
    kind: &str,
    uuid: &str,
) -> Result<OwnedObjectPath> {
    objects
        .iter()
        .find(|(path, interfaces)| {
            path.as_str().rsplit_once('/').map(|(prefix, _)| prefix) == Some(parent.as_str())
                && interface(interfaces, kind)
                    .and_then(|properties| properties.get("UUID"))
                    .and_then(|value| value.downcast_ref::<&str>().ok())
                    .is_some_and(|value| value.eq_ignore_ascii_case(uuid))
        })
        .map(|(path, _)| path.clone())
        .with_context(|| format!("camera does not expose GATT UUID {uuid}"))
}

fn interface<'a>(
    interfaces: &'a HashMap<zbus::names::OwnedInterfaceName, HashMap<String, OwnedValue>>,
    name: &str,
) -> Option<&'a HashMap<String, OwnedValue>> {
    interfaces
        .iter()
        .find_map(|(interface, properties)| (interface.as_str() == name).then_some(properties))
}

fn managed_objects(connection: &Connection) -> Result<ManagedObjects> {
    let manager = ObjectManagerProxy::builder(connection)
        .destination(BLUEZ)?
        .path("/")?
        .build()?;
    manager
        .get_managed_objects()
        .context("listing BlueZ objects; is bluetoothd running?")
}

fn proxy(
    connection: &Connection,
    path: &OwnedObjectPath,
    interface: &'static str,
) -> Result<Proxy<'static>> {
    Ok(Builder::<Proxy>::new(connection)
        .destination(BLUEZ)?
        .path(path.clone().into_inner())?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()?)
}

fn wait_until(timeout: Duration, mut ready: impl FnMut() -> Result<bool>) -> Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        if ready()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::{Reported, is_camera_name};
    use std::net::Ipv4Addr;

    const BT: [u8; 15] = [
        b'[', b'B', b'T', b']', b'1', 0xa0, 0x5e, 0x6c, 0xe6, 0xc3, 0x2c, 192, 168, 8, 120,
    ];

    #[test]
    fn handshake_acknowledges_and_combines_the_wifi_details() {
        let mut reported = Reported::default();
        assert_eq!(reported.record(b"[SD]CEYOMUR-\0\0\0\0"), Some(*b"GETSD"));
        assert_eq!(reported.record(b"[PD]12345678\0\0\0\0"), Some(*b"GETPD"));
        assert!(reported.details().is_none());
        assert_eq!(reported.record(&BT), Some(*b"GETBT"));

        let details = reported.details().unwrap();
        assert_eq!(details.ssid, "CEYOMUR-a05e6ce6c32c");
        assert_eq!(details.password, "12345678");
        assert_eq!(details.address, Some(Ipv4Addr::new(192, 168, 8, 120)));
    }

    #[test]
    fn handshake_keeps_a_full_ssid_and_drops_the_password_suffix() {
        let mut reported = Reported::default();
        reported.record(b"[SD]CEYOMUR-a05e6ce6c32c");
        reported.record(b"[PD]87654321abcd");
        reported.record(&BT[..11]);
        let details = reported.details().unwrap();
        assert_eq!(details.ssid, "CEYOMUR-a05e6ce6c32c");
        assert_eq!(details.password, "87654321");
        assert_eq!(details.address, None);
    }

    #[test]
    fn handshake_ignores_notifications_the_app_rejects() {
        let mut reported = Reported::default();
        assert_eq!(reported.record(b"[PD]1234"), None);
        assert_eq!(reported.record(&BT[..12]), None);
        assert_eq!(reported.record(b"[XX]1"), None);
        assert_eq!(reported.record(b"[S"), None);
        assert!(reported.details().is_none());
    }

    #[test]
    fn camera_names_match_the_vendor_app_without_regard_to_case() {
        for name in [
            "HTC-3436692b",
            "htc-3436692b",
            "JGHT-1234",
            "My CMT cam",
            "cmt",
        ] {
            assert!(is_camera_name(name), "did not match {name:?}");
        }
    }

    #[test]
    fn camera_names_reject_other_devices() {
        for name in ["Magic Trackpad", "HTC", "JGHT", ""] {
            assert!(!is_camera_name(name), "matched {name:?}");
        }
    }
}
