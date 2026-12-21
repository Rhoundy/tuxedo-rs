use std::sync::Arc;

use tailor_api::{FanInfo, FanProfilePoint, ProfileInfo};
use tuxedo_ioctl::hal::traits::HardwareDevice;
use zbus::{fdo, interface};

use crate::{
    fancontrol::FanRuntimeHandle,
    profiles::{Profile, FAN_DIR, PROFILE_DIR},
    util,
};

pub struct FanInterface {
    pub handles: Vec<FanRuntimeHandle>,
    pub device: Option<Arc<dyn HardwareDevice>>,
}

#[interface(name = "com.tux.Tailor.Fan")]
impl FanInterface {
    async fn add_profile(&self, name: &str, value: &str) -> fdo::Result<()> {
        // Verify correctness of the file.
        serde_json::from_str::<Vec<FanProfilePoint>>(value)
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        util::write_file(FAN_DIR, name, value.as_bytes()).await?;

        // Reload if the fan profile is part of the active global profile
        let info = Profile::get_active_profile_info()?;
        if info.fans.iter().any(|info| info == name) {
            let info = Profile::load();
            for (idx, handle) in self.handles.iter().enumerate() {
                handle
                    .profile_sender
                    .send(info.fans.get(idx).cloned().unwrap_or_default())
                    .await
                    .unwrap();
            }
        }
        Ok(())
    }

    async fn get_profile(&self, name: &str) -> fdo::Result<String> {
        util::read_file(FAN_DIR, name).await
    }

    async fn list_profiles(&self) -> fdo::Result<Vec<String>> {
        util::get_profiles(FAN_DIR).await
    }

    async fn remove_profile(&self, name: &str) -> fdo::Result<()> {
        util::remove_file(FAN_DIR, name).await
    }

    async fn rename_profile(&self, from: &str, to: &str) -> fdo::Result<Vec<String>> {
        if self.list_profiles().await?.contains(&to.to_string()) {
            Err(fdo::Error::InvalidArgs(format!(
                "File `{to}` already exists"
            )))
        } else {
            let profiles = util::get_profiles(PROFILE_DIR).await?;

            for profile in profiles {
                let mut data =
                    if let Ok(data) = util::read_json::<ProfileInfo>(PROFILE_DIR, &profile).await {
                        data
                    } else {
                        continue;
                    };
                let mut changed = false;

                for fan in &mut data.fans {
                    if fan == from {
                        to.clone_into(fan);
                        changed = true;
                    }
                }

                if changed {
                    util::write_json(PROFILE_DIR, &profile, &data).await?;
                }
            }

            util::move_file(FAN_DIR, from, to).await?;

            self.list_profiles().await
        }
    }

    /// Read the current speed and temperature of all fans.
    async fn get_fan_info(&self) -> fdo::Result<String> {
        let info: Vec<FanInfo> = match &self.device {
            Some(device) => (0..self.handles.len() as u8)
                .map(|fan| FanInfo {
                    speed: device.get_fan_speed_percent(fan).ok(),
                    temperature: device.get_fan_temperature(fan).ok(),
                })
                .collect(),
            None => Vec::new(),
        };
        serde_json::to_string(&info).map_err(|err| fdo::Error::Failed(err.to_string()))
    }

    async fn override_speed(&mut self, fan_idx: u8, speed: u8) -> fdo::Result<()> {
        if let Some(handle) = self.handles.get(fan_idx as usize) {
            handle
                .fan_speed_sender
                .send(speed)
                .await
                .map_err(|err| fdo::Error::Failed(format!("Internal error: `{err}`")))
        } else {
            Err(fdo::Error::InvalidArgs(
                "No fan found at requested index".to_owned(),
            ))
        }
    }
}
