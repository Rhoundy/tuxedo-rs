use std::{future::pending, process::Command, sync::Arc, time::Duration};

use tailor_api::{ChargingInfo, CpuProfile, CtgpInfo, PowerInfo, ProfileInfo, TdpInfo};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};
use tuxedo_ioctl::hal::{traits::TdpDevice, IoctlResult};
use tuxedo_sysfs::{charging::ChargingProfile, cpu::CpuController, ctgp::CtgpOffset};

use crate::suspend::{get_suspend_receiver, process_suspend};

/// nvidia-smi doesn't answer if the NVIDIA driver has problems.
const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_secs(5);
/// nvidia-smi in the `PATH`, or where NixOS installs it (the `PATH` of services
/// doesn't contain it there).
const NVIDIA_SMI: [&str; 2] = ["nvidia-smi", "/run/current-system/sw/bin/nvidia-smi"];

/// The power settings of a profile.
/// Settings that are `None` are left unchanged.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PowerProfile {
    tdp: Option<Vec<i32>>,
    cpu: Option<CpuProfile>,
    ctgp_offset: Option<u8>,
    charging_profile: Option<String>,
}

impl PowerProfile {
    pub fn new(profile_info: &ProfileInfo) -> Self {
        Self {
            tdp: profile_info.tdp.clone(),
            cpu: profile_info.cpu.clone(),
            ctgp_offset: profile_info.ctgp_offset,
            charging_profile: profile_info.charging_profile.clone(),
        }
    }
}

#[derive(Clone)]
pub struct PowerRuntimeHandle {
    pub profile_sender: mpsc::Sender<PowerProfile>,
    pub info_sender: mpsc::Sender<oneshot::Sender<PowerInfo>>,
    /// Apply the settings of the current profile again.
    pub reapply_sender: mpsc::Sender<()>,
}

pub struct PowerRuntime {
    profile_receiver: mpsc::Receiver<PowerProfile>,
    info_receiver: mpsc::Receiver<oneshot::Sender<PowerInfo>>,
    reapply_receiver: mpsc::Receiver<()>,
    suspend_receiver: broadcast::Receiver<bool>,
    profile: PowerProfile,
    tdp: Option<Arc<dyn TdpDevice>>,
    cpu: Option<CpuController>,
    ctgp: Option<CtgpOffset>,
    /// Highest cTGP offset supported by the GPU, `None` if it's not known yet.
    max_ctgp_offset: Option<u8>,
    /// nvidia-smi call that didn't answer in time. It's kept, so that only one runs at a time
    /// and its answer isn't lost.
    max_ctgp_read: Option<JoinHandle<Option<u8>>>,
    charging: Option<ChargingProfile>,
}

impl PowerRuntime {
    pub async fn new(
        tdp: Option<Arc<dyn TdpDevice>>,
        profile: PowerProfile,
    ) -> (PowerRuntimeHandle, PowerRuntime) {
        let (profile_sender, profile_receiver) = mpsc::channel(1);
        let (info_sender, info_receiver) = mpsc::channel(1);
        let (reapply_sender, reapply_receiver) = mpsc::channel(1);

        (
            PowerRuntimeHandle {
                profile_sender,
                info_sender,
                reapply_sender,
            },
            PowerRuntime {
                profile_receiver,
                info_receiver,
                reapply_receiver,
                suspend_receiver: get_suspend_receiver(),
                profile,
                tdp,
                cpu: log_error("CPU settings", CpuController::new().await).flatten(),
                ctgp: log_error("cTGP offset", CtgpOffset::new().await).flatten(),
                max_ctgp_offset: None,
                max_ctgp_read: None,
                charging: log_error("charging profile", ChargingProfile::new().await).flatten(),
            },
        )
    }

    #[tracing::instrument(skip(self))]
    pub async fn run(mut self) {
        self.apply_profile().await;

        loop {
            tokio::select! {
                // Apply a new profile before reporting the current settings.
                biased;
                profile = self.profile_receiver.recv() => {
                    if let Some(profile) = profile {
                        self.profile = profile;
                        self.apply_profile().await;
                    } else {
                        break;
                    }
                }
                Some(()) = self.reapply_receiver.recv() => self.apply_profile().await,
                info_sender = self.info_receiver.recv() => {
                    if let Some(info_sender) = info_sender {
                        // An error only means that nobody is interested anymore.
                        info_sender.send(self.get_info().await).ok();
                    } else {
                        break;
                    }
                }
                // The firmware might have reset the settings during suspend.
                _ = process_suspend(&mut self.suspend_receiver) => self.apply_profile().await,
                // nvidia-smi answered late, the cTGP offset wasn't set without its answer.
                max = finish_read(&mut self.max_ctgp_read) => {
                    self.max_ctgp_read = None;
                    self.max_ctgp_offset = max;
                    if let Some(offset) = self.profile.ctgp_offset.filter(|offset| *offset > 0) {
                        self.set_ctgp_offset(offset).await;
                    }
                }
            }
        }
        tracing::warn!("Stopping power runtime, the channel sender has probably dropped");
    }

    /// Apply as many settings as possible, errors are only logged.
    async fn apply_profile(&mut self) {
        let PowerProfile {
            tdp,
            cpu,
            ctgp_offset,
            charging_profile,
        } = self.profile.clone();

        if let Some(tdp) = tdp {
            match &self.tdp {
                Some(device) => {
                    log_error("TDP", set_tdp(device.as_ref(), &tdp));
                }
                None => tracing::warn!("The TDP can't be changed on this device"),
            }
        }

        if let Some(cpu) = cpu {
            match &self.cpu {
                Some(controller) => set_cpu_profile(controller, &cpu).await,
                None => tracing::warn!("The CPU settings can't be changed on this device"),
            }
        }

        if let Some(offset) = ctgp_offset {
            self.set_ctgp_offset(offset).await;
        }

        if let Some(profile) = charging_profile {
            self.set_charging_profile(profile).await;
        }
    }

    async fn set_ctgp_offset(&mut self, offset: u8) {
        // The driver accepts any value, so check the limit here.
        // No offset is always fine, don't wake up the GPU in this case.
        let max = if offset == 0 || self.ctgp.is_none() {
            Some(0)
        } else {
            self.get_max_ctgp_offset().await
        };

        let Some(ctgp) = &mut self.ctgp else {
            tracing::warn!("The cTGP offset can't be changed on this device");
            return;
        };
        let Some(max) = max else {
            tracing::error!("Not changing the cTGP offset, the power limit of the GPU is unknown");
            return;
        };
        if offset > max {
            tracing::warn!("A cTGP offset of {offset} W is too high. Falling back to {max} W");
        }

        let offset = offset.min(max);
        if !matches!(ctgp.get_offset().await, Ok(current) if current == offset) {
            log_error("cTGP offset", ctgp.set_offset(offset).await);
        }
    }

    async fn set_charging_profile(&mut self, profile: String) {
        let Some(charging) = &mut self.charging else {
            tracing::warn!("The charging profile can't be changed on this device");
            return;
        };
        if !charging.available_charging_profiles.contains(&profile) {
            tracing::error!(
                "The charging profile `{profile}` isn't supported, available: {:?}",
                charging.available_charging_profiles
            );
            return;
        }

        if !matches!(charging.get_charging_profile().await, Ok(current) if current == profile) {
            log_error(
                "charging profile",
                charging.set_charging_profile(profile).await,
            );
        }
    }

    async fn get_max_ctgp_offset(&mut self) -> Option<u8> {
        if self.max_ctgp_offset.is_none() {
            // This can take a while if the GPU is suspended, and nvidia-smi might not
            // answer at all if the driver has problems.
            let read = self
                .max_ctgp_read
                .get_or_insert_with(|| tokio::task::spawn_blocking(read_max_ctgp_offset));
            match tokio::time::timeout(NVIDIA_SMI_TIMEOUT, read).await {
                Ok(max) => {
                    self.max_ctgp_read = None;
                    self.max_ctgp_offset = max.ok().flatten();
                }
                Err(_) => tracing::warn!("nvidia-smi didn't answer in time"),
            }
        }
        self.max_ctgp_offset
    }

    async fn get_info(&mut self) -> PowerInfo {
        let tdp = self
            .tdp
            .as_ref()
            .and_then(|device| log_error("TDP", get_tdp_info(device.as_ref())))
            .unwrap_or_default();

        let cpu = match &self.cpu {
            Some(cpu) => log_error("CPU settings", cpu.get_info().await),
            None => None,
        };

        let ctgp = match &mut self.ctgp {
            Some(ctgp) => log_error("cTGP offset", ctgp.get_offset().await),
            None => None,
        };
        let ctgp = match ctgp {
            Some(current) => Some(CtgpInfo {
                current,
                max: self.get_max_ctgp_offset().await,
            }),
            None => None,
        };

        let charging = match &mut self.charging {
            Some(charging) => log_error("charging profile", charging.get_charging_profile().await)
                .map(|current| ChargingInfo {
                    current,
                    available: charging.available_charging_profiles.clone(),
                }),
            None => None,
        };

        PowerInfo {
            tdp,
            cpu,
            ctgp,
            charging,
        }
    }
}

fn log_error<T, E: std::fmt::Display>(name: &str, result: Result<T, E>) -> Option<T> {
    result
        .map_err(|err| tracing::error!("Failed to access the {name}: `{err}`"))
        .ok()
}

fn get_tdp_info(device: &dyn TdpDevice) -> IoctlResult<Vec<TdpInfo>> {
    device
        .get_tdp_descriptors()?
        .into_iter()
        .enumerate()
        .map(|(idx, name)| {
            let idx = idx as u8;
            Ok(TdpInfo {
                name,
                current: device.get_tdp(idx)?,
                min: device.get_tdp_min(idx)?,
                max: device.get_tdp_max(idx)?,
            })
        })
        .collect()
}

fn set_tdp(device: &dyn TdpDevice, values: &[i32]) -> IoctlResult<()> {
    let limits = get_tdp_info(device)?;
    if values.len() != limits.len() {
        tracing::warn!(
            "The profile has {} TDP values, but the device has {}",
            values.len(),
            limits.len()
        );
    }

    for (idx, (value, limit)) in values.iter().zip(limits).enumerate() {
        // The driver silently ignores values that are out of range.
        let new_value = (*value).min(limit.max).max(limit.min);
        if new_value != *value {
            tracing::warn!(
                "A TDP of {value} W isn't supported for {}. Falling back to {new_value} W",
                limit.name
            );
        }
        if new_value != limit.current {
            device.set_tdp(idx as u8, new_value)?;
        }
    }
    Ok(())
}

async fn set_cpu_profile(cpu: &CpuController, profile: &CpuProfile) {
    // The order is important, see the documentation of the methods.
    if let Some(boost) = profile.boost {
        match cpu.get_boost().await {
            Ok(Some(current)) if current == boost => {}
            Ok(Some(_)) => {
                log_error("CPU boost", cpu.set_boost(boost).await);
            }
            Ok(None) => tracing::warn!("The CPU boost can't be changed on this device"),
            Err(err) => tracing::error!("Failed to access the CPU boost: `{err}`"),
        }
    }
    if let Some(governor) = &profile.governor {
        log_error("CPU governor", cpu.set_governor(governor).await);
    }
    if let Some(preference) = &profile.energy_performance_preference {
        log_error(
            "energy performance preference",
            cpu.set_energy_performance_preference(preference).await,
        );
    }
    log_error(
        "CPU frequency range",
        cpu.set_frequency_range(profile.min_frequency, profile.max_frequency)
            .await,
    );
}

/// The limit is only available through the NVIDIA driver.
/// Wait for the nvidia-smi call that didn't answer in time, or forever if there is none.
async fn finish_read(read: &mut Option<JoinHandle<Option<u8>>>) -> Option<u8> {
    match read {
        Some(read) => read.await.ok().flatten(),
        None => pending().await,
    }
}

fn read_max_ctgp_offset() -> Option<u8> {
    let output = NVIDIA_SMI.iter().find_map(|program| {
        let output = Command::new(program)
            .args([
                "--query-gpu=power.default_limit,power.max_limit",
                "--format=csv,noheader,nounits",
            ])
            .output();
        match output {
            Ok(output) => Some(output),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => {
                tracing::warn!("Failed to run nvidia-smi: `{err}`");
                None
            }
        }
    });
    let Some(output) = output else {
        tracing::warn!("Failed to run nvidia-smi");
        return None;
    };
    let max = parse_max_ctgp_offset(&String::from_utf8_lossy(&output.stdout));
    if max.is_none() {
        tracing::warn!("nvidia-smi didn't report the power limit of the GPU");
    }
    max
}

/// Parse the default and the maximum power limit, for example `80.00, 175.00`.
fn parse_max_ctgp_offset(output: &str) -> Option<u8> {
    let (default, max) = output.lines().next()?.split_once(',')?;
    let default: f32 = default.trim().parse().ok()?;
    let max: f32 = max.trim().parse().ok()?;
    let offset = max - default;
    // Casting a float limits the value to the range of the integer.
    (offset.is_finite() && offset >= 0.0).then_some(offset as u8)
}

#[cfg(test)]
mod test {
    use std::sync::Mutex;

    use super::*;

    /// Device with the limits of a Stellaris 16 Gen7.
    #[derive(Debug)]
    struct TestDevice(Mutex<Vec<i32>>);

    impl TdpDevice for TestDevice {
        fn get_number_tdps(&self) -> IoctlResult<u8> {
            Ok(3)
        }

        fn get_tdp_descriptors(&self) -> IoctlResult<Vec<String>> {
            Ok(["pl1", "pl2", "pl4"].map(str::to_owned).to_vec())
        }

        fn get_tdp_min(&self, _tdp_index: u8) -> IoctlResult<i32> {
            Ok(25)
        }

        fn get_tdp_max(&self, tdp_index: u8) -> IoctlResult<i32> {
            Ok([162, 162, 195][usize::from(tdp_index)])
        }

        fn set_tdp(&self, tdp_index: u8, tdp_value: i32) -> IoctlResult<()> {
            self.0.lock().unwrap()[usize::from(tdp_index)] = tdp_value;
            Ok(())
        }

        fn get_tdp(&self, tdp_index: u8) -> IoctlResult<i32> {
            Ok(self.0.lock().unwrap()[usize::from(tdp_index)])
        }
    }

    #[test]
    fn test_set_tdp() {
        let device = TestDevice(Mutex::new(vec![25, 35, 45]));
        let values = || device.0.lock().unwrap().clone();

        set_tdp(&device, &[60, 75, 100]).unwrap();
        assert_eq!(values(), [60, 75, 100]);

        // Limit the values to the supported range.
        set_tdp(&device, &[-1, 1000, 1000]).unwrap();
        assert_eq!(values(), [25, 162, 195]);

        // Ignore a wrong number of values.
        set_tdp(&device, &[30]).unwrap();
        assert_eq!(values(), [30, 162, 195]);
        set_tdp(&device, &[40, 50, 60, 70]).unwrap();
        assert_eq!(values(), [40, 50, 60]);
    }

    #[test]
    fn test_parse_max_ctgp_offset() {
        assert_eq!(parse_max_ctgp_offset("80.00, 175.00\n"), Some(95));
        assert_eq!(parse_max_ctgp_offset("80.00, 80.00\n"), Some(0));
        assert_eq!(parse_max_ctgp_offset("[N/A], [N/A]\n"), None);
        assert_eq!(parse_max_ctgp_offset("175.00, 80.00\n"), None);
        assert_eq!(parse_max_ctgp_offset(""), None);
    }
}
