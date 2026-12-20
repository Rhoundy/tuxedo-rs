use crate::Color;

/// Settings of the TUXEDO Aquaris water cooler.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AquarisSettings {
    /// Fan speed in percent (0-100). The fan is off if `None`.
    pub fan_speed: Option<u8>,
    /// The pump voltage, which sets the pump speed. The pump is off if `None`.
    pub pump: Option<PumpVoltage>,
    /// The LEDs are off if `None`.
    pub led: Option<AquarisLed>,
}

impl Default for AquarisSettings {
    fn default() -> Self {
        Self {
            fan_speed: Some(50),
            pump: Some(PumpVoltage::V8),
            led: Some(AquarisLed {
                color: Color { r: 255, g: 0, b: 0 },
                mode: AquarisLedMode::Static,
            }),
        }
    }
}

impl AquarisSettings {
    /// Check that all values are within their valid range.
    pub fn validate(&self) -> Result<(), String> {
        if self.fan_speed.is_some_and(|speed| speed > 100) {
            return Err("The fan speed must be between 0 and 100%".to_owned());
        }
        Ok(())
    }
}

/// The Aquaris also supports 11 V and 12 V, but the original software doesn't
/// allow changing the pump at all, so only the lower voltages are offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PumpVoltage {
    V7,
    V8,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AquarisLed {
    pub color: Color,
    pub mode: AquarisLedMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AquarisLedMode {
    Static,
    Breathe,
    /// Cycles through all colors, ignoring the configured color.
    Colorful,
    /// Cycles through all colors while breathing, ignoring the configured color.
    BreatheColor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AquarisState {
    /// Not connected and not trying to connect.
    Disconnected,
    /// Searching for the Aquaris and connecting to it.
    Connecting,
    Connected,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AquarisInfo {
    pub state: AquarisState,
    pub settings: AquarisSettings,
}
