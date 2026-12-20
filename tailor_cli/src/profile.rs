use colored::Colorize;
use eyre::Result;
use tailor_api::AutoProfiles;
use tailor_client::TailorConnection;

use crate::cli::ProfileCommand;
use notify_rust::Notification;

/// Handle profile commands
pub(crate) async fn handle(cmd: ProfileCommand) -> Result<()> {
    let connection = TailorConnection::new().await?;
    match cmd {
        ProfileCommand::List => {
            let active_profile = connection.get_active_global_profile_name().await?;
            let inactive_profiles: Vec<String> = connection
                .list_global_profiles()
                .await?
                .into_iter()
                .filter(|name| name != &active_profile)
                .collect();
            let active_profile_str = format!("{} (active)", active_profile).bold().green();
            println!("{}\n{}", active_profile_str, inactive_profiles.join("\n"));
        }
        ProfileCommand::Set { name } => {
            connection.set_active_global_profile_name(&name).await?;
            connection.reload().await?;
        }
        ProfileCommand::Auto { ac, battery, off } => {
            if off {
                connection
                    .set_auto_profiles(&AutoProfiles::default())
                    .await?;
            } else if ac.is_some() || battery.is_some() {
                let current = connection.get_auto_profiles().await?;
                connection
                    .set_auto_profiles(&AutoProfiles {
                        ac: ac.or(current.ac),
                        battery: battery.or(current.battery),
                    })
                    .await?;
            }

            let AutoProfiles { ac, battery } = connection.get_auto_profiles().await?;
            println!("AC: {}", ac.as_deref().unwrap_or("-"));
            println!("Battery: {}", battery.as_deref().unwrap_or("-"));
        }
        ProfileCommand::Cycle { verbose, notify } => {
            let active_profile = connection.get_active_global_profile_name().await?;
            let profiles: Vec<String> = connection.list_global_profiles().await?;
            let mut next_profile_name = profiles.last();
            for profile_name in profiles.iter() {
                if *profile_name == active_profile {
                    break;
                }
                next_profile_name = Some(profile_name)
            }
            if let Some(next_profile_name) = next_profile_name {
                let profile_updated_msg = format!("Current profile: {}", next_profile_name);
                connection
                    .set_active_global_profile_name(next_profile_name)
                    .await?;
                connection.reload().await?;
                if verbose {
                    println!("{}", profile_updated_msg)
                }
                if notify {
                    Notification::new()
                        .summary("Profile updated")
                        .body(&profile_updated_msg)
                        .appname("tailor")
                        .show_async()
                        .await?;
                }
            }
        }
    }
    Ok(())
}
