mod aquaris;
mod cli;
mod power;
mod profile;

use clap::Parser;
use eyre::Result;

use crate::cli::{Command, Opts};

#[tokio::main]
async fn main() -> Result<()> {
    let args = Opts::parse();
    match args.command {
        Some(Command::Profile { profile_cmd }) => profile::handle(profile_cmd).await?,
        Some(Command::Power) => power::handle().await?,
        Some(Command::Aquaris { aquaris_cmd }) => aquaris::handle(aquaris_cmd).await?,
        None => {}
    }
    Ok(())
}
