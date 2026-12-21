#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FanProfilePoint {
    pub temp: u8,
    pub fan: u8,
}

/// Current state of a fan. Values that couldn't be read are `None`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FanInfo {
    /// Fan speed in percent.
    pub speed: Option<u8>,
    /// Temperature of the sensor that controls the fan in °C.
    pub temperature: Option<u8>,
}
