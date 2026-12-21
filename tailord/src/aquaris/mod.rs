//! Support for the TUXEDO Aquaris, a water cooler that is controlled over Bluetooth LE.

mod bluez;
mod protocol;

use std::{
    collections::HashMap,
    future::pending,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use futures_lite::StreamExt;
use tailor_api::{AquarisSettings, AquarisState};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{sleep, sleep_until, timeout, Instant},
};
use zbus::{fdo, proxy::PropertyStream, zvariant::OwnedObjectPath, zvariant::Value, Connection};

use crate::{
    profiles::CONFIG_DIR,
    suspend::{get_suspend_receiver, process_suspend},
    util,
};
use bluez::{AdapterProxy, DeviceProxy, GattCharacteristicProxy, Objects};

/// Names of the supported models as they are advertised over Bluetooth.
const MODEL_NAMES: [&str; 2] = ["LCT21001", "LCT22002"];
/// The commands are sent to the TX characteristic of the Nordic UART service.
const UART_TX_UUID: &str = "6e400002-b5a3-f393-e0a9-e50e24dcca9e";

const SETTINGS_NAME: &str = "aquaris";

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const SERVICES_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_DELAY: Duration = Duration::from_secs(10);
const RECONNECT_ATTEMPTS: u8 = 6;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

pub enum AquarisCommand {
    Connect(oneshot::Sender<fdo::Result<()>>),
    Disconnect(oneshot::Sender<fdo::Result<()>>),
}

pub struct AquarisRuntimeHandle {
    pub command_sender: mpsc::Sender<AquarisCommand>,
    pub settings_sender: watch::Sender<AquarisSettings>,
    pub state_receiver: watch::Receiver<AquarisState>,
}

pub struct AquarisRuntime {
    command_receiver: mpsc::Receiver<AquarisCommand>,
    settings_receiver: watch::Receiver<AquarisSettings>,
    state_sender: watch::Sender<AquarisState>,
    link: Option<Link>,
    /// Set while trying to connect again after the connection was lost.
    reconnect: Option<Reconnect>,
    /// Set while the Aquaris is connected and pumping, so the fans may run slower.
    water_cooling: Arc<AtomicBool>,
}

struct Reconnect {
    at: Instant,
    attempts_left: u8,
}

/// An established connection.
struct Link {
    device: DeviceProxy<'static>,
    uart_tx: GattCharacteristicProxy<'static>,
    connected_changes: PropertyStream<'static, bool>,
}

/// The Aquaris only cools while its pump and its fan run, so only then the fans
/// of the laptop may use the lower minimum speeds of water cooling.
fn cools(settings: &AquarisSettings) -> bool {
    settings.pump.is_some() && settings.fan_speed.is_some_and(|speed| speed > 0)
}

pub fn load_settings() -> AquarisSettings {
    match try_load_settings() {
        Ok(Some(settings)) => settings,
        Ok(None) => AquarisSettings::default(),
        Err(err) => {
            tracing::error!("Failed to load the Aquaris settings, using the defaults: `{err}`");
            AquarisSettings::default()
        }
    }
}

fn try_load_settings() -> fdo::Result<Option<AquarisSettings>> {
    let path = util::normalize_json_path(CONFIG_DIR, SETTINGS_NAME)?;
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(fdo::Error::IOError(err.to_string())),
    };
    let settings: AquarisSettings = serde_json::from_slice(&data)
        .map_err(|err| fdo::Error::InvalidFileContent(err.to_string()))?;
    settings
        .validate()
        .map_err(fdo::Error::InvalidFileContent)?;
    Ok(Some(settings))
}

pub async fn save_settings(settings: &AquarisSettings) -> fdo::Result<()> {
    util::write_json(CONFIG_DIR, SETTINGS_NAME, settings).await
}

/// Turn the Aquaris off and disconnect, like the original software does when it's closed.
pub async fn shutdown(command_sender: &mpsc::Sender<AquarisCommand>) {
    let (sender, receiver) = oneshot::channel();
    let result = timeout(SHUTDOWN_TIMEOUT, async {
        command_sender
            .send(AquarisCommand::Disconnect(sender))
            .await
            .ok()?;
        receiver.await.ok()
    })
    .await;
    match result {
        Ok(Some(Ok(()))) | Ok(None) => {}
        Ok(Some(Err(err))) => tracing::error!("Failed to disconnect from the Aquaris: `{err}`"),
        Err(_) => tracing::error!("Disconnecting from the Aquaris took too long"),
    }
}

impl AquarisRuntime {
    pub fn new(water_cooling: Arc<AtomicBool>) -> (AquarisRuntimeHandle, Self) {
        let (command_sender, command_receiver) = mpsc::channel(4);
        let (settings_sender, settings_receiver) = watch::channel(load_settings());
        let (state_sender, state_receiver) = watch::channel(AquarisState::Disconnected);

        let handle = AquarisRuntimeHandle {
            command_sender,
            settings_sender,
            state_receiver,
        };
        let runtime = Self {
            command_receiver,
            settings_receiver,
            state_sender,
            link: None,
            reconnect: None,
            water_cooling,
        };
        (handle, runtime)
    }

    pub async fn run(mut self, connection: Connection) {
        let mut suspend_receiver = get_suspend_receiver();
        loop {
            tokio::select! {
                Some(command) = self.command_receiver.recv() => match command {
                    AquarisCommand::Connect(reply) => {
                        reply.send(self.connect(&connection).await).ok();
                    }
                    AquarisCommand::Disconnect(reply) => {
                        reply.send(self.disconnect().await).ok();
                    }
                },
                Ok(()) = self.settings_receiver.changed() => self.apply_settings().await,
                _ = process_suspend(&mut suspend_receiver) => self.wake_up().await,
                _ = wait_for_link_loss(&mut self.link) => self.link_lost().await,
                _ = wait_for_reconnect(&self.reconnect) => self.reconnect(&connection).await,
            }
        }
    }

    async fn connect(&mut self, connection: &Connection) -> fdo::Result<()> {
        if self.link.is_some() {
            return Ok(());
        }
        tracing::info!("Connecting to the Aquaris");
        self.reconnect = None;
        self.state_sender.send_replace(AquarisState::Connecting);

        let result = self.try_connect(connection).await;
        if let Err(err) = &result {
            tracing::error!("Failed to connect to the Aquaris: `{err}`");
            self.state_sender.send_replace(AquarisState::Disconnected);
        }
        result
    }

    /// Connect and apply the settings.
    async fn try_connect(&mut self, connection: &Connection) -> fdo::Result<()> {
        let link = Link::connect(connection).await?;
        let settings = self.settings_receiver.borrow_and_update().clone();
        if let Err(err) = link.apply(&settings).await {
            link.device.disconnect().await.ok();
            return Err(failed("Failed to apply the settings", err));
        }

        tracing::info!("Connected to the Aquaris");
        self.link = Some(link);
        self.set_water_cooling(cools(&settings));
        self.state_sender.send_replace(AquarisState::Connected);
        Ok(())
    }

    async fn disconnect(&mut self) -> fdo::Result<()> {
        self.reconnect = None;
        self.state_sender.send_replace(AquarisState::Disconnected);

        let Some(link) = self.link.take() else {
            return Ok(());
        };
        // Before the pump stops.
        self.set_water_cooling(false);
        tracing::info!("Disconnecting from the Aquaris");
        if let Err(err) = link.write(&protocol::reset_frame()).await {
            tracing::warn!("Failed to reset the Aquaris: `{err}`");
        }
        link.device
            .disconnect()
            .await
            .map_err(|err| failed("Failed to disconnect", err))
    }

    async fn apply_settings(&mut self) {
        let settings = self.settings_receiver.borrow_and_update().clone();
        if let Some(link) = &self.link {
            // Before the pump or the fan stops.
            if !cools(&settings) {
                self.set_water_cooling(false);
            }
            if let Err(err) = link.apply(&settings).await {
                tracing::error!("Failed to apply the Aquaris settings: `{err}`");
                self.link_lost().await;
            } else {
                self.set_water_cooling(cools(&settings));
            }
        }
    }

    async fn link_lost(&mut self) {
        tracing::warn!("Lost the connection to the Aquaris");
        // The pump might not be running anymore.
        self.set_water_cooling(false);
        if let Some(link) = self.link.take() {
            // Don't leave a half-open connection behind.
            link.device.disconnect().await.ok();
        }
        self.state_sender.send_replace(AquarisState::Connecting);
        self.reconnect = Some(Reconnect {
            at: Instant::now() + RECONNECT_DELAY,
            attempts_left: RECONNECT_ATTEMPTS,
        });
    }

    /// The fans may run slower at high temperatures while the Aquaris pumps water.
    fn set_water_cooling(&self, active: bool) {
        if self.water_cooling.swap(active, Ordering::Relaxed) != active {
            if active {
                tracing::info!("Water cooling is active, using the lower minimum fan speeds");
            } else {
                tracing::info!("Water cooling is inactive, using the normal minimum fan speeds");
            }
        }
    }

    async fn reconnect(&mut self, connection: &Connection) {
        let Some(reconnect) = self.reconnect.take() else {
            return;
        };
        tracing::info!("Reconnecting to the Aquaris");
        match self.try_connect(connection).await {
            Ok(()) => {}
            Err(err) if reconnect.attempts_left > 1 => {
                tracing::warn!("Failed to reconnect to the Aquaris: `{err}`");
                self.reconnect = Some(Reconnect {
                    at: Instant::now() + RECONNECT_DELAY,
                    attempts_left: reconnect.attempts_left - 1,
                });
            }
            Err(err) => {
                tracing::error!("Failed to reconnect to the Aquaris, giving up: `{err}`");
                self.state_sender.send_replace(AquarisState::Disconnected);
            }
        }
    }

    async fn wake_up(&mut self) {
        if self.link.is_some() {
            // The Aquaris might have lost its settings during suspend.
            // If the connection was lost, this fails and starts reconnecting.
            self.apply_settings().await;
        } else if let Some(reconnect) = &mut self.reconnect {
            // Reconnect right away instead of waiting for the next attempt.
            reconnect.at = Instant::now();
            reconnect.attempts_left = RECONNECT_ATTEMPTS;
        }
    }
}

async fn wait_for_link_loss(link: &mut Option<Link>) {
    let Some(link) = link else {
        return pending().await;
    };
    while let Some(change) = link.connected_changes.next().await {
        if !change.get().await.unwrap_or(false) {
            return;
        }
    }
}

async fn wait_for_reconnect(reconnect: &Option<Reconnect>) {
    match reconnect {
        Some(reconnect) => sleep_until(reconnect.at).await,
        None => pending().await,
    }
}

fn failed(context: &str, err: zbus::Error) -> fdo::Error {
    fdo::Error::Failed(format!("{context}: {err}"))
}

impl Link {
    async fn connect(connection: &Connection) -> fdo::Result<Self> {
        let objects = Objects::get(connection)
            .await
            .map_err(|err| failed("Failed to access Bluetooth", err))?;
        let device_path = match objects.device(&MODEL_NAMES) {
            Some(path) => path,
            None => discover(connection, &objects).await?,
        };

        let device = DeviceProxy::new(connection, device_path.clone())
            .await
            .map_err(|err| failed("Failed to access the Aquaris", err))?;
        match timeout(CONNECT_TIMEOUT, device.connect()).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) if bluez::is_error(&err, "org.bluez.Error.AlreadyConnected") => {}
            Ok(Err(err)) => return Err(failed("Failed to connect", err)),
            Err(_) => {
                // Cancel the connection attempt.
                device.disconnect().await.ok();
                return Err(fdo::Error::TimedOut(
                    "Connecting to the Aquaris took too long".to_owned(),
                ));
            }
        }

        match find_uart_tx(connection, &device, &device_path).await {
            Ok(uart_tx) => {
                let connected_changes = device.receive_connected_changed().await;
                Ok(Self {
                    device,
                    uart_tx,
                    connected_changes,
                })
            }
            Err(err) => {
                device.disconnect().await.ok();
                Err(err)
            }
        }
    }

    async fn write(&self, frame: &protocol::Frame) -> zbus::Result<()> {
        self.uart_tx
            .write_value(frame, bluez::write_request())
            .await
    }

    async fn apply(&self, settings: &AquarisSettings) -> zbus::Result<()> {
        for frame in protocol::settings_frames(settings) {
            self.write(&frame).await?;
        }
        Ok(())
    }
}

/// Search for the Aquaris.
async fn discover(connection: &Connection, objects: &Objects) -> fdo::Result<OwnedObjectPath> {
    let adapter_path = objects
        .adapter()
        .ok_or_else(|| fdo::Error::NotSupported("No Bluetooth adapter found".to_owned()))?;
    let adapter = AdapterProxy::new(connection, adapter_path)
        .await
        .map_err(|err| failed("Failed to access the Bluetooth adapter", err))?;
    adapter
        .set_discovery_filter(HashMap::from([("Transport", Value::from("le"))]))
        .await
        .map_err(|err| failed("Failed to search for the Aquaris", err))?;
    adapter
        .start_discovery()
        .await
        .map_err(|err| failed("Failed to search for the Aquaris (is Bluetooth on?)", err))?;

    let result = timeout(DISCOVERY_TIMEOUT, async {
        loop {
            sleep(Duration::from_millis(500)).await;
            if let Some(path) = Objects::get(connection).await?.device(&MODEL_NAMES) {
                return Ok(path);
            }
        }
    })
    .await;

    // Connecting while searching is unreliable with some adapters.
    if let Err(err) = adapter.stop_discovery().await {
        tracing::warn!("Failed to stop searching for Bluetooth devices: `{err}`");
    }

    match result {
        Ok(result) => result.map_err(|err| failed("Failed to search for the Aquaris", err)),
        Err(_) => Err(fdo::Error::Failed(
            "Couldn't find the Aquaris. Is it switched on?".to_owned(),
        )),
    }
}

/// Wait until the services of the device are known and find the characteristic for the commands.
async fn find_uart_tx(
    connection: &Connection,
    device: &DeviceProxy<'_>,
    device_path: &OwnedObjectPath,
) -> fdo::Result<GattCharacteristicProxy<'static>> {
    timeout(SERVICES_TIMEOUT, async {
        while !device.services_resolved().await.unwrap_or(false) {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| fdo::Error::TimedOut("The Aquaris didn't report its services".to_owned()))?;

    let path = Objects::get(connection)
        .await
        .map_err(|err| failed("Failed to access Bluetooth", err))?
        .characteristic(device_path, UART_TX_UUID)
        .ok_or_else(|| {
            fdo::Error::NotSupported("The device doesn't support the Aquaris commands".to_owned())
        })?;
    GattCharacteristicProxy::new(connection, path)
        .await
        .map_err(|err| failed("Failed to access the Aquaris", err))
}

#[cfg(test)]
mod tests {
    use tailor_api::PumpVoltage;

    use super::*;

    #[test]
    fn test_cools() {
        let settings = AquarisSettings::default();
        assert!(cools(&settings));
        let pump_off = AquarisSettings {
            pump: None,
            ..settings.clone()
        };
        assert!(!cools(&pump_off));
        let fan_off = AquarisSettings {
            fan_speed: None,
            ..settings.clone()
        };
        assert!(!cools(&fan_off));
        let fan_zero = AquarisSettings {
            fan_speed: Some(0),
            pump: Some(PumpVoltage::V7),
            ..settings
        };
        assert!(!cools(&fan_zero));
    }
}
