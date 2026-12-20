use eyre::Result;
use tailor_api::PowerInfo;
use tailor_client::TailorConnection;

/// Handle the power command
pub(crate) async fn handle() -> Result<()> {
    let connection = TailorConnection::new().await?;
    print_info(connection.get_power_info().await?);
    Ok(())
}

fn print_info(info: PowerInfo) {
    let PowerInfo {
        tdp,
        cpu,
        ctgp,
        charging,
    } = info;

    for tdp in tdp {
        println!(
            "TDP {}: {} W ({}-{} W)",
            tdp.name, tdp.current, tdp.min, tdp.max
        );
    }

    if let Some(cpu) = cpu {
        println!(
            "CPU governor: {} ({})",
            cpu.current.governor.unwrap_or_default(),
            cpu.available_governors.join(", ")
        );
        if let Some(preference) = cpu.current.energy_performance_preference {
            println!(
                "CPU energy performance preference: {preference} ({})",
                cpu.available_energy_performance_preferences.join(", ")
            );
        }
        println!(
            "CPU frequency: {}-{} MHz ({}-{} MHz)",
            cpu.current.min_frequency.unwrap_or_default() / 1000,
            cpu.current.max_frequency.unwrap_or_default() / 1000,
            cpu.min_frequency / 1000,
            cpu.max_frequency / 1000
        );
        if let Some(boost) = cpu.current.boost {
            println!("CPU boost: {}", if boost { "on" } else { "off" });
        }
    }

    if let Some(ctgp) = ctgp {
        let max = ctgp
            .max
            .map_or("unknown".to_owned(), |max| format!("{max} W"));
        println!("GPU cTGP offset: {} W (max: {max})", ctgp.current);
    }

    if let Some(charging) = charging {
        println!(
            "Charging profile: {} ({})",
            charging.current,
            charging.available.join(", ")
        );
    }
}
