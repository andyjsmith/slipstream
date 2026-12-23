//! Makes the desktop open connection files and slip:// links with this program. An AppImage has no installer to do it.

use anyhow::{Context, Result};
use std::{env, fs, path::{Path, PathBuf}, process::Command};

const ENTRY: &str = include_str!("../../../packaging/slip-viewer.desktop");
const KIND: &str = include_str!("../../../packaging/slip-viewer.xml");
const ICON: &[u8] = include_bytes!("../../../packaging/icon.png");

fn folder() -> Result<PathBuf> {
    let var = |n: &str| env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share"))).context("there is no home folder")
}

fn files(data: &Path) -> [PathBuf; 3] {
    ["applications/slip-viewer.desktop", "mime/packages/slip-viewer.xml", "icons/hicolor/512x512/apps/slip-viewer.png"].map(|f| data.join(f))
}

/// A path as the command of a desktop entry: first quoted, then written as a value, where a backslash counts again.
fn quoted(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out.replace('\\', "\\\\")
}

fn entry(program: &str) -> String {
    ENTRY.replace("Exec=slip-viewer ", &format!("Exec={} ", quoted(program)))
}

/// Desktops that do without these programs look at the files themselves.
fn refresh(data: &Path) {
    let run = |program: &str, args: &[&std::ffi::OsStr]| {
        let _ = Command::new(program).args(args).output();
    };
    run("update-mime-database", &[data.join("mime").as_ref()]);
    run("update-desktop-database", &[data.join("applications").as_ref()]);
}

pub fn add() -> Result<()> {
    // An AppImage's program is only there while it runs. The variable names the file that stays.
    let me = env::var_os("APPIMAGE").map(PathBuf::from).map_or_else(env::current_exe, Ok)?;
    let me = me.to_str().context("the path to this program is not text")?;
    let data = folder()?;
    let text = entry(me);
    for (file, content) in files(&data).iter().zip([text.as_bytes(), KIND.as_bytes(), ICON]) {
        let write = || fs::create_dir_all(file.parent().unwrap_or(&data)).and_then(|()| fs::write(file, content));
        write().with_context(|| format!("cannot write {}", file.display()))?;
    }
    refresh(&data);
    println!("Connection files and slip:// links open with {me}. Run this again if you move it.");
    Ok(())
}

pub fn remove() -> Result<()> {
    let data = folder()?;
    for file in files(&data) {
        match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).with_context(|| format!("cannot remove {}", file.display())),
            _ => {}
        }
    }
    refresh(&data);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_named_wherever_it_is() {
        assert!(entry("/opt/a b/x").contains("\nExec=\"/opt/a b/x\" %u\n"));
        assert_eq!(quoted("/a$b%c"), "\"/a\\\\$b%%c\"");
    }
}
