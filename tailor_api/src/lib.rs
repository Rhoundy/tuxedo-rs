mod aquaris;
mod color;
mod fan;
mod led;
mod power;
mod profile;

pub use aquaris::{
    AquarisInfo, AquarisLed, AquarisLedMode, AquarisSettings, AquarisState, PumpVoltage,
};
pub use color::{Color, ColorPoint, ColorProfile, ColorTransition};
pub use fan::{FanInfo, FanProfilePoint};
pub use led::{LedControllerMode, LedDeviceInfo};
pub use power::{ChargingInfo, CpuInfo, CpuProfile, CtgpInfo, PowerInfo, TdpInfo};
pub use profile::{AutoProfiles, LedProfile, ProfileInfo};
