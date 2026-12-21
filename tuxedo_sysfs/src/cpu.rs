use std::{
    io,
    path::{Path, PathBuf},
};

use tailor_api::{CpuInfo, CpuProfile};

use crate::sysfs_util::{read_path_to_string, rw_file, write_string};

const CPUFREQ_PATH: &str = "/sys/devices/system/cpu/cpufreq";

/// A type that manages the sysfs files related to
/// the frequency scaling of all CPUs.
pub struct CpuController {
    boost_path: PathBuf,
    /// One directory for each group of CPUs that share the same settings.
    policies: Vec<PathBuf>,
}

impl CpuController {
    pub async fn new() -> Result<Option<Self>, io::Error> {
        Self::from_path(Path::new(CPUFREQ_PATH)).await
    }

    async fn from_path(path: &Path) -> Result<Option<Self>, io::Error> {
        let mut dir = match tokio::fs::read_dir(path).await {
            Ok(dir) => dir,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };

        let mut policies = Vec::new();
        while let Some(entry) = dir.next_entry().await? {
            if entry.file_name().to_string_lossy().starts_with("policy") {
                policies.push(entry.path());
            }
        }

        if policies.is_empty() {
            Ok(None)
        } else {
            // policy2 before policy10
            policies.sort_unstable_by_key(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.trim_start_matches("policy").parse::<u32>().ok())
            });
            Ok(Some(Self {
                boost_path: path.join("boost"),
                policies,
            }))
        }
    }

    /// Returns the current settings and the supported values of the first CPU.
    pub async fn get_info(&self) -> Result<CpuInfo, io::Error> {
        let policy = &self.policies[0];

        Ok(CpuInfo {
            current: CpuProfile {
                governor: Some(read_value(policy.join("scaling_governor")).await?),
                energy_performance_preference: read_optional_value(
                    policy.join("energy_performance_preference"),
                )
                .await?,
                min_frequency: Some(read_frequency(policy.join("scaling_min_freq")).await?),
                max_frequency: Some(read_frequency(policy.join("scaling_max_freq")).await?),
                boost: self.get_boost().await?,
            },
            available_governors: self.get_available_governors().await?,
            available_energy_performance_preferences: self
                .get_available_energy_performance_preferences()
                .await?,
            min_frequency: read_frequency(policy.join("cpuinfo_min_freq")).await?,
            max_frequency: read_frequency(policy.join("cpuinfo_max_freq")).await?,
        })
    }

    pub async fn get_available_governors(&self) -> Result<Vec<String>, io::Error> {
        let value = read_value(self.policies[0].join("scaling_available_governors")).await?;
        Ok(split_values(&value))
    }

    /// Returns an empty list if the CPU driver doesn't support any preferences.
    pub async fn get_available_energy_performance_preferences(
        &self,
    ) -> Result<Vec<String>, io::Error> {
        let path = self.policies[0].join("energy_performance_available_preferences");
        let value = read_optional_value(path).await?;
        Ok(value.as_deref().map(split_values).unwrap_or_default())
    }

    /// Returns `None` if the CPU driver doesn't support disabling the boost.
    pub async fn get_boost(&self) -> Result<Option<bool>, io::Error> {
        let value = read_optional_value(&self.boost_path).await?;
        Ok(value.map(|value| value == "1"))
    }

    /// This can change the highest supported frequency of the CPUs,
    /// so it must be called before [`Self::set_frequency_range`].
    pub async fn set_boost(&self, enabled: bool) -> Result<(), io::Error> {
        write_value(&self.boost_path, u8::from(enabled).to_string()).await
    }

    /// Some governors restrict the energy performance preference, so this
    /// must be called before [`Self::set_energy_performance_preference`].
    pub async fn set_governor(&self, governor: &str) -> Result<(), io::Error> {
        check_supported(governor, &self.get_available_governors().await?)?;
        for policy in &self.policies {
            let result = write_value(policy.join("scaling_governor"), governor.to_owned()).await;
            skip_offline_cpu_write(policy, result).await?;
        }
        Ok(())
    }

    pub async fn set_energy_performance_preference(
        &self,
        preference: &str,
    ) -> Result<(), io::Error> {
        check_supported(
            preference,
            &self.get_available_energy_performance_preferences().await?,
        )?;
        for policy in &self.policies {
            let path = policy.join("energy_performance_preference");
            let result = write_value(path, preference.to_owned()).await;
            skip_offline_cpu_write(policy, result).await?;
        }
        Ok(())
    }

    /// Set the frequency range in kHz, limited to the range supported by the CPU.
    /// The lowest or highest supported frequency is used if a value is `None`.
    pub async fn set_frequency_range(
        &self,
        min: Option<u32>,
        max: Option<u32>,
    ) -> Result<(), io::Error> {
        for policy in &self.policies {
            let lowest =
                match skip_offline_cpu(read_frequency(policy.join("cpuinfo_min_freq")).await)? {
                    Some(lowest) => lowest,
                    None => continue,
                };
            let highest = read_frequency(policy.join("cpuinfo_max_freq")).await?;
            if lowest > highest {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid frequency limits",
                ));
            }
            let max = max.unwrap_or(highest).clamp(lowest, highest);
            let min = min.unwrap_or(lowest).clamp(lowest, max);

            // Lower the minimum first, so it's never above the new maximum.
            let min_path = policy.join("scaling_min_freq");
            write_value(&min_path, lowest.to_string()).await?;
            write_value(policy.join("scaling_max_freq"), max.to_string()).await?;
            if min != lowest {
                write_value(&min_path, min.to_string()).await?;
            }
        }
        Ok(())
    }
}

/// Linux error code of a busy resource.
const EBUSY: i32 = 16;

/// The settings of offline CPUs can't be read (the kernel reports them as busy),
/// so skip them instead of stopping at the first one. Returns `None` for an offline CPU.
fn skip_offline_cpu<T>(result: Result<T, io::Error>) -> Result<Option<T>, io::Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.raw_os_error() == Some(EBUSY) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Like [`skip_offline_cpu`] for changing a setting. A CPU can also report busy if it doesn't
/// accept a value right now (like an energy performance preference with the performance
/// governor), so only skip it if its settings can't be read either.
async fn skip_offline_cpu_write(
    policy: &Path,
    result: Result<(), io::Error>,
) -> Result<(), io::Error> {
    match result {
        Err(err) if err.raw_os_error() == Some(EBUSY) => {
            let read = read_frequency(policy.join("cpuinfo_min_freq")).await;
            match skip_offline_cpu(read) {
                Ok(None) => Ok(()),
                _ => Err(err),
            }
        }
        result => result,
    }
}

fn split_values(value: &str) -> Vec<String> {
    value.split_whitespace().map(str::to_owned).collect()
}

fn check_supported(value: &str, available: &[String]) -> Result<(), io::Error> {
    if available.iter().any(|available| available == value) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{value}` isn't supported, available: {available:?}"),
        ))
    }
}

async fn read_value(path: impl AsRef<Path>) -> Result<String, io::Error> {
    Ok(read_path_to_string(path).await?.trim().to_owned())
}

/// Returns `None` if the file doesn't exist.
async fn read_optional_value(path: impl AsRef<Path>) -> Result<Option<String>, io::Error> {
    match read_value(path).await {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

async fn read_frequency(path: impl AsRef<Path>) -> Result<u32, io::Error> {
    read_value(path)
        .await?
        .parse()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

async fn write_value(path: impl AsRef<Path>, value: String) -> Result<(), io::Error> {
    write_string(&mut rw_file(path).await?, value).await
}

#[cfg(test)]
mod test {
    use super::*;

    /// Create a directory with the same files as in sysfs.
    fn create_test_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tuxedo_sysfs_{name}_{}", std::process::id()));
        for policy in ["policy0", "policy1"] {
            let policy = path.join(policy);
            std::fs::create_dir_all(&policy).unwrap();
            for (file, value) in [
                ("scaling_governor", "powersave\n"),
                ("scaling_available_governors", "performance powersave\n"),
                ("energy_performance_preference", "power\n"),
                (
                    "energy_performance_available_preferences",
                    "default performance balance_performance power \n",
                ),
                ("scaling_min_freq", "1200000\n"),
                ("scaling_max_freq", "5400000\n"),
                ("cpuinfo_min_freq", "1200000\n"),
                ("cpuinfo_max_freq", "5400000\n"),
            ] {
                std::fs::write(policy.join(file), value).unwrap();
            }
        }
        std::fs::write(path.join("boost"), "1\n").unwrap();
        path
    }

    #[test]
    fn test_cpu_settings() {
        let path = create_test_dir("cpu_settings");

        tokio_uring::start(async {
            let cpu = CpuController::from_path(&path).await.unwrap().unwrap();
            assert_eq!(cpu.policies.len(), 2);

            cpu.set_boost(false).await.unwrap();
            cpu.set_governor("performance").await.unwrap();
            cpu.set_energy_performance_preference("balance_performance")
                .await
                .unwrap();
            cpu.set_frequency_range(Some(2000000), Some(4000000))
                .await
                .unwrap();

            let info = cpu.get_info().await.unwrap();
            assert_eq!(
                info.current,
                CpuProfile {
                    governor: Some("performance".to_owned()),
                    energy_performance_preference: Some("balance_performance".to_owned()),
                    min_frequency: Some(2000000),
                    max_frequency: Some(4000000),
                    boost: Some(false),
                }
            );
            assert_eq!(info.available_governors, ["performance", "powersave"]);

            // All CPUs are updated.
            for file in ["scaling_governor", "scaling_max_freq"] {
                assert_eq!(
                    read_value(path.join("policy0").join(file)).await.unwrap(),
                    read_value(path.join("policy1").join(file)).await.unwrap(),
                );
            }

            // Limit the values to the supported range.
            cpu.set_frequency_range(Some(1), Some(u32::MAX))
                .await
                .unwrap();
            let current = cpu.get_info().await.unwrap().current;
            assert_eq!(current.min_frequency, Some(1200000));
            assert_eq!(current.max_frequency, Some(5400000));

            // Reset the range if no values are set.
            cpu.set_frequency_range(Some(3000000), Some(2000000))
                .await
                .unwrap();
            let current = cpu.get_info().await.unwrap().current;
            assert_eq!(current.min_frequency, Some(2000000));
            assert_eq!(current.max_frequency, Some(2000000));
            cpu.set_frequency_range(None, None).await.unwrap();
            let current = cpu.get_info().await.unwrap().current;
            assert_eq!(current.min_frequency, Some(1200000));
            assert_eq!(current.max_frequency, Some(5400000));

            // Refuse unsupported values.
            assert!(cpu.set_governor("unknown").await.is_err());
            assert!(cpu
                .set_energy_performance_preference("unknown")
                .await
                .is_err());
        });

        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn test_skip_offline_cpu() {
        assert_eq!(skip_offline_cpu(Ok(5)).unwrap(), Some(5));
        let busy = io::Error::from_raw_os_error(EBUSY);
        assert_eq!(skip_offline_cpu::<u32>(Err(busy)).unwrap(), None);
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(skip_offline_cpu::<u32>(Err(denied)).is_err());
    }

    #[test]
    fn test_busy_online_cpu_is_reported() {
        let path = create_test_dir("busy_online_cpu");
        tokio_uring::start(async {
            // The settings of this CPU can be read, so it's online and rejected the value.
            let policy = path.join("policy0");
            let busy = io::Error::from_raw_os_error(EBUSY);
            let result = skip_offline_cpu_write(&policy, Err(busy)).await;
            assert_eq!(result.unwrap_err().raw_os_error(), Some(EBUSY));
            assert!(skip_offline_cpu_write(&policy, Ok(())).await.is_ok());
        });
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn test_missing_cpufreq() {
        tokio_uring::start(async {
            let cpu = CpuController::from_path(Path::new("/nonexistent")).await;
            assert!(cpu.unwrap().is_none());
        });
    }
}
