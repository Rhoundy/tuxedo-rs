use std::time::Duration;

use futures_lite::StreamExt;
use tokio::sync::mpsc;
use zbus::{fdo, proxy, proxy::CacheProperties, Connection};

use crate::{dbus::ProfileInterface, power::PowerRuntimeHandle, profiles::Profile, DBUS_PATH};

#[proxy(
    interface = "org.freedesktop.UPower",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower"
)]
trait UPower {
    #[zbus(property)]
    fn on_battery(&self) -> zbus::Result<bool>;
}

#[proxy(
    interface = "com.redhat.tuned.control",
    default_service = "com.redhat.tuned",
    default_path = "/Tuned"
)]
trait Tuned {
    /// Sent after a profile was applied.
    #[zbus(signal, name = "profile_changed")]
    fn profile_changed(&self, profile: &str, success: bool, error: &str) -> zbus::Result<()>;
}

/// Activates the configured profile if the power source changes.
pub struct PowerSourceRuntime {
    connection: Connection,
    power_handle: PowerRuntimeHandle,
    /// Notifies about changes of the configured profiles.
    update_receiver: mpsc::Receiver<()>,
    /// The last known power source, kept when reconnecting after an error.
    on_battery: Option<bool>,
}

impl PowerSourceRuntime {
    pub fn new(
        connection: Connection,
        power_handle: PowerRuntimeHandle,
        update_receiver: mpsc::Receiver<()>,
    ) -> Self {
        Self {
            connection,
            power_handle,
            update_receiver,
            on_battery: None,
        }
    }

    pub async fn run(mut self) {
        // Don't try to reconnect anymore after 3 attempts
        for _ in 0..3 {
            tracing::info!("Setting up power source service");
            if let Err(err) = self.try_run().await {
                tracing::error!("Failed to watch the power source: `{err}`");
                // Reconnect after 10s
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
        tracing::warn!("Stopping power source service after 3 errors");
    }

    async fn try_run(&mut self) -> Result<(), zbus::Error> {
        let upower = UPowerProxy::new(&self.connection).await?;
        let mut power_source_changes = upower.receive_on_battery_changed().await;

        // TuneD isn't started by this and doesn't have to be available.
        let tuned = TunedProxy::builder(&self.connection)
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let mut tuned_changes = tuned.receive_profile_changed().await?;

        // Keep a manually selected profile until the power source really changes,
        // also when reconnecting after an error.
        let on_battery = upower.on_battery().await?;
        self.power_source_changed(on_battery).await;

        loop {
            tokio::select! {
                Some(change) = power_source_changes.next() => {
                    let on_battery = change.get().await?;
                    self.power_source_changed(on_battery).await;
                }
                Some(()) = self.update_receiver.recv() => {
                    if let Some(on_battery) = self.on_battery {
                        self.activate_profile(on_battery).await;
                    }
                }
                Some(_) = tuned_changes.next() => {
                    // TuneD changes some CPU settings as well, for example if the power source
                    // changes. Make sure that the settings of the active profile are used.
                    tracing::debug!("TuneD changed its profile, applying the power settings again");
                    self.power_handle.reapply_sender.send(()).await.ok();
                }
                else => return Err(zbus::Error::Failure("Connection closed".to_owned())),
            }
        }
    }

    async fn power_source_changed(&mut self, on_battery: bool) {
        if self.on_battery != Some(on_battery) {
            self.on_battery = Some(on_battery);
            self.activate_profile(on_battery).await;
        }
    }

    async fn activate_profile(&self, on_battery: bool) {
        if let Err(err) = self.try_activate_profile(on_battery).await {
            tracing::error!("Failed to activate the profile for the power source: `{err}`");
        }
    }

    async fn try_activate_profile(&self, on_battery: bool) -> fdo::Result<()> {
        let auto_profiles = Profile::get_auto_profiles()?;
        let profile = if on_battery {
            auto_profiles.battery
        } else {
            auto_profiles.ac
        };

        let Some(profile) = profile else {
            return Ok(());
        };
        if Profile::get_active_profile_name().await? == profile {
            return Ok(());
        }

        let power_source = if on_battery { "battery" } else { "AC" };
        tracing::info!("Running on {power_source}, activating profile `{profile}`");
        Profile::set_active_profile_name(&profile).await?;
        let interface = self
            .connection
            .object_server()
            .interface::<_, ProfileInterface>(DBUS_PATH)
            .await?;
        let mut interface = interface.get_mut().await;
        interface.reload().await
    }
}
