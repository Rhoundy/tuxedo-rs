use std::str::FromStr;

use eyre::{bail, Result};
use tailor_api::{AquarisInfo, AquarisLed, AquarisLedMode, AquarisState, Color, PumpVoltage};
use tailor_client::TailorConnection;

use crate::cli::{AquarisCommand, LedMode, Voltage};

/// Handle the aquaris command
pub(crate) async fn handle(cmd: Option<AquarisCommand>) -> Result<()> {
    let connection = TailorConnection::new().await?;
    match cmd {
        None => print_info(connection.get_aquaris_info().await?),
        Some(AquarisCommand::Connect) => {
            println!("Connecting to the Aquaris...");
            connection.connect_aquaris().await?;
            print_info(connection.get_aquaris_info().await?);
        }
        Some(AquarisCommand::Disconnect) => {
            connection.disconnect_aquaris().await?;
            print_info(connection.get_aquaris_info().await?);
        }
        Some(AquarisCommand::Set {
            fan,
            fan_off,
            pump,
            pump_off,
            led,
            led_mode,
            led_off,
        }) => {
            let mut settings = connection.get_aquaris_info().await?.settings;

            if fan_off {
                settings.fan_speed = None;
            } else if fan.is_some() {
                settings.fan_speed = fan;
            }

            if pump_off {
                settings.pump = None;
            } else if let Some(voltage) = pump {
                settings.pump = Some(match voltage {
                    Voltage::V7 => PumpVoltage::V7,
                    Voltage::V8 => PumpVoltage::V8,
                });
            }

            let mode = led_mode.map(|mode| match mode {
                LedMode::Static => AquarisLedMode::Static,
                LedMode::Breathe => AquarisLedMode::Breathe,
                LedMode::Colorful => AquarisLedMode::Colorful,
                LedMode::BreatheColor => AquarisLedMode::BreatheColor,
            });
            if led_off {
                settings.led = None;
            } else if let Some(color) = led {
                let color = color.trim_start_matches('#').trim_start_matches("0x");
                let color = Color::from_str(color)?;
                let mode = mode
                    .or(settings.led.as_ref().map(|led| led.mode))
                    .unwrap_or(AquarisLedMode::Static);
                settings.led = Some(AquarisLed { color, mode });
            } else if let Some(mode) = mode {
                match &mut settings.led {
                    Some(led) => led.mode = mode,
                    None => bail!("The LEDs are off, turn them on with --led"),
                }
            }

            connection.set_aquaris_settings(&settings).await?;
            print_info(connection.get_aquaris_info().await?);
        }
    }
    Ok(())
}

fn print_info(info: AquarisInfo) {
    let AquarisInfo { state, settings } = info;

    let state = match state {
        AquarisState::Disconnected => "disconnected",
        AquarisState::Connecting => "connecting",
        AquarisState::Connected => "connected",
    };
    println!("Aquaris: {state}");

    match settings.fan_speed {
        Some(speed) => println!("Fan: {speed}%"),
        None => println!("Fan: off"),
    }

    match settings.pump {
        Some(voltage) => {
            let voltage = match voltage {
                PumpVoltage::V7 => 7,
                PumpVoltage::V8 => 8,
            };
            println!("Pump: on at {voltage} V");
        }
        None => println!("Pump: off"),
    }

    match settings.led {
        Some(AquarisLed { color, mode }) => {
            let mode = match mode {
                AquarisLedMode::Static => "static",
                AquarisLedMode::Breathe => "breathe",
                AquarisLedMode::Colorful => "colorful",
                AquarisLedMode::BreatheColor => "breathe-color",
            };
            println!("LEDs: {color}, {mode}");
        }
        None => println!("LEDs: off"),
    }
}
