mod aquaris;
mod dbus;
mod fancontrol;
pub mod led;
mod performance;
mod power;
mod power_source;
mod profiles;
pub mod shutdown;
mod suspend;
pub mod util;

use std::{
    future::pending,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU8},
        Arc,
    },
    time::{Duration, Instant},
};

use dbus::{
    AquarisInterface, FanInterface, PerformanceInterface, PowerInterface, ProfileInterface,
};
use profiles::Profile;
use tailor_api::{ColorProfile, LedControllerMode};
use tokio::sync::mpsc;
use tuxedo_ioctl::hal::{IoInterface, IoctlResult};

use crate::{
    aquaris::AquarisRuntime,
    dbus::LedInterface,
    fancontrol::FanRuntime,
    led::{LedRuntime, LedRuntimeData},
    performance::PerformanceProfileRuntime,
    power::PowerRuntime,
    power_source::PowerSourceRuntime,
    profiles::SupportedFeatures,
};

const DBUS_NAME: &str = "com.tux.Tailor";
const TUXEDO_IO_DEVICE_FILE: &str = "/dev/tuxedo_io";
/// The driver might not be loaded yet if tailord starts early during boot.
const DRIVER_TIMEOUT: Duration = Duration::from_secs(10);
const DBUS_PATH: &str = "/com/tux/Tailor";

fn main() {
    if std::env::var_os("RUST_LOG").is_none() {
        std::env::set_var("RUST_LOG", "info");
    }

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        // Reporting a failed write panics if stderr is closed, which would
        // stop the fan control and prevent a clean shutdown.
        .log_internal_errors(false)
        .without_time()
        .init();

    tokio_uring::start(start_runtime());
}

/// Open the interface of the tuxedo_io driver, and wait for it if it isn't loaded yet.
async fn open_io_interface() -> IoctlResult<IoInterface> {
    let start = Instant::now();
    let mut waiting = false;
    loop {
        match IoInterface::new() {
            Err(_)
                if start.elapsed() < DRIVER_TIMEOUT
                    && !Path::new(TUXEDO_IO_DEVICE_FILE).exists() =>
            {
                if !waiting {
                    tracing::info!("Waiting for the tuxedo_io driver");
                    waiting = true;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            result => return result,
        }
    }
}

#[tracing::instrument]
async fn start_runtime() {
    tracing::info!("Starting tailord");

    // Setup shutdown
    let mut shutdown_receiver = shutdown::setup();

    let led_devices = tuxedo_sysfs::led::Collection::new()
        .await
        .map(|c| c.into_inner())
        .unwrap_or_default();

    let mut mode = LedControllerMode::Rgb;
    for device in &led_devices {
        if device.mode() == LedControllerMode::Monochrome {
            mode = LedControllerMode::Monochrome;
        }
    }
    Profile::init_if_necessary(SupportedFeatures { mode });
    let profile = Profile::load();

    let (device, _webcam, tdp) = match open_io_interface().await {
        Ok(interface) => {
            let IoInterface {
                device,
                webcam,
                tdp,
                module_version,
            } = interface;
            tracing::info!("Connected to Tuxedo ioctl interface with version {module_version}");
            (Some(device), webcam, tdp)
        }
        Err(err) => {
            tracing::warn!("No tuxedo ioctl interface available: {err}");
            (None, None, None)
        }
    };
    if let Some(device) = &device {
        shutdown::reset_fans_on_panic(device.clone());
    }

    // Set by the Aquaris runtime while the water cooler is connected and pumping.
    let water_cooling = Arc::new(AtomicBool::new(false));

    let mut fan_handles = Vec::new();
    let mut fan_runtimes = Vec::new();
    if let Some(device) = &device {
        let available_fans = device.get_number_fans();
        let fan_targets: Arc<[AtomicU8]> = (0..available_fans).map(|_| AtomicU8::new(0)).collect();
        let fan_temps: Arc<[AtomicU8]> = (0..available_fans).map(|_| AtomicU8::new(0)).collect();
        for fan_idx in 0..available_fans {
            let profile = profile
                .fans
                .get(fan_idx as usize)
                .cloned()
                .unwrap_or_default();
            let (handle, runtime) = FanRuntime::new(
                fan_idx,
                device.clone(),
                profile,
                fan_targets.clone(),
                fan_temps.clone(),
                water_cooling.clone(),
            );

            fan_handles.push(handle);
            fan_runtimes.push(runtime);
        }
    }

    let mut led_handles = Vec::new();
    let mut led_runtimes = Vec::new();
    for led_device in led_devices {
        let profile = profile
            .leds
            .iter()
            .find_map(|(info, profile)| {
                if info.device_name == led_device.device_name
                    && info.function == led_device.function
                {
                    Some(profile.clone())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| ColorProfile::default(led_device.mode()));

        let (handle, runtime) = LedRuntime::new(LedRuntimeData {
            controller: led_device,
            profile,
        });

        led_handles.push(handle);
        led_runtimes.push(runtime);
    }

    let (performance_profile_handle, performance_profile_runtime) = match device.clone() {
        Some(device) => {
            if let Ok(default_performance_profile) = device.get_default_odm_performance_profile() {
                let (handle, runtime) = PerformanceProfileRuntime::new(
                    device,
                    profile.performance_profile,
                    default_performance_profile,
                );
                (Some(handle), Some(runtime))
            } else {
                (None, None)
            }
        }
        None => (None, None),
    };

    let (power_handle, power_runtime) = PowerRuntime::new(tdp, profile.power).await;

    let (auto_profiles_sender, auto_profiles_receiver) = mpsc::channel(1);

    let profile_interface = ProfileInterface {
        led_handles: led_handles.clone(),
        fan_handles: fan_handles.clone(),
        performance_profile_handle: performance_profile_handle.clone(),
        power_handle: power_handle.clone(),
        auto_profiles_sender,
    };

    let led_interface = LedInterface {
        handles: led_handles,
    };

    let fan_interface = FanInterface {
        handles: fan_handles,
        device: device.clone(),
    };

    let performance_profile_interface = PerformanceInterface {
        handler: performance_profile_handle,
    };

    let power_interface = PowerInterface {
        handle: power_handle.clone(),
    };

    let (aquaris_handle, aquaris_runtime) = AquarisRuntime::new(water_cooling);
    let aquaris_command_sender = aquaris_handle.command_sender.clone();
    let aquaris_interface = AquarisInterface {
        handle: aquaris_handle,
    };

    tracing::debug!("Connecting to DBUS as {DBUS_NAME}");
    // Keep this connection until the end, otherwise the D-Bus interfaces disappear.
    let connection = zbus::connection::Builder::system()
        .unwrap()
        .name(DBUS_NAME)
        .unwrap()
        .serve_at(DBUS_PATH, led_interface)
        .unwrap()
        .serve_at(DBUS_PATH, fan_interface)
        .unwrap()
        .serve_at(DBUS_PATH, profile_interface)
        .unwrap()
        .serve_at(DBUS_PATH, performance_profile_interface)
        .unwrap()
        .serve_at(DBUS_PATH, power_interface)
        .unwrap()
        .serve_at(DBUS_PATH, aquaris_interface)
        .unwrap()
        .build()
        .await
        .unwrap();

    tracing::debug!("Starting suspend watcher runtime");
    tokio_uring::spawn(suspend::wait_for_suspend());

    tracing::debug!("Starting {} led runtime(s)", led_runtimes.len());
    for runtime in led_runtimes {
        tokio_uring::spawn(runtime.run());
    }

    tracing::debug!("Starting {} fans runtime(s)", fan_runtimes.len());
    for runtime in fan_runtimes {
        tokio_uring::spawn(runtime.run());
    }

    if let Some(performance_profile_runtime) = performance_profile_runtime {
        tracing::debug!("Starting performance profile runtime");
        tokio_uring::spawn(performance_profile_runtime.run());
    }

    tracing::debug!("Starting power runtime");
    tokio_uring::spawn(power_runtime.run());

    tracing::debug!("Starting power source runtime");
    let power_source_runtime =
        PowerSourceRuntime::new(connection.clone(), power_handle, auto_profiles_receiver);
    tokio_uring::spawn(power_source_runtime.run());

    tracing::debug!("Starting Aquaris runtime");
    tokio_uring::spawn(aquaris_runtime.run(connection.clone()));

    tracing::info!("Tailord started");
    tokio::select! {
        _ = pending() => {
            tracing::debug!("Pending main thread");
        }
        _ = shutdown_receiver.recv() => {
            tracing::info!("Shutting down, bye!");
            aquaris::shutdown(&aquaris_command_sender).await;
            // Hand fan control back to the firmware, otherwise the fans keep
            // running at the last speed set by tailord. The runtime is
            // single-threaded and there is no await between this and the exit, so no
            // fan runtime can set a speed afterwards.
            if let Some(device) = &device {
                if let Err(err) = device.set_fans_auto() {
                    tracing::error!("Failed to set fans to automatic mode: `{err}`");
                }
            }
            // Exit successfully, so systemd only restarts tailord after a crash.
            std::process::exit(0)
        }
    }
}
