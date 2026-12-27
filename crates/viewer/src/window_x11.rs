//! Puts pictures into a window of an X server on the same computer, through memory that both can see. Without a GPU, drivers
//! send every picture through a socket instead, all of it, even if hardly anything changed.

use crate::layout::Area;
use anyhow::{ensure, Context, Result};
use std::os::fd::{FromRawFd, OwnedFd};
use x11rb::{
    connection::Connection,
    protocol::{shm::ConnectionExt as _, xproto::{ConnectionExt as _, CreateGCAux, GetInputFocusReply, ImageFormat, ImageOrder}},
    rust_connection::RustConnection,
};

pub struct Window {
    conn: RustConnection,
    window: u32,
    gc: u32,
    depth: u8,
    memory: Option<Memory>,
    /// The server may still read the last picture.
    busy: bool,
}

struct Memory {
    seg: u32,
    map: *mut u8,
    len: usize,
}

// SAFETY: the mapping belongs to this value alone, and any thread may use it.
unsafe impl Send for Memory {}

impl Memory {
    fn new(conn: &RustConnection, len: usize) -> Result<Self> {
        // SAFETY: an anonymous file of `len` bytes is created, checked and mapped; Drop unmaps it.
        unsafe {
            let fd = libc::memfd_create(c"slip-viewer".as_ptr(), libc::MFD_CLOEXEC);
            ensure!(fd >= 0, "cannot create shared memory");
            let file = std::fs::File::from(OwnedFd::from_raw_fd(fd));
            file.set_len(len as u64)?;
            let map = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0);
            ensure!(map != libc::MAP_FAILED, "cannot map shared memory");
            let memory = Self { seg: conn.generate_id()?, map: map.cast(), len };
            conn.shm_attach_fd(memory.seg, OwnedFd::from(file), true)?.check()?;
            Ok(memory)
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly what new() mapped.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

impl Window {
    /// Fails where this does not work, such as with a server on another computer.
    pub fn new(window: u32) -> Result<Self> {
        let (conn, _) = x11rb::connect(None)?;
        ensure!(conn.setup().image_byte_order == ImageOrder::LSB_FIRST, "another byte order");
        let version = conn.shm_query_version()?.reply()?;
        ensure!((version.major_version, version.minor_version) >= (1, 2), "the X server cannot share memory");
        let (depth, visual) = (conn.get_geometry(window)?.reply()?.depth, conn.get_window_attributes(window)?.reply()?.visual);
        let format = conn.setup().pixmap_formats.iter().find(|f| f.depth == depth).context("no pixel format")?;
        let visuals = || conn.setup().roots.iter().flat_map(|r| &r.allowed_depths).flat_map(|d| &d.visuals);
        let colors = visuals().find(|v| v.visual_id == visual).context("no color format")?;
        let usual = (colors.red_mask, colors.green_mask, colors.blue_mask) == (0xff_0000, 0xff00, 0xff);
        ensure!(format.bits_per_pixel == 32 && usual && matches!(depth, 24 | 32), "another pixel format");
        let gc = conn.generate_id()?;
        conn.create_gc(gc, window, &CreateGCAux::new().graphics_exposures(0))?.check()?;
        // A server elsewhere has the extension too, but not the memory.
        let probe = Memory::new(&conn, 4096)?;
        conn.shm_detach(probe.seg)?;
        Ok(Self { conn, window, gc, depth, memory: None, busy: false })
    }

    /// Shows these areas of a picture as large as the window, whose rows are `stride` bytes long.
    pub fn show(&mut self, picture: &[u8], stride: usize, areas: &[Area]) -> Result<()> {
        if std::mem::take(&mut self.busy) {
            self.wait()?;
        }
        if self.memory.as_ref().is_none_or(|m| m.len != picture.len()) {
            if let Some(old) = self.memory.take() {
                self.conn.shm_detach(old.seg)?;
            }
            self.memory = Some(Memory::new(&self.conn, picture.len())?);
        }
        let m = self.memory.as_ref().context("no memory")?;
        // SAFETY: this is the whole mapping. The server only reads it, and has finished with the last picture.
        let to = unsafe { std::slice::from_raw_parts_mut(m.map, m.len) };
        for a in areas {
            let (x, len) = (a.x as usize * 4, a.w as usize * 4);
            for y in a.y as usize..(a.y + a.h) as usize {
                to[y * stride + x..][..len].copy_from_slice(&picture[y * stride + x..][..len]);
            }
            self.conn.shm_put_image(
                self.window, self.gc, (stride / 4) as u16, (m.len / stride) as u16, a.x as u16, a.y as u16, a.w as u16, a.h as u16,
                a.x as i16, a.y as i16, self.depth, ImageFormat::Z_PIXMAP.into(), false, m.seg, 0,
            )?;
        }
        self.conn.flush()?;
        self.busy = true;
        Ok(())
    }

    /// Waits until the server has done all that it was asked for.
    fn wait(&self) -> Result<()> {
        let _: GetInputFocusReply = self.conn.get_input_focus()?.reply()?;
        // A window that is just closing gives errors, which do not matter.
        while self.conn.poll_for_event()?.is_some() {}
        Ok(())
    }
}
