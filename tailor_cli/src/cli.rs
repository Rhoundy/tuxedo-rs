use clap::{Parser, Subcommand};

/// CLI to interact with tailord
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
pub(crate) struct Opts {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum Command {
    /// Profile commands
    Profile {
        #[command(subcommand)]
        profile_cmd: ProfileCommand,
    },

    /// Show the current power settings and their limits
    Power,

    /// Show the state of the TUXEDO Aquaris or control it
    Aquaris {
        #[command(subcommand)]
        aquaris_cmd: Option<AquarisCommand>,
    },
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum ProfileCommand {
    /// List profile names
    List,

    /// Set the active profile
    Set {
        /// The name of the profile to set (see: list)
        #[arg()]
        name: String,
    },

    /// Show or set the profiles that are activated automatically
    Auto {
        /// The profile to activate when the charger is connected
        #[arg(long)]
        ac: Option<String>,

        /// The profile to activate when running on battery
        #[arg(long)]
        battery: Option<String>,

        /// Never activate a profile automatically
        #[arg(long, conflicts_with_all = ["ac", "battery"])]
        off: bool,
    },

    /// Cycle profiles
    Cycle {
        // Print the new profile to stdout
        #[arg(long, short)]
        verbose: bool,

        // Send a desktop notification about the new profile
        #[arg(long, short)]
        notify: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum AquarisCommand {
    /// Connect to the Aquaris and apply the settings.
    /// This starts the pump, so plug in the water tubes first!
    Connect,

    /// Turn the Aquaris off and disconnect from it
    Disconnect,

    /// Change the settings. Settings that aren't given stay unchanged
    Set {
        /// Fan speed in percent
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100), conflicts_with = "fan_off")]
        fan: Option<u8>,

        /// Turn the fan off
        #[arg(long)]
        fan_off: bool,

        /// Pump voltage in V, which sets the pump speed
        #[arg(long, value_enum, conflicts_with = "pump_off")]
        pump: Option<Voltage>,

        /// Turn the pump off
        #[arg(long)]
        pump_off: bool,

        /// LED color as hexadecimal RRGGBB value
        #[arg(long, conflicts_with = "led_off")]
        led: Option<String>,

        /// LED effect
        #[arg(long, value_enum, conflicts_with = "led_off")]
        led_mode: Option<LedMode>,

        /// Turn the LEDs off
        #[arg(long)]
        led_off: bool,
    },
}

#[derive(clap::ValueEnum, Debug, Clone, Copy)]
pub(crate) enum Voltage {
    #[value(name = "7")]
    V7,
    #[value(name = "8")]
    V8,
}

#[derive(clap::ValueEnum, Debug, Clone, Copy)]
pub(crate) enum LedMode {
    Static,
    Breathe,
    /// Cycle through all colors
    Colorful,
    /// Cycle through all colors while breathing
    BreatheColor,
}
