use std::io;

use crate::sysfs_util::{read_to_string, rw_file, write_int};

const CTGP_OFFSET_PATH: &str = "/sys/devices/platform/tuxedo_nvidia_power_ctrl/ctgp_offset";

/// A type that manages the cTGP offset provided by the
/// tuxedo_nb02_nvidia_power_ctrl driver.
///
/// The offset is the power in W the GPU is allowed to use
/// in addition to its default power limit.
pub struct CtgpOffset {
    ctgp_offset_file: tokio_uring::fs::File,
}

impl CtgpOffset {
    pub async fn new() -> Result<Option<Self>, io::Error> {
        match rw_file(CTGP_OFFSET_PATH).await {
            Ok(ctgp_offset_file) => Ok(Some(Self { ctgp_offset_file })),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub async fn get_offset(&mut self) -> Result<u8, io::Error> {
        read_to_string(&mut self.ctgp_offset_file)
            .await?
            .trim()
            .parse()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    /// The driver doesn't check the value, so make sure that
    /// the GPU supports it before calling this method.
    pub async fn set_offset(&mut self, offset: u8) -> Result<(), io::Error> {
        write_int(&mut self.ctgp_offset_file, offset.into()).await
    }
}
