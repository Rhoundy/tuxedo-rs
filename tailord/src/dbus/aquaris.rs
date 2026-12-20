use tailor_api::{AquarisInfo, AquarisSettings};
use tokio::sync::oneshot;
use zbus::{fdo, interface};

use crate::aquaris::{self, AquarisCommand, AquarisRuntimeHandle};

pub struct AquarisInterface {
    pub handle: AquarisRuntimeHandle,
}

impl AquarisInterface {
    async fn send_command(
        &self,
        command: impl FnOnce(oneshot::Sender<fdo::Result<()>>) -> AquarisCommand,
    ) -> fdo::Result<()> {
        let (sender, receiver) = oneshot::channel();
        self.handle
            .command_sender
            .send(command(sender))
            .await
            .map_err(|err| fdo::Error::Failed(err.to_string()))?;
        receiver
            .await
            .map_err(|err| fdo::Error::Failed(err.to_string()))?
    }
}

#[interface(name = "com.tux.Tailor.Aquaris")]
impl AquarisInterface {
    /// Search for the Aquaris, connect to it and apply the settings.
    /// This starts the pump (unless it's turned off), so the water tubes must be plugged in.
    /// If the connection is lost, tailord reconnects until `disconnect` is called.
    async fn connect(&self) -> fdo::Result<()> {
        self.send_command(AquarisCommand::Connect).await
    }

    /// Reset the Aquaris and disconnect from it.
    async fn disconnect(&self) -> fdo::Result<()> {
        self.send_command(AquarisCommand::Disconnect).await
    }

    /// Read the connection state and the settings.
    async fn get_info(&self) -> fdo::Result<String> {
        let info = AquarisInfo {
            state: *self.handle.state_receiver.borrow(),
            settings: self.handle.settings_sender.borrow().clone(),
        };
        serde_json::to_string(&info).map_err(|err| fdo::Error::Failed(err.to_string()))
    }

    /// Save the settings and apply them if the Aquaris is connected.
    async fn set_settings(&self, value: &str) -> fdo::Result<()> {
        let settings: AquarisSettings =
            serde_json::from_str(value).map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        settings.validate().map_err(fdo::Error::InvalidArgs)?;
        aquaris::save_settings(&settings).await?;
        self.handle.settings_sender.send_replace(settings);
        Ok(())
    }
}
