use std::sync::Arc;

use futures::StreamExt;
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
use signal_hook_tokio::Signals;
use tokio::sync::broadcast;
use tuxedo_ioctl::hal::traits::HardwareDevice;

/// If tailord panics, give the fan control back to the firmware and end the process,
/// so the fans don't stay at the last speed. systemd starts tailord again.
pub fn reset_fans_on_panic(device: Arc<dyn HardwareDevice>) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        if let Err(err) = device.set_fans_auto() {
            tracing::error!("Failed to set fans to automatic mode: `{err}`");
        }
        std::process::abort();
    }));
}

pub fn setup() -> broadcast::Receiver<()> {
    // Setup shutdown
    let (shutdown_sender, shutdown_receiver) = broadcast::channel(1);

    // SIGHUP is sent if the terminal running tailord is closed.
    let signals = Signals::new([SIGTERM, SIGINT, SIGQUIT, SIGHUP]).unwrap();
    tracing::debug!("Starting signal handler runtime");
    tokio_uring::spawn(handle_signals(signals, shutdown_sender));

    shutdown_receiver
}

#[tracing::instrument(skip(signals))]
async fn handle_signals(mut signals: Signals, shutdown_sender: broadcast::Sender<()>) {
    tracing::debug!("Waiting for signals");
    while let Some(signal) = signals.next().await {
        tracing::debug!("Caught signal {signal}");
        match signal {
            SIGTERM | SIGINT | SIGQUIT | SIGHUP => {
                // It's ok to panic here if a send error occurs.
                // The application is terminated anyway and
                // an error at this point can't be recovered.
                tracing::info!("Received a shutdown signal");
                shutdown_sender.send(()).unwrap();
            }
            _ => unreachable!(),
        }
    }
}
