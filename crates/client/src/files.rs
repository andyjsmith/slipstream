//! Small files kept for the person at the computer, shared by everything that shows remote desktops.

use std::path::PathBuf;

/// Where the files are.
fn folder() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_vendor = "apple") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    Some(base?.join("slip-viewer"))
}

pub fn read(name: &str) -> Option<String> {
    std::fs::read_to_string(folder()?.join(name)).ok()
}

/// Replaces a file as a whole, so that a crash in between leaves the old one.
pub fn write(name: &str, text: &str) {
    let Some(folder) = folder() else { return };
    let write = || {
        std::fs::create_dir_all(&folder)?;
        let new = folder.join(format!("{name}.{}.new", std::process::id()));
        std::fs::write(&new, text)?;
        std::fs::rename(&new, folder.join(name))
    };
    if let Err(e) = write() {
        eprintln!("{name} was not saved to {}: {e}", folder.display());
    }
}
