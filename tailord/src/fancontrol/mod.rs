use std::{
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use tokio::sync::{broadcast, mpsc};
use tuxedo_ioctl::hal::{traits::HardwareDevice, IoctlError};

use crate::suspend::get_suspend_receiver;

use self::{buffer::TemperatureBuffer, profile::FanProfile};

mod buffer;
pub mod profile;
mod runtime;

/// Send the fan speed again after this time, even if it didn't change.
/// Some firmware changes the fan speed on its own after a while.
const FAN_SPEED_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

/// After this many failed temperature readings in a row,
/// the last known temperature isn't trusted anymore.
const MAX_TEMP_READ_FAILURES: u8 = 5;

/// Used if no temperature is known.
/// This is higher than any profile point, so the fans run at full speed.
const FALLBACK_TEMP: u8 = u8::MAX;

/// Shared temperature of a fan that can't be read.
const UNKNOWN_TEMP: u8 = 0;

#[derive(Clone)]
pub struct FanRuntimeHandle {
    pub fan_speed_sender: mpsc::Sender<u8>,
    pub profile_sender: mpsc::Sender<FanProfile>,
}

#[derive(Debug)]
pub struct FanRuntimeData {
    fan_idx: u8,
    /// Stores the temperature history.
    temp_history: TemperatureBuffer,
    /// Number of failed temperature readings in a row.
    temp_read_failures: u8,
    /// Percentage of the current fan speed.
    /// This is used to avoid unnecessary updates.
    fan_speed: u8,
    /// Time of the last fan speed update.
    /// `None` forces an update on the next iteration.
    last_update: Option<Instant>,
    /// Target speeds of all fans, shared between the fan runtimes.
    /// Every fan runs at the highest of them.
    fan_targets: Arc<[AtomicU8]>,
    /// Latest temperatures of all fans, shared between the fan runtimes.
    /// A fan whose sensor can't be read uses the others, for example if the GPU sleeps.
    fan_temps: Arc<[AtomicU8]>,
    /// Set while a water cooler (Aquaris) is connected and pumping.
    /// The fans may run slower at high temperatures then.
    water_cooling: Arc<AtomicBool>,
    /// Device i/o interface.
    io: Arc<dyn HardwareDevice>,
    /// The configuration.
    profile: FanProfile,
    suspend_receiver: broadcast::Receiver<bool>,
}

pub struct FanRuntime {
    profile_receiver: mpsc::Receiver<FanProfile>,
    fan_speed_receiver: mpsc::Receiver<u8>,
    data: FanRuntimeData,
}

impl FanRuntime {
    // initialize global instance at startup
    pub fn new(
        fan_idx: u8,
        io: Arc<dyn HardwareDevice>,
        profile: FanProfile,
        fan_targets: Arc<[AtomicU8]>,
        fan_temps: Arc<[AtomicU8]>,
        water_cooling: Arc<AtomicBool>,
    ) -> (FanRuntimeHandle, FanRuntime) {
        let fan_speed = io.get_fan_speed_percent(fan_idx).unwrap();
        let temp = io.get_fan_temperature(fan_idx).unwrap_or_else(|err| {
            tracing::error!("Failed reading the current temperature: `{err}`");
            FALLBACK_TEMP
        });
        let temp_history = TemperatureBuffer::new(temp);

        let (profile_sender, profile_receiver) = mpsc::channel(1);
        let (fan_speed_sender, fan_speed_receiver) = mpsc::channel(1);
        let suspend_receiver = get_suspend_receiver();

        (
            FanRuntimeHandle {
                fan_speed_sender,
                profile_sender,
            },
            FanRuntime {
                data: FanRuntimeData {
                    temp_history,
                    temp_read_failures: 0,
                    fan_speed,
                    last_update: None,
                    fan_targets,
                    fan_temps,
                    water_cooling,
                    io,
                    profile,
                    fan_idx,
                    suspend_receiver,
                },
                profile_receiver,
                fan_speed_receiver,
            },
        )
    }

    pub async fn run(mut self) {
        loop {
            tokio::select! {
                new_config = self.profile_receiver.recv() => {
                    if let Some(config) = new_config {
                        self.data.profile = config;
                    } else {
                        break;
                    }
                },
                // Override the fan speed for 1s
                override_speed = self.fan_speed_receiver.recv() => {
                    if let Some(mut speed) = override_speed {
                        loop {
                            if let Err(err) = self.data.io.set_fan_speed_percent(self.data.fan_idx, speed) {
                                tracing::error!("Failed to update fan speed: `{}`", err.to_string());
                                break;
                            }
                            tokio::select! {
                                override_speed = self.fan_speed_receiver.recv() => {
                                    if let Some(new_speed) = override_speed {
                                        speed = new_speed
                                    }
                                }
                                _ = tokio::time::sleep(Duration::from_millis(1000)) => break,
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ = self.data.fan_control_loop() => {},
            }
        }
        tracing::error!(
            "Fan {}: Shutting down runtime due to an internal error (handle dropped)",
            self.data.fan_idx
        );
        // Set fans to automatic mode again
        self.data.io.set_fans_auto().ok();
    }
}

impl FanRuntimeData {
    #[tracing::instrument(level = "trace", skip(self))]
    /// Adds entries to history ring buffer.
    fn update_temp(&mut self) -> u8 {
        let shared_temp = &self.fan_temps[usize::from(self.fan_idx)];
        match self.io.get_fan_temperature(self.fan_idx) {
            Ok(temp) => {
                if self.temp_read_failures >= MAX_TEMP_READ_FAILURES {
                    tracing::info!("Fan {}: The temperature can be read again", self.fan_idx);
                }
                self.temp_read_failures = 0;
                self.temp_history.update(temp);
                shared_temp.store(temp, Ordering::Relaxed);
                temp
            }
            Err(err) => {
                self.temp_read_failures = self.temp_read_failures.saturating_add(1);
                if self.temp_read_failures == 1 {
                    tracing::error!("Failed reading the current temperature: `{err}`");
                }
                if self.temp_read_failures < MAX_TEMP_READ_FAILURES {
                    return self.temp_history.get_latest();
                }

                // A sensor without a value (like the one of a sleeping GPU) uses the hottest
                // sensor of the other fans. Run at full speed if reading failed, or if no
                // temperature is known at all.
                shared_temp.store(UNKNOWN_TEMP, Ordering::Relaxed);
                let other_temp = if matches!(err, IoctlError::DevNotAvailable) {
                    self.fan_temps
                        .iter()
                        .map(|temp| temp.load(Ordering::Relaxed))
                        .filter(|temp| *temp != UNKNOWN_TEMP)
                        .max()
                } else {
                    None
                };
                if self.temp_read_failures == MAX_TEMP_READ_FAILURES {
                    match other_temp {
                        Some(_) => tracing::warn!(
                            "Fan {}: The sensor has no value, using the temperature of the other fans",
                            self.fan_idx
                        ),
                        None => tracing::error!(
                            "Fan {}: No temperature is known, running at full speed",
                            self.fan_idx
                        ),
                    }
                }
                other_temp.unwrap_or(FALLBACK_TEMP)
            }
        }
    }

    #[tracing::instrument(level = "trace", skip(self))]
    fn set_speed(&mut self, new_speed: u8) {
        let refresh_due = self
            .last_update
            .map_or(true, |time| time.elapsed() >= FAN_SPEED_REFRESH_INTERVAL);

        if self.fan_speed != new_speed || refresh_due {
            self.fan_speed = new_speed;
            self.last_update = Some(Instant::now());
            if let Err(err) = self.io.set_fan_speed_percent(self.fan_idx, new_speed) {
                tracing::error!("Failed setting new fan speed: `{err}`");
            }
        }
    }
}

#[cfg(test)]
mod test {
    use std::{io, sync::atomic::Ordering};

    use tuxedo_ioctl::hal::IoctlResult;

    use super::*;

    /// Device with a configurable temperature. 0 is a failed reading,
    /// 1 a sensor without a value (like the one of a sleeping GPU).
    #[derive(Debug)]
    struct TestDevice {
        temp: AtomicU8,
    }

    impl HardwareDevice for TestDevice {
        fn get_fan_temperature(&self, _fan: u8) -> IoctlResult<u8> {
            match self.temp.load(Ordering::Relaxed) {
                0 => Err(io::Error::from(io::ErrorKind::NotFound).into()),
                1 => Err(IoctlError::DevNotAvailable),
                temp => Ok(temp),
            }
        }

        fn get_fan_speed_percent(&self, _fan: u8) -> IoctlResult<u8> {
            Ok(0)
        }

        fn device_interface_id_str(&self) -> IoctlResult<String> {
            unimplemented!()
        }

        fn device_model_id_str(&self) -> IoctlResult<String> {
            unimplemented!()
        }

        fn set_enable_mode_set(&self, _enabled: bool) -> IoctlResult<()> {
            unimplemented!()
        }

        fn get_number_fans(&self) -> u8 {
            unimplemented!()
        }

        fn set_fans_auto(&self) -> IoctlResult<()> {
            unimplemented!()
        }

        fn set_fan_speed_percent(&self, _fan: u8, _fan_speed_percent: u8) -> IoctlResult<()> {
            unimplemented!()
        }

        fn get_fans_min_speed(&self) -> IoctlResult<u8> {
            unimplemented!()
        }

        fn get_fans_off_available(&self) -> IoctlResult<bool> {
            unimplemented!()
        }

        fn get_available_odm_performance_profiles(&self) -> IoctlResult<Vec<String>> {
            unimplemented!()
        }

        fn set_odm_performance_profile(&self, _performance_profile: &str) -> IoctlResult<()> {
            unimplemented!()
        }

        fn get_default_odm_performance_profile(&self) -> IoctlResult<String> {
            unimplemented!()
        }
    }

    fn test_runtime(temp: u8) -> (Arc<TestDevice>, FanRuntimeData) {
        test_runtime_with(0, temp, Arc::new([AtomicU8::new(0)]))
    }

    fn test_runtime_with(
        fan_idx: u8,
        temp: u8,
        fan_temps: Arc<[AtomicU8]>,
    ) -> (Arc<TestDevice>, FanRuntimeData) {
        let device = Arc::new(TestDevice {
            temp: AtomicU8::new(temp),
        });
        let fan_targets: Arc<[AtomicU8]> = fan_temps.iter().map(|_| AtomicU8::new(0)).collect();
        let (_, runtime) = FanRuntime::new(
            fan_idx,
            device.clone(),
            FanProfile::default(),
            fan_targets,
            fan_temps,
            Arc::new(AtomicBool::new(false)),
        );
        (device, runtime.data)
    }

    #[test]
    fn test_failed_temperature_readings() {
        let (device, mut data) = test_runtime(60);
        assert_eq!(data.update_temp(), 60);

        // Keep the last known temperature for a few failed readings.
        device.temp.store(0, Ordering::Relaxed);
        for _ in 1..MAX_TEMP_READ_FAILURES {
            assert_eq!(data.update_temp(), 60);
        }

        // Then run the fans at full speed.
        for _ in 0..300 {
            let temp = data.update_temp();
            assert_eq!(data.profile.calc_target_fan_speed(temp, false), 100);
            assert_eq!(data.profile.calc_target_fan_speed(temp, true), 100);
        }

        // Continue as usual as soon as the temperature can be read again.
        device.temp.store(50, Ordering::Relaxed);
        assert_eq!(data.update_temp(), 50);
        device.temp.store(0, Ordering::Relaxed);
        assert_eq!(data.update_temp(), 50);
    }

    #[test]
    fn test_missing_temperature_uses_other_fans() {
        // The GPU fan's sensor has no value, the CPU fan reads 60°C.
        let fan_temps: Arc<[AtomicU8]> = Arc::new([AtomicU8::new(60), AtomicU8::new(0)]);
        let (device, mut data) = test_runtime_with(1, 1, fan_temps.clone());
        for _ in 0..MAX_TEMP_READ_FAILURES {
            data.update_temp();
        }
        assert_eq!(data.update_temp(), 60);

        // The hottest of the other sensors is used.
        fan_temps[0].store(70, Ordering::Relaxed);
        assert_eq!(data.update_temp(), 70);

        // Full speed if no temperature is known at all.
        fan_temps[0].store(UNKNOWN_TEMP, Ordering::Relaxed);
        assert_eq!(data.update_temp(), FALLBACK_TEMP);

        // The own sensor is used again as soon as it works, and shared with the others.
        device.temp.store(50, Ordering::Relaxed);
        assert_eq!(data.update_temp(), 50);
        assert_eq!(fan_temps[1].load(Ordering::Relaxed), 50);
    }

    #[test]
    fn test_failed_temperature_runs_at_full_speed() {
        // Reading the GPU fan's sensor fails. The CPU fan's 60°C don't say anything about
        // the GPU, so run at full speed.
        let fan_temps: Arc<[AtomicU8]> = Arc::new([AtomicU8::new(60), AtomicU8::new(0)]);
        let (_device, mut data) = test_runtime_with(1, 0, fan_temps);
        for _ in 0..MAX_TEMP_READ_FAILURES {
            data.update_temp();
        }
        assert_eq!(data.update_temp(), FALLBACK_TEMP);
    }

    #[test]
    fn test_failed_temperature_reading_at_startup() {
        let (device, mut data) = test_runtime(0);
        let temp = data.update_temp();
        assert_eq!(data.profile.calc_target_fan_speed(temp, false), 100);
        assert_eq!(data.profile.calc_target_fan_speed(temp, true), 100);

        device.temp.store(50, Ordering::Relaxed);
        assert_eq!(data.update_temp(), 50);
    }
}
