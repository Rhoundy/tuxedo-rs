use tokio::sync::oneshot;
use zbus::{fdo, interface};

use crate::power::PowerRuntimeHandle;

pub struct PowerInterface {
    pub handle: PowerRuntimeHandle,
}

#[interface(name = "com.tux.Tailor.Power")]
impl PowerInterface {
    /// Read the current power settings and their limits.
    async fn get_info(&self) -> fdo::Result<String> {
        let (sender, receiver) = oneshot::channel();
        self.handle
            .info_sender
            .send(sender)
            .await
            .map_err(|err| fdo::Error::Failed(err.to_string()))?;
        let info = receiver
            .await
            .map_err(|err| fdo::Error::Failed(err.to_string()))?;
        serde_json::to_string(&info).map_err(|err| fdo::Error::Failed(err.to_string()))
    }
}
