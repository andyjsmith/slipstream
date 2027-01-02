//! macOS lets only signed drivers add USB devices, and cameras too, so there are none yet.

use crate::usb_camera::Camera;
use anyhow::{bail, Result};
use slip_net::quinn::{RecvStream, SendStream};
use slip_proto::{CameraMode, UsbDevice};

pub fn camera(_: &Camera, _: &[CameraMode]) -> Result<()> {
    bail!("not available on macOS")
}

pub fn possible() -> bool {
    false
}

pub async fn serve(_: UsbDevice, _: SendStream, _: RecvStream) -> Result<()> {
    bail!("not available on macOS")
}
