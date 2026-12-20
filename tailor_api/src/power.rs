/// CPU settings of a profile.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CpuProfile {
    /// Left unchanged if `None`.
    pub governor: Option<String>,
    /// Left unchanged if `None`.
    pub energy_performance_preference: Option<String>,
    /// Minimum frequency in kHz. The lowest supported frequency if `None`.
    pub min_frequency: Option<u32>,
    /// Maximum frequency in kHz. The highest supported frequency if `None`.
    pub max_frequency: Option<u32>,
    /// Left unchanged if `None`.
    pub boost: Option<bool>,
}

/// Current power settings and their limits.
/// Settings that aren't supported by the device are empty or `None`.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PowerInfo {
    pub tdp: Vec<TdpInfo>,
    pub cpu: Option<CpuInfo>,
    pub ctgp: Option<CtgpInfo>,
    pub charging: Option<ChargingInfo>,
}

/// A power limit of the CPU in W.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TdpInfo {
    pub name: String,
    pub current: i32,
    pub min: i32,
    pub max: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CpuInfo {
    pub current: CpuProfile,
    pub available_governors: Vec<String>,
    pub available_energy_performance_preferences: Vec<String>,
    /// Lowest supported frequency in kHz.
    pub min_frequency: u32,
    /// Highest supported frequency in kHz.
    pub max_frequency: u32,
}

/// Offset of the configurable GPU power limit (cTGP) in W.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CtgpInfo {
    pub current: u8,
    /// `None` if the limit of the GPU is unknown.
    pub max: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChargingInfo {
    pub current: String,
    pub available: Vec<String>,
}
