//! Commands of the TUXEDO Aquaris. Each command is a frame of 8 bytes.

use tailor_api::{AquarisLed, AquarisLedMode, AquarisSettings, PumpVoltage};

pub type Frame = [u8; 8];

const FRAME_START: u8 = 0xfe;
const FRAME_END: u8 = 0xef;

const CMD_RESET: u8 = 0x19;
const CMD_FAN: u8 = 0x1b;
const CMD_PUMP: u8 = 0x1c;
const CMD_LED: u8 = 0x1e;

/// The pump speed in percent. It doesn't seem to have an effect (the voltage sets the
/// speed), so the value of the original software is used.
const PUMP_SPEED: u8 = 60;

fn frame(command: u8, data: [u8; 5]) -> Frame {
    let [a, b, c, d, e] = data;
    [FRAME_START, command, a, b, c, d, e, FRAME_END]
}

/// The frames that apply all settings.
pub fn settings_frames(settings: &AquarisSettings) -> [Frame; 3] {
    [
        led_frame(settings.led.as_ref()),
        fan_frame(settings.fan_speed),
        pump_frame(settings.pump),
    ]
}

/// Sent before disconnecting, like the original software does.
/// It presumably resets the Aquaris.
pub fn reset_frame() -> Frame {
    frame(CMD_RESET, [0, 1, 0, 0, 0])
}

fn fan_frame(speed: Option<u8>) -> Frame {
    match speed {
        Some(speed) => frame(CMD_FAN, [1, speed, 0, 0, 0]),
        None => frame(CMD_FAN, [0; 5]),
    }
}

fn pump_frame(voltage: Option<PumpVoltage>) -> Frame {
    match voltage {
        Some(voltage) => {
            // The Aquaris also supports 11 V (0) and 12 V (1).
            let voltage = match voltage {
                PumpVoltage::V7 => 2,
                PumpVoltage::V8 => 3,
            };
            frame(CMD_PUMP, [1, PUMP_SPEED, voltage, 0, 0])
        }
        None => frame(CMD_PUMP, [0; 5]),
    }
}

fn led_frame(led: Option<&AquarisLed>) -> Frame {
    match led {
        Some(AquarisLed { color, mode }) => {
            let mode = match mode {
                AquarisLedMode::Static => 0,
                AquarisLedMode::Breathe => 1,
                AquarisLedMode::Colorful => 2,
                AquarisLedMode::BreatheColor => 3,
            };
            frame(CMD_LED, [1, color.r, color.g, color.b, mode])
        }
        None => frame(CMD_LED, [0; 5]),
    }
}

#[cfg(test)]
mod tests {
    use tailor_api::Color;

    use super::*;

    #[test]
    fn test_settings_frames() {
        let settings = AquarisSettings {
            fan_speed: Some(70),
            pump: Some(PumpVoltage::V8),
            led: Some(AquarisLed {
                color: Color {
                    r: 42,
                    g: 43,
                    b: 44,
                },
                mode: AquarisLedMode::Static,
            }),
        };
        assert_eq!(
            settings_frames(&settings),
            [
                [0xfe, 0x1e, 0x01, 42, 43, 44, 0x00, 0xef],
                [0xfe, 0x1b, 0x01, 70, 0x00, 0x00, 0x00, 0xef],
                [0xfe, 0x1c, 0x01, 60, 0x03, 0x00, 0x00, 0xef],
            ]
        );

        let settings = AquarisSettings {
            fan_speed: Some(100),
            pump: Some(PumpVoltage::V7),
            led: Some(AquarisLed {
                color: Color { r: 0, g: 0, b: 255 },
                mode: AquarisLedMode::BreatheColor,
            }),
        };
        assert_eq!(
            settings_frames(&settings),
            [
                [0xfe, 0x1e, 0x01, 0, 0, 255, 0x03, 0xef],
                [0xfe, 0x1b, 0x01, 100, 0x00, 0x00, 0x00, 0xef],
                [0xfe, 0x1c, 0x01, 60, 0x02, 0x00, 0x00, 0xef],
            ]
        );

        let off = AquarisSettings {
            fan_speed: None,
            pump: None,
            led: None,
        };
        assert_eq!(
            settings_frames(&off),
            [
                [0xfe, 0x1e, 0x00, 0x00, 0x00, 0x00, 0x00, 0xef],
                [0xfe, 0x1b, 0x00, 0x00, 0x00, 0x00, 0x00, 0xef],
                [0xfe, 0x1c, 0x00, 0x00, 0x00, 0x00, 0x00, 0xef],
            ]
        );

        assert_eq!(
            reset_frame(),
            [0xfe, 0x19, 0x00, 0x01, 0x00, 0x00, 0x00, 0xef]
        );
    }

    #[test]
    fn test_validate_settings() {
        assert!(AquarisSettings::default().validate().is_ok());

        let settings = AquarisSettings {
            fan_speed: Some(101),
            ..Default::default()
        };
        assert!(settings.validate().is_err());
    }
}
