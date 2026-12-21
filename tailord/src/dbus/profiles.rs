use tailor_api::{AutoProfiles, ColorProfile, LedDeviceInfo, ProfileInfo};
use tokio::sync::mpsc;
use zbus::{fdo, interface};

use crate::{
    fancontrol::FanRuntimeHandle,
    led::LedRuntimeHandle,
    performance::PerformanceProfileRuntimeHandle,
    power::PowerRuntimeHandle,
    profiles::{Profile, PROFILE_DIR},
    util,
};

pub struct ProfileInterface {
    pub fan_handles: Vec<FanRuntimeHandle>,
    pub led_handles: Vec<LedRuntimeHandle>,
    pub performance_profile_handle: Option<PerformanceProfileRuntimeHandle>,
    pub power_handle: PowerRuntimeHandle,
    pub auto_profiles_sender: mpsc::Sender<()>,
}

/// Settings that older clients don't know. They are kept if a client doesn't send them.
const POWER_SETTINGS: [&str; 4] = ["tdp", "cpu", "ctgp_offset", "charging_profile"];

impl ProfileInterface {
    /// Replace or remove a profile that is activated automatically.
    async fn replace_auto_profile(&self, from: &str, to: Option<&str>) -> fdo::Result<()> {
        let mut auto_profiles = Profile::get_auto_profiles()?;
        if auto_profiles.replace(from, to) {
            Profile::set_auto_profiles(&auto_profiles).await?;
        }
        Ok(())
    }
}

#[interface(name = "com.tux.Tailor.Profiles")]
impl ProfileInterface {
    async fn add_profile(&self, name: &str, value: &str) -> fdo::Result<()> {
        let mut profile: serde_json::Value =
            serde_json::from_str(value).map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;

        // Older clients don't know the power settings and would remove them.
        if let (Some(new), Ok(stored)) = (
            profile.as_object_mut(),
            util::read_json::<serde_json::Value>(PROFILE_DIR, name).await,
        ) {
            for key in POWER_SETTINGS {
                if let (false, Some(value)) = (new.contains_key(key), stored.get(key)) {
                    new.insert(key.to_owned(), value.clone());
                }
            }
        }

        // Verify correctness of the file.
        serde_json::from_value::<ProfileInfo>(profile.clone())
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;

        util::write_json(PROFILE_DIR, name, &profile).await
    }

    async fn get_profile(&self, name: &str) -> fdo::Result<String> {
        util::read_file(PROFILE_DIR, name).await
    }

    async fn list_profiles(&self) -> fdo::Result<Vec<String>> {
        util::get_profiles(PROFILE_DIR).await
    }

    async fn remove_profile(&self, name: &str) -> fdo::Result<()> {
        util::remove_file(PROFILE_DIR, name).await?;
        // The profile is removed already, so don't fail because of the automatic profiles.
        if let Err(err) = self.replace_auto_profile(name, None).await {
            tracing::warn!("Failed to update the automatic profiles: `{err}`");
        }
        Ok(())
    }

    async fn rename_profile(&mut self, from: &str, to: &str) -> fdo::Result<Vec<String>> {
        if self.list_profiles().await?.contains(&to.to_string()) {
            Err(fdo::Error::InvalidArgs(format!(
                "File `{to}` already exists"
            )))
        } else {
            util::move_file(PROFILE_DIR, from, to).await?;
            // The profile is renamed already, so continue even if this fails.
            if let Err(err) = self.replace_auto_profile(from, Some(to)).await {
                tracing::warn!("Failed to update the automatic profiles: `{err}`");
            }

            if self.get_active_profile_name().await? == from {
                self.set_active_profile_name(to).await?;
                self.reload().await?;
            }

            self.list_profiles().await
        }
    }

    async fn set_active_profile_name(&self, name: &str) -> fdo::Result<()> {
        Profile::set_active_profile_name(name).await
    }

    async fn get_active_profile_name(&self) -> fdo::Result<String> {
        Profile::get_active_profile_name().await
    }

    /// Read the profiles that are activated automatically if the power source changes.
    async fn get_auto_profiles(&self) -> fdo::Result<String> {
        serde_json::to_string(&Profile::get_auto_profiles()?)
            .map_err(|err| fdo::Error::Failed(err.to_string()))
    }

    /// Set the profiles that are activated automatically if the power source changes.
    /// The profile for the current power source is activated immediately.
    async fn set_auto_profiles(&self, value: &str) -> fdo::Result<()> {
        let auto_profiles: AutoProfiles =
            serde_json::from_str(value).map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;

        let available_profiles = self.list_profiles().await?;
        for profile in [&auto_profiles.ac, &auto_profiles.battery]
            .into_iter()
            .flatten()
        {
            if !available_profiles.contains(profile) {
                return Err(fdo::Error::FileNotFound(format!(
                    "Couldn't find profile `{profile}`"
                )));
            }
        }

        Profile::set_auto_profiles(&auto_profiles).await?;
        // If the channel is full, there's already a pending update.
        self.auto_profiles_sender.try_send(()).ok();
        Ok(())
    }

    async fn get_number_of_fans(&self) -> fdo::Result<u8> {
        Ok(self.fan_handles.len() as u8)
    }

    async fn get_led_devices(&self) -> fdo::Result<String> {
        let devices: Vec<LedDeviceInfo> = self
            .led_handles
            .iter()
            .map(|handle| handle.info.clone())
            .collect();
        Ok(serde_json::to_string(&devices).unwrap())
    }

    pub async fn reload(&mut self) -> fdo::Result<()> {
        let Profile {
            fans,
            leds,
            performance_profile,
            power,
        } = Profile::load();

        for (idx, fan_handle) in self.fan_handles.iter().enumerate() {
            let profile = fans.get(idx).cloned().unwrap_or_default();
            fan_handle
                .profile_sender
                .send(profile)
                .await
                .map_err(|err| fdo::Error::Failed(err.to_string()))?;
        }

        for led_handle in &self.led_handles {
            let profile = match leds.get(&led_handle.info).cloned() {
                Some(color_profile) => color_profile,
                None => ColorProfile::default(led_handle.info.mode),
            };
            led_handle
                .profile_sender
                .send(profile)
                .await
                .map_err(|err| fdo::Error::Failed(err.to_string()))?;
        }

        if let Some(perf_handle) = self.performance_profile_handle.as_mut() {
            if let Some(performance_profile) = performance_profile {
                perf_handle
                    .profile_sender
                    .send(performance_profile.to_string())
                    .await
                    .map_err(|err| fdo::Error::Failed(err.to_string()))?;
                perf_handle.set_active_performance_profile(&performance_profile.to_string());
            }
        }

        self.power_handle
            .profile_sender
            .send(power)
            .await
            .map_err(|err| fdo::Error::Failed(err.to_string()))?;

        Ok(())
    }
}
