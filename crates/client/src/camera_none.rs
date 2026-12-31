//! Systems whose cameras this program does not know.

use super::Native;
use anyhow::{bail, Result};

pub fn list() -> Vec<String> {
    vec![]
}

pub fn look(_: &str) -> Result<Vec<Native>> {
    bail!("cameras do not work on this system yet")
}

pub fn film(_: &str, _: &Native, _: &mut dyn FnMut(&[u8]), _: &dyn Fn() -> bool) -> Result<()> {
    bail!("cameras do not work on this system yet")
}
