//! Files and images on their way to the other side.

use crate::{read_msg, server::open_stream, write_msg};
use anyhow::{bail, ensure, Context, Result};
use quinn::{Connection, RecvStream, SendStream};
use slip_proto::{File, Files, Opening, MAX_FILES};
use std::{
    any::Any,
    collections::VecDeque,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc},
    time::{Duration, SystemTime},
};
use tokio::sync::mpsc;

const PIECE: usize = 512 << 10;
/// Pieces waiting for the disk or the network.
const WAITING: usize = 4;

/// Called on a thread before it touches files. What it returns is dropped there afterward. The host on Windows, which
/// has the system's rights, gives them up in between.
pub type Enter = fn() -> Result<Box<dyn Any>>;

/// Nothing to give up.
pub fn as_is() -> Result<Box<dyn Any>> {
    Ok(Box::new(()))
}

async fn at_disk<T: Send + 'static>(enter: Enter, f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let _entered = enter()?;
        f()
    })
    .await?
}

/// What is to be sent, and where it is.
pub struct Listing {
    pub files: Files,
    from: Vec<PathBuf>,
    pub total: u64,
}

impl Listing {
    pub async fn look_up(paths: Vec<PathBuf>, dropped: bool, most: u64, enter: Enter) -> Result<Self> {
        at_disk(enter, move || Self::new(&paths, dropped, most)).await
    }

    /// Looks up everything in these files and folders. Refuses more than `most` bytes.
    pub fn new(paths: &[PathBuf], dropped: bool, most: u64) -> Result<Self> {
        let mut l = Self { files: Files { dropped, list: vec![] }, from: vec![], total: 0 };
        for p in paths {
            let name = p.file_name().with_context(|| format!("{} has no name", p.display()))?.to_string_lossy().into_owned();
            l.add(p, vec![name], most, true)?;
        }
        ensure!(!l.from.is_empty(), "there is nothing to send");
        Ok(l)
    }

    fn add(&mut self, p: &Path, path: Vec<String>, most: u64, named: bool) -> Result<()> {
        // A link that somebody picked stands for what it leads to. Others could lead anywhere, also in circles.
        let info = if named { fs::metadata(p) } else { fs::symlink_metadata(p) }.with_context(|| format!("cannot read {}", p.display()))?;
        if !info.is_dir() && !info.is_file() {
            return Ok(());
        }
        ensure!(self.from.len() < MAX_FILES, "these are more than {MAX_FILES} files");
        let size = info.is_file().then_some(info.len());
        self.total += size.unwrap_or(0);
        ensure!(self.total <= most, "these files are larger than {} MB", most >> 20);
        self.files.list.push(File { path: path.clone(), size });
        self.from.push(p.into());
        if info.is_dir() {
            ensure!(path.len() < 100, "{} has too many folders in each other", p.display());
            let mut inside: Vec<_> = fs::read_dir(p).with_context(|| format!("cannot read {}", p.display()))?.collect::<Result<_, _>>()?;
            inside.sort_by_key(fs::DirEntry::file_name);
            for e in inside {
                let mut path = path.clone();
                path.push(e.file_name().to_string_lossy().into_owned());
                self.add(&e.path(), path, most, false)?;
            }
        }
        Ok(())
    }
}

/// Ends a stream early when it is dropped, so that the other side does not take a part for the whole.
struct Whole(Option<SendStream>);
impl Drop for Whole {
    fn drop(&mut self) {
        if let Some(mut s) = self.0.take() {
            let _ = s.reset(1u32.into());
        }
    }
}

impl Whole {
    fn get(&mut self) -> &mut SendStream {
        self.0.as_mut().expect("there until it is dropped")
    }
}

async fn done(mut tx: Whole, mut rx: RecvStream) -> Result<()> {
    tx.get().finish()?;
    let answer = read_msg::<Result<(), String>>(&mut rx).await?.context("the other side did not say whether it worked")?;
    tx.0 = None;
    answer.map_err(anyhow::Error::msg)
}

/// Sends files, and returns once the other side has them. Dropping this ends it.
pub async fn send(conn: &Connection, l: Listing, sent: &AtomicU64, enter: Enter) -> Result<()> {
    let (tx, mut rx) = open_stream(conn).await?;
    let mut tx = Whole(Some(tx));
    write_msg(tx.get(), &Opening::Files(l.files.clone())).await?;
    let (pieces, mut next) = mpsc::channel::<Vec<u8>>(WAITING);
    let reading = at_disk(enter, move || {
        for (file, from) in l.files.list.iter().zip(&l.from) {
            let mut left = file.size.unwrap_or(0);
            if left == 0 {
                continue;
            }
            let name = || format!("cannot read {}", from.display());
            let mut f = fs::File::open(from).with_context(name)?;
            while left > 0 {
                let mut buf = vec![0; PIECE.min(left.try_into().unwrap_or(PIECE))];
                f.read_exact(&mut buf).with_context(name)?;
                left -= buf.len() as u64;
                if pieces.blocking_send(buf).is_err() {
                    return Ok(());
                }
            }
        }
        Ok(())
    });
    let writing = async {
        while let Some(piece) = next.recv().await {
            for part in piece.chunks(64 << 10) {
                if let Err(e) = tx.get().write_all(part).await {
                    // The other side may have said why it wants no more.
                    if let Ok(Some(Err(why))) = read_msg::<Result<(), String>>(&mut rx).await {
                        bail!("{why}");
                    }
                    return Err(e.into());
                }
                sent.fetch_add(part.len() as u64, Relaxed);
            }
        }
        Ok(())
    };
    tokio::try_join!(reading, writing)?;
    done(tx, rx).await
}

/// Sends an image that was copied.
pub async fn send_image(conn: &Connection, png: &[u8]) -> Result<()> {
    let (tx, rx) = open_stream(conn).await?;
    let mut tx = Whole(Some(tx));
    write_msg(tx.get(), &Opening::Image).await?;
    tx.get().write_all(png).await?;
    done(tx, rx).await
}

/// How to name several files to a person.
pub fn title(files: &Files) -> String {
    let mut tops = files.list.iter().filter(|f| f.path.len() == 1).filter_map(|f| f.path.first());
    let first: String = tops.next().map(|n| n.chars().filter(|c| !c.is_control()).take(80).collect()).unwrap_or_default();
    match tops.count() {
        0 => first,
        1 => format!("{first} and 1 more"),
        n => format!("{first} and {n} more"),
    }
}

/// Tells the sender how it went.
pub async fn answer<T>(tx: &mut SendStream, r: &Result<T>) {
    let _ = write_msg(tx, &r.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))).await;
    let _ = tx.finish();
}

/// Reads an image to its end.
pub async fn receive_image(rx: &mut RecvStream) -> Result<Vec<u8>> {
    let png = rx.read_to_end(slip_proto::MAX_IMAGE).await.context("the image did not arrive")?;
    ensure!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "this is no PNG image");
    Ok(png)
}

/// A name that this system can use, and that leads nowhere else. `None` if nothing is left of it.
pub fn safe_name(name: &str, windows: bool) -> Option<String> {
    let bad = |c: char| c == '/' || c.is_control() || windows && r#"<>:"\|?*"#.contains(c);
    let mut n: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    if windows {
        n.truncate(n.trim_end_matches(['.', ' ']).len());
        let base = n.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let numbered = |p: &str| base.strip_prefix(p).is_some_and(|r| r.chars().count() == 1 && r.chars().all(|c| "123456789¹²³".contains(c)));
        if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&base.as_str()) || numbered("COM") || numbered("LPT") {
            n.insert(0, '_');
        }
    }
    (!n.is_empty() && n != "." && n != "..").then_some(n)
}

/// Checks a list from the other side, and gives everything a name for this one.
pub fn places(files: &Files, windows: bool) -> Result<Vec<PathBuf>> {
    ensure!(!files.list.is_empty() && files.list.len() <= MAX_FILES, "bad list of files");
    let place = |f: &File| {
        ensure!(!f.path.is_empty() && f.path.len() <= 100, "bad name of a file");
        f.path.iter().map(|n| safe_name(n, windows).context("bad name of a file")).collect::<Result<PathBuf>>()
    };
    files.list.iter().map(place).collect()
}

/// A folder that goes away with everything in it, unless it was kept.
struct Unfinished(PathBuf);
impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A new folder that only this user can look into.
fn private(at: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(at)
}

/// Writes files that arrive to a folder. They only show up there once all have arrived, under new names if theirs are
/// taken. Returns where the files and folders at the top of the list are.
pub async fn receive(
    rx: &mut RecvStream, files: Files, into: impl FnOnce() -> Result<PathBuf> + Send + 'static, got: &AtomicU64, enter: Enter,
) -> Result<Vec<PathBuf>> {
    let mut left = files.list.iter().try_fold(0u64, |a, f| a.checked_add(f.size.unwrap_or(0))).context("bad list of files")?;
    ensure!(files.dropped || left <= slip_proto::MAX_COPIED, "these files are too large to copy");
    let (pieces, next) = mpsc::channel(WAITING);
    let writing = at_disk(enter, move || write(&files, &into()?, next));
    let reading = async move {
        while left > 0 {
            let mut buf = vec![0; PIECE.min(left.try_into().unwrap_or(PIECE))];
            let mut full = 0;
            while full < buf.len() {
                let n = rx.read(&mut buf[full..]).await.context("the transfer was ended")?.context("the transfer ended early")?;
                full += n;
                got.fetch_add(n as u64, Relaxed);
            }
            left -= full as u64;
            if pieces.send(buf).await.is_err() {
                // The other task says why.
                return Ok(());
            }
        }
        ensure!(rx.read(&mut [0]).await.context("the transfer was ended")?.is_none(), "there is more than was announced");
        // Nothing in it: that was all, and it is what was sent.
        let _ = pieces.send(vec![]).await;
        Ok(())
    };
    Ok(tokio::try_join!(writing, reading)?.0)
}

fn write(files: &Files, into: &Path, mut pieces: mpsc::Receiver<Vec<u8>>) -> Result<Vec<PathBuf>> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let places = places(files, cfg!(windows))?;
    fs::create_dir_all(into).with_context(|| format!("cannot use the folder {}", into.display()))?;
    let part = into.join(format!(".slipstream-{}-{}", unique(), NEXT.fetch_add(1, Relaxed)));
    private(&part).with_context(|| format!("cannot write to {}", into.display()))?;
    let part = Unfinished(part);
    let mut piece: VecDeque<u8> = VecDeque::new();
    for (f, place) in files.list.iter().zip(&places) {
        let (to, name) = (part.0.join(place), || format!("cannot write {}", place.display()));
        let Some(mut left) = f.size else {
            fs::create_dir(&to).with_context(name)?;
            continue;
        };
        let mut out = fs::File::create_new(&to).with_context(name)?;
        while left > 0 {
            if piece.is_empty() {
                piece = pieces.blocking_recv().context("the transfer was ended")?.into();
            }
            let some = piece.as_slices().0;
            let n = some.len().min(left.try_into().unwrap_or(usize::MAX));
            out.write_all(&some[..n]).with_context(name)?;
            piece.drain(..n);
            left -= n as u64;
        }
    }
    ensure!(piece.is_empty() && pieces.blocking_recv().is_some_and(|p| p.is_empty()), "the transfer was ended");
    let tops = places.iter().filter(|p| p.components().count() == 1);
    tops.map(|p| {
        let to = free_name(into, p);
        // Virus scanners look into new files, and then these cannot be moved for a moment.
        let mut tries = 0;
        while let Err(e) = fs::rename(part.0.join(p), &to) {
            tries += 1;
            if tries == 20 || !cfg!(windows) {
                return Err(e).with_context(|| format!("cannot write {}", to.display()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(to)
    }).collect()
}

fn unique() -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{}-{now}", std::process::id())
}

/// Where copied files from the other side are, for as long as someone may want to paste them.
#[derive(Clone, Default)]
pub struct Shelf(Arc<std::sync::Mutex<VecDeque<PathBuf>>>);

impl Shelf {
    /// A new folder in this one, which only holds such. The one before the last goes away, and so do those that were
    /// forgotten a day ago.
    pub fn place(&self, all: &Path) -> Result<PathBuf> {
        fs::create_dir_all(all).with_context(|| format!("cannot use the folder {}", all.display()))?;
        let old = |e: &fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(86400)));
        fs::read_dir(all)?.flatten().filter(old).for_each(|e| drop(fs::remove_dir_all(e.path())));
        let new = all.join(unique());
        private(&new)?;
        let mut mine = self.0.lock().unwrap_or_else(|e| e.into_inner());
        mine.push_back(new.clone());
        while mine.len() > 2 {
            mine.pop_front().map(fs::remove_dir_all);
        }
        Ok(new)
    }
}

/// The folder for a [`Shelf`] on Linux and macOS, and what Windows names in the environment.
pub fn cache_folder() -> Result<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_vendor = "apple") {
        var("HOME").map(|h| h.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    Ok(base.context("this user has no folder for temporary files")?.join("slipstream").join("copied"))
}

/// The first of "a.txt", "a (2).txt", "a (3).txt"... that is not there yet.
pub fn free_name(folder: &Path, name: &Path) -> PathBuf {
    let text = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ext) = (text(name.file_stem()), name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
    let taken = |p: &PathBuf| fs::symlink_metadata(p).is_ok();
    std::iter::once(folder.join(name)).chain((2..).map(|i| folder.join(format!("{stem} ({i}){ext}")))).find(|p| !taken(p)).expect("endless")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_outside_cannot_lead_elsewhere() {
        let ok = |n: &str, w| safe_name(n, w);
        for w in [false, true] {
            assert_eq!([ok("", w), ok(".", w), ok("..", w)], [None, None, None]);
            assert_eq!(ok("../../etc/passwd", w).unwrap(), ".._.._etc_passwd");
            assert_eq!(ok("a\nb\0", w).unwrap(), "a_b_");
            assert_eq!(ok(".bashrc", w).unwrap(), ".bashrc");
        }
        assert_eq!(ok("a:b\\c", false).unwrap(), "a:b\\c");
        assert_eq!(ok("C:\\x", true).unwrap(), "C__x");
        assert_eq!(ok("a.txt:evil", true).unwrap(), "a.txt_evil");
        assert_eq!([ok("nul.txt", true), ok("Com1", true), ok("com10", true), ok("lpt²", true)].map(Option::unwrap), ["_nul.txt", "_Com1", "com10", "_lpt²"]);
        assert_eq!([ok("end. .", true), ok("... ", true)], [Some("end".into()), None]);
        let list = |path: &[&str]| Files { dropped: false, list: vec![File { path: path.iter().map(ToString::to_string).collect(), size: Some(1) }] };
        assert!(places(&list(&[]), false).is_err() && places(&list(&["a", "..", "b"]), false).is_err());
        assert_eq!(places(&list(&["a", "/b"]), false).unwrap(), [PathBuf::from("a/_b")]);
    }
}

