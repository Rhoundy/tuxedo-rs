use std::path::Path;

use tailor_api::FanProfilePoint;
use zbus::fdo;

/// Minimum fan speed: from 75°C the fan speed ramps up to 100% at 95°C.
fn min_speed(temp: u8) -> u8 {
    temp.saturating_sub(75).saturating_mul(5).min(100)
}

/// Minimum fan speed while a water cooler (Aquaris) is connected and pumping:
/// from 78°C the fan speed ramps up to 100% at 98°C.
fn water_cooling_min_speed(temp: u8) -> u8 {
    temp.saturating_sub(78).saturating_mul(5).min(100)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanProfile {
    inner: Vec<FanProfilePoint>,
    /// The same curve with the minimum speeds for water cooling.
    water_cooling: Vec<FanProfilePoint>,
}

impl FanProfile {
    pub fn load_config(file_name: impl AsRef<Path>) -> fdo::Result<Self> {
        let file_name = file_name.as_ref();
        let content =
            std::fs::read(file_name).map_err(|err| fdo::Error::IOError(err.to_string()))?;
        let mut inner: Vec<FanProfilePoint> = serde_json::from_slice(&content)
            .map_err(|err| fdo::Error::InvalidFileContent(err.to_string()))?;

        if inner.is_empty() {
            return Err(fdo::Error::FileNotFound("Empty configuration".to_string()));
        }

        // Make sure the temperature is increasing with each point.
        let is_sorted = inner
            .iter()
            .try_fold(-1, |prev_value, new_value| {
                let new_value = i16::from(new_value.temp);
                // If the previous value is smaller than the next, return `None` -> not sorted
                if prev_value < new_value {
                    Some(new_value)
                } else {
                    None
                }
            })
            .is_some();

        if !is_sorted {
            tracing::warn!("Temperature in temperature profile isn't increasing: `{file_name:?}`");
            inner.sort_by(|first, second| first.temp.cmp(&second.temp));
        }

        // Make sure that the fan speed is increasing along with the temperature.
        let mut prev_speed = 100;
        for value in inner.iter_mut().rev() {
            // Cap value to 100
            if value.fan > 100 {
                tracing::warn!("Fan speed can't be larger than 100%: `{file_name:?}`");
                value.fan = 100;
            }

            if value.fan > prev_speed {
                value.fan = prev_speed;
                tracing::warn!(
                    "Fan speed isn't increasing along with the temperature: `{file_name:?}`"
                );
            }
            prev_speed = value.fan;
        }

        let water_cooling = with_min_speed(inner.clone(), water_cooling_min_speed, None);
        let inner = with_min_speed(inner, min_speed, Some(file_name));
        Ok(Self {
            inner,
            water_cooling,
        })
    }

    // Use the temp profile in the configuration to calculate the
    // corresponding fan speed.
    pub fn calc_target_fan_speed(&self, current_temp: u8, water_cooling: bool) -> u8 {
        let (points, min_speed) = if water_cooling {
            (&self.water_cooling, water_cooling_min_speed(current_temp))
        } else {
            (&self.inner, min_speed(current_temp))
        };
        // The minimum also applies between the points of the curve.
        interpolate(points, current_temp).max(min_speed)
    }
}

/// Make sure the minimum fan speed is kept at every point and that 100% is reached.
/// Warns about changed points if `file_name` is given.
fn with_min_speed(
    mut points: Vec<FanProfilePoint>,
    min_speed: fn(u8) -> u8,
    file_name: Option<&Path>,
) -> Vec<FanProfilePoint> {
    for value in &mut points {
        let min_speed = min_speed(value.temp);

        if min_speed > value.fan {
            if let Some(file_name) = file_name {
                // Lower speeds are allowed while a water cooler is active.
                if value.fan >= water_cooling_min_speed(value.temp) {
                    tracing::info!(
                        "Fan speed {}% at {}°C is only used with water cooling, otherwise {min_speed}%: `{file_name:?}`",
                        value.fan,
                        value.temp
                    );
                } else {
                    tracing::warn!(
                        "Fan speed {}% at {}°C is too low. Falling back to {min_speed}%: `{file_name:?}`",
                        value.fan,
                        value.temp
                    );
                }
            }
            value.fan = min_speed;
        }
    }

    // Make sure that 100% fan speed will be reached
    if points.last().is_some_and(|last| last.fan < 100) {
        if let Some(file_name) = file_name {
            tracing::warn!(
                "Fan speed 100% is never reached. Set speed to 100% at 100°C: `{file_name:?}`"
            );
        }
        points.push(FanProfilePoint {
            temp: 100,
            fan: 100,
        })
    }
    points
}

fn interpolate(points: &[FanProfilePoint], current_temp: u8) -> u8 {
    // Find the first item that has a greater or equal temperature.
    let position = points.iter().position(|p| p.temp >= current_temp);

    if let Some(position) = position {
        let profile_point = &points[position];

        // If the profile point fits exact or it's the first element,
        // directly use its temperature.
        if profile_point.temp == current_temp || position == 0 {
            profile_point.fan
        } else {
            let prev_point = &points[position - 1];

            // Interpolate with a linear slope between those two points.
            // Use u16 to make sure the multiplication doesn't overflow.
            let temp_diff = (profile_point.temp - prev_point.temp) as u16;
            let curr_temp_diff = (current_temp - prev_point.temp) as u16;
            let fan_diff = profile_point.fan.saturating_sub(prev_point.fan) as u16;

            prev_point.fan + (fan_diff * curr_temp_diff / temp_diff) as u8
        }
    } else {
        // The temperature is higher than anything in the list.
        100
    }
}

/// Saved as the list of its points, like the configuration files.
impl serde::Serialize for FanProfile {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.serialize(serializer)
    }
}

impl Default for FanProfile {
    fn default() -> Self {
        let points = vec![
            FanProfilePoint { temp: 25, fan: 0 },
            FanProfilePoint { temp: 30, fan: 10 },
            FanProfilePoint { temp: 40, fan: 22 },
            FanProfilePoint { temp: 50, fan: 35 },
            FanProfilePoint { temp: 60, fan: 45 },
            FanProfilePoint { temp: 70, fan: 62 },
            FanProfilePoint { temp: 80, fan: 75 },
            FanProfilePoint { temp: 90, fan: 100 },
        ];
        Self {
            water_cooling: with_min_speed(points.clone(), water_cooling_min_speed, None),
            inner: with_min_speed(points, min_speed, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(points: &str) -> FanProfile {
        let dir = std::env::temp_dir().join(format!("tailord-fan-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{}.json", points.len()));
        std::fs::write(&file, points).unwrap();
        let profile = FanProfile::load_config(&file).unwrap();
        std::fs::remove_file(file).ok();
        profile
    }

    #[test]
    fn test_water_cooling_min_speed() {
        // The custom curve "Poweeeer": 60% at 90°C
        let profile = load(
            r#"[{"temp":20,"fan":0},{"temp":50,"fan":0},{"temp":60,"fan":10},
            {"temp":70,"fan":25},{"temp":80,"fan":40},{"temp":90,"fan":60},{"temp":100,"fan":100}]"#,
        );
        let speed = |temp, water| profile.calc_target_fan_speed(temp, water);

        // Below the minimum speeds, both use the curve.
        assert_eq!(speed(60, false), 10);
        assert_eq!(speed(60, true), 10);
        assert_eq!(speed(75, false), 32);
        assert_eq!(speed(75, true), 32);

        // Normal minimum: 75% at 90°C, 100% from 95°C, also between the points.
        assert_eq!(speed(90, false), 75);
        assert_eq!(speed(93, false), 90);
        assert_eq!(speed(95, false), 100);
        assert_eq!(speed(97, false), 100);

        // With water cooling: 60% at 90°C, 85% at 95°C, 100% from 98°C.
        assert_eq!(speed(90, true), 60);
        assert_eq!(speed(95, true), 85);
        assert_eq!(speed(97, true), 95);
        assert_eq!(speed(98, true), 100);
        assert_eq!(speed(110, true), 100);

        // Never slower than without water cooling below 78°C, never faster above.
        for temp in 0..=120 {
            if temp <= 78 {
                assert_eq!(speed(temp, true), speed(temp, false), "{temp}°C");
            } else {
                assert!(speed(temp, true) <= speed(temp, false), "{temp}°C");
                assert!(
                    speed(temp, true) >= water_cooling_min_speed(temp),
                    "{temp}°C"
                );
            }
            assert!(speed(temp, false) >= min_speed(temp), "{temp}°C");
        }
    }

    #[test]
    fn test_decreasing_fan_speed_is_fixed() {
        let profile = load(r#"[{"temp":40,"fan":50},{"temp":60,"fan":30},{"temp":80,"fan":80}]"#);
        // The fan speed never decreases with a higher temperature.
        let mut prev = 0;
        for temp in 0..=100 {
            let speed = profile.calc_target_fan_speed(temp, false);
            assert!(speed >= prev, "{temp}°C: {speed}% < {prev}%");
            prev = speed;
        }
        assert_eq!(profile.calc_target_fan_speed(40, false), 30);
    }
}
