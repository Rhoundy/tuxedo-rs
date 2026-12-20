use zbus::{fdo, proxy};

#[proxy(
    interface = "com.tux.Tailor.Power",
    default_service = "com.tux.Tailor",
    default_path = "/com/tux/Tailor"
)]
pub trait Power {
    /// Read the current power settings and their limits.
    async fn get_info(&self) -> fdo::Result<String>;
}
