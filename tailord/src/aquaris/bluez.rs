//! Access to Bluetooth LE devices through BlueZ.

use std::collections::HashMap;

use zbus::{
    fdo::{ManagedObjects, ObjectManagerProxy},
    names::OwnedInterfaceName,
    proxy,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
    Connection,
};

const BLUEZ_SERVICE: &str = "org.bluez";
const ADAPTER_INTERFACE: &str = "org.bluez.Adapter1";
const DEVICE_INTERFACE: &str = "org.bluez.Device1";
const CHARACTERISTIC_INTERFACE: &str = "org.bluez.GattCharacteristic1";

#[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
pub trait Adapter {
    fn set_discovery_filter(&self, filter: HashMap<&str, Value<'_>>) -> zbus::Result<()>;

    fn start_discovery(&self) -> zbus::Result<()>;

    fn stop_discovery(&self) -> zbus::Result<()>;
}

#[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
pub trait Device {
    fn connect(&self) -> zbus::Result<()>;

    fn disconnect(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn connected(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn services_resolved(&self) -> zbus::Result<bool>;
}

#[proxy(
    interface = "org.bluez.GattCharacteristic1",
    default_service = "org.bluez"
)]
pub trait GattCharacteristic {
    fn write_value(&self, value: &[u8], options: HashMap<&str, Value<'_>>) -> zbus::Result<()>;
}

/// Options to write a value and wait for the confirmation of the device.
pub fn write_request() -> HashMap<&'static str, Value<'static>> {
    HashMap::from([("type", Value::from("request"))])
}

/// Check if BlueZ returned the given error.
pub fn is_error(err: &zbus::Error, name: &str) -> bool {
    matches!(err, zbus::Error::MethodError(error_name, _, _) if error_name.as_str() == name)
}

/// All objects of BlueZ at one point in time.
///
/// BlueZ removes devices that aren't paired some time after they stop advertising or if
/// connecting to them fails, so look them up again instead of keeping their paths.
pub struct Objects(ManagedObjects);

impl Objects {
    pub async fn get(connection: &Connection) -> zbus::Result<Self> {
        let proxy = ObjectManagerProxy::builder(connection)
            .destination(BLUEZ_SERVICE)?
            .path("/")?
            .build()
            .await?;
        Ok(Self(proxy.get_managed_objects().await?))
    }

    /// The first Bluetooth adapter.
    pub fn adapter(&self) -> Option<OwnedObjectPath> {
        self.0
            .iter()
            .filter(|(_, interfaces)| interface(interfaces, ADAPTER_INTERFACE).is_some())
            .map(|(path, _)| path)
            .min_by_key(|path| path.as_str())
            .cloned()
    }

    /// The device whose name contains one of the given names.
    /// Prefers connected devices, then the device with the strongest signal.
    pub fn device(&self, names: &[&str]) -> Option<OwnedObjectPath> {
        self.0
            .iter()
            .filter_map(|(path, interfaces)| {
                let properties = interface(interfaces, DEVICE_INTERFACE)?;
                let name = property::<&str>(properties, "Name")?.to_lowercase();
                if !names.iter().any(|n| name.contains(&n.to_lowercase())) {
                    return None;
                }
                let connected = property::<bool>(properties, "Connected").unwrap_or(false);
                // Only devices that were found during the current search have a signal strength.
                let rssi = property::<i16>(properties, "RSSI").unwrap_or(i16::MIN);
                Some(((connected, rssi), path))
            })
            .max_by_key(|(priority, _)| *priority)
            .map(|(_, path)| path.clone())
    }

    /// The GATT characteristic of a device with the given UUID.
    pub fn characteristic(&self, device: &OwnedObjectPath, uuid: &str) -> Option<OwnedObjectPath> {
        let prefix = format!("{}/", device.as_str());
        self.0
            .iter()
            .find(|(path, interfaces)| {
                path.as_str().starts_with(&prefix)
                    && interface(interfaces, CHARACTERISTIC_INTERFACE)
                        .and_then(|properties| property::<&str>(properties, "UUID"))
                        .is_some_and(|value| value.eq_ignore_ascii_case(uuid))
            })
            .map(|(path, _)| path.clone())
    }
}

fn interface<'a>(
    interfaces: &'a HashMap<OwnedInterfaceName, HashMap<String, OwnedValue>>,
    name: &str,
) -> Option<&'a HashMap<String, OwnedValue>> {
    interfaces
        .iter()
        .find(|(interface, _)| interface.as_str() == name)
        .map(|(_, properties)| properties)
}

fn property<'a, T>(properties: &'a HashMap<String, OwnedValue>, name: &str) -> Option<T>
where
    T: TryFrom<&'a Value<'a>>,
    <T as TryFrom<&'a Value<'a>>>::Error: Into<zbus::zvariant::Error>,
{
    properties.get(name)?.downcast_ref::<T>().ok()
}
