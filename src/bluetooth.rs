//! Waking the CY95's Wi-Fi hotspot over Bluetooth LE through BlueZ's D-Bus API.

use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use zbus::blocking::fdo::ObjectManagerProxy;
use zbus::blocking::proxy::Builder;
use zbus::blocking::{Connection, Proxy, connection};
use zbus::fdo::ManagedObjects;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const BLUEZ: &str = "org.bluez";
const SERVICE: &str = "0000ffe0-0000-1000-8000-00805f9b34fb";
const WAKE: &str = "0000ffe9-0000-1000-8000-00805f9b34fb";
/// The camera ignores the wake command unless a client is subscribed to both
/// of these, even though it never sends anything on them.
const NOTIFY: [&str; 2] = [
    "0000ffeb-0000-1000-8000-00805f9b34fb",
    "0000ffea-0000-1000-8000-00805f9b34fb",
];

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
            eprintln!("ceymour-sync: disconnecting camera Bluetooth link: {error:#}");
        }
    }
}

/// Ask the camera at `mac` to start its Wi-Fi hotspot.
pub fn wake(mac: &str) -> Result<Link> {
    let connection = connection::Builder::system()?
        .method_timeout(Duration::from_secs(40))
        .build()
        .context("connecting to the system D-Bus")?;
    let device = find_camera(&connection, mac)?;
    let link = Link { connection, device };

    link.connect()?;
    let objects = managed_objects(&link.connection)?;
    let service = gatt_child(&objects, &link.device, "org.bluez.GattService1", SERVICE)?;
    link.subscribe(&objects, &service)?;

    // The camera only reacts to GPIO3 as a write without response.
    let options = HashMap::from([("type", Value::from("command"))]);
    link.characteristic(&objects, &service, WAKE)?
        .call::<_, _, ()>("WriteValue", &(b"GPIO3".to_vec(), options))
        .context("sending GPIO3 to the camera")?;
    Ok(link)
}

impl Link {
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

    /// Subscribe to the characteristics the camera requires before waking.
    fn subscribe(&self, objects: &ManagedObjects, service: &OwnedObjectPath) -> Result<()> {
        for uuid in NOTIFY {
            let characteristic = self.characteristic(objects, service, uuid)?;
            characteristic
                .call::<_, _, ()>("StartNotify", &())
                .with_context(|| format!("subscribing to camera characteristic {uuid}"))?;
            ensure!(
                wait_until(Duration::from_secs(5), || Ok(
                    characteristic.get_property::<bool>("Notifying")?
                ))?,
                "camera characteristic {uuid} did not start notifying"
            );
            thread::sleep(Duration::from_secs(1));
        }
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

/// The camera's BlueZ device, after an LE scan that sees it advertising.
fn find_camera(connection: &Connection, mac: &str) -> Result<OwnedObjectPath> {
    let objects = managed_objects(connection)?;
    if let Some((path, properties)) = device(&objects, mac)
        && properties
            .get("Connected")
            .and_then(|v| v.downcast_ref::<bool>().ok())
            == Some(true)
    {
        return Ok(path);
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
        found = device(&managed_objects(connection)?, mac)
            .filter(|(_, properties)| properties.contains_key("RSSI"))
            .map(|(path, _)| path);
        Ok(found.is_some())
    });
    // Stop scanning before connecting; an active scan can abort LE connections.
    let stopped = adapter.call::<_, _, ()>("StopDiscovery", &());
    scan?;
    stopped.context("stopping the Bluetooth LE scan")?;
    found.with_context(|| format!("camera {mac} is not advertising over Bluetooth"))
}

fn device(
    objects: &ManagedObjects,
    mac: &str,
) -> Option<(OwnedObjectPath, HashMap<String, OwnedValue>)> {
    objects.iter().find_map(|(path, interfaces)| {
        let properties = interface(interfaces, "org.bluez.Device1")?;
        let address = properties.get("Address")?.downcast_ref::<&str>().ok()?;
        address.eq_ignore_ascii_case(mac).then(|| {
            let properties = properties
                .iter()
                .filter_map(|(name, value)| Some((name.clone(), value.try_clone().ok()?)))
                .collect();
            (path.clone(), properties)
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
