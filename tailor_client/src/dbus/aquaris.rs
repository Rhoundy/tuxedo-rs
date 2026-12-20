use zbus::{fdo, proxy};

#[proxy(
    interface = "com.tux.Tailor.Aquaris",
    default_service = "com.tux.Tailor",
    default_path = "/com/tux/Tailor"
)]
pub trait Aquaris {
    /// Search for the Aquaris, connect to it and apply the settings.
    async fn connect(&self) -> fdo::Result<()>;

    /// Reset the Aquaris and disconnect from it.
    async fn disconnect(&self) -> fdo::Result<()>;

    /// Read the connection state and the settings.
    async fn get_info(&self) -> fdo::Result<String>;

    /// Save the settings and apply them if the Aquaris is connected.
    async fn set_settings(&self, value: &str) -> fdo::Result<()>;
}
