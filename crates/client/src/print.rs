//! Documents printed on the remote desktop.

use anyhow::Result;
use std::{io::Write, path::PathBuf};

/// Where they go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum To {
    #[default]
    Nowhere,
    /// This computer's default printer.
    Printer,
    /// The program that shows PDF files, where one can choose a printer.
    Viewer,
}

impl To {
    pub const ALL: [Self; 3] = [Self::Nowhere, Self::Printer, Self::Viewer];

    pub fn name(self) -> &'static str {
        match self {
            Self::Nowhere => "off",
            Self::Printer => "printer",
            Self::Viewer => "open",
        }
    }
}

impl std::str::FromStr for To {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|t| t.name() == s).ok_or_else(|| "off, printer or open".into())
    }
}

/// A new file that only this user can read, with a name made from the title.
fn save(title: &str, pdf: &[u8]) -> Result<PathBuf> {
    let name: String = title.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).take(60).collect();
    let name = match name.trim() {
        "" => "Document",
        n => n,
    };
    let folder = std::env::temp_dir();
    let mut n = std::process::id() as u64 * 1000;
    loop {
        n += 1;
        let path = folder.join(format!("{name} {n}.pdf"));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        match o.open(&path) {
            Ok(mut f) => {
                f.write_all(pdf)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Prints or shows a PDF file. Returns what was done, in a word for the user.
pub fn print(title: &str, pdf: &[u8], to: To) -> Result<&'static str> {
    let path = save(title, pdf)?;
    if to == To::Viewer {
        // It has to stay there: nobody tells when it was closed.
        system::open(&path)?;
        return Ok("Opened");
    }
    let done = system::print(title, &path);
    let _ = std::fs::remove_file(&path);
    done.map(|()| "Printed")
}

#[cfg(not(windows))]
mod system {
    use anyhow::{bail, Context, Result};
    use std::{path::Path, process::{Command, Stdio}};

    pub fn open(file: &Path) -> Result<()> {
        let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let mut c = Command::new(program).arg(file).stdin(Stdio::null()).spawn().with_context(|| format!("run {program}"))?;
        // It may go on until the document is closed.
        std::thread::spawn(move || c.wait());
        Ok(())
    }

    pub fn print(title: &str, file: &Path) -> Result<()> {
        let mut c = Command::new("lp");
        let o = c.arg("-t").arg(title).arg("--").arg(file).stdin(Stdio::null()).output().context("this computer has no printing system (lp)")?;
        if !o.status.success() {
            bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(())
    }
}

#[cfg(windows)]
#[path = "print_windows.rs"]
mod system;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_get_harmless_names() {
        let a = save("../../etc: a \"report\"\n", b"%PDF-").unwrap();
        let b = save("", b"%PDF-").unwrap();
        assert_eq!(a.parent(), Some(std::env::temp_dir().as_path()));
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("______etc_ a _report__ "), "{a:?}");
        assert!(b.file_name().unwrap().to_string_lossy().starts_with("Document "));
        assert_eq!(std::fs::read(&b).unwrap(), b"%PDF-");
        [a, b].iter().for_each(|p| std::fs::remove_file(p).unwrap());
    }

    #[test]
    fn choices_have_names() {
        assert!(To::ALL.iter().all(|t| t.name().parse() == Ok(*t)));
        assert!("fax".parse::<To>().is_err());
    }
}
