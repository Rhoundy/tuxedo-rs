use crate::{CpuProfile, LedControllerMode};

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ProfileInfo {
    pub fans: Vec<String>,
    pub leds: Vec<LedProfile>,
    pub performance_profile: Option<String>,
    /// CPU power limits in W, in the order of the limits reported by the device.
    /// Left unchanged if `None`.
    pub tdp: Option<Vec<i32>>,
    /// Left unchanged if `None`.
    pub cpu: Option<CpuProfile>,
    /// Offset of the configurable GPU power limit (cTGP) in W.
    /// Left unchanged if `None`.
    pub ctgp_offset: Option<u8>,
    /// Left unchanged if `None`.
    pub charging_profile: Option<String>,
}

impl Default for ProfileInfo {
    fn default() -> Self {
        Self {
            fans: vec!["default".to_owned()],
            leds: Default::default(),
            performance_profile: Default::default(),
            tdp: Default::default(),
            cpu: Default::default(),
            ctgp_offset: Default::default(),
            charging_profile: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct LedProfile {
    pub device_name: String,
    pub function: String,
    pub profile: String,
    #[serde(default)]
    pub mode: LedControllerMode,
}

/// Names of the profiles that are activated automatically if the power source changes.
/// The active profile isn't changed if the value is `None`.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AutoProfiles {
    pub ac: Option<String>,
    pub battery: Option<String>,
}

impl AutoProfiles {
    /// Replace a profile, for example after it was renamed, or remove it if `to` is `None`.
    /// Returns `true` if something changed.
    pub fn replace(&mut self, from: &str, to: Option<&str>) -> bool {
        let mut changed = false;
        for profile in [&mut self.ac, &mut self.battery] {
            if profile.as_deref() == Some(from) {
                *profile = to.map(str::to_owned);
                changed = true;
            }
        }
        changed
    }
}
