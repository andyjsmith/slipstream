//! Stands between GNOME or Cinnamon and OpenGL for the few functions that matter here. Both ask for each by name.

use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    sync::{
        atomic::{AtomicPtr, Ordering::Relaxed},
        Mutex, MutexGuard,
    },
};

const DEPTH_TEST: c_uint = 0x0B71;
const DEPTH_WRITEMASK: c_uint = 0x0B72;
const STENCIL_TEST: c_uint = 0x0B90;
const STENCIL_WRITEMASK: c_uint = 0x0B98;
const SCISSOR_TEST: c_uint = 0x0C11;
const DEPTH_BIT: c_uint = 0x0100;
const STENCIL_BIT: c_uint = 0x0400;
const DEPTH: c_uint = 0x8D00;
const STENCIL: c_uint = 0x8D20;
const DEPTH_STENCIL: c_uint = 0x821A;
const READ_FRAMEBUFFER: c_uint = 0x8CA8;
const FRAMEBUFFER: c_uint = 0x8D40;
const RENDERBUFFER: c_uint = 0x8D41;
const ARRAY_BUFFER: c_uint = 0x8892;
const ELEMENT_ARRAY_BUFFER: c_uint = 0x8893;
const ELEMENT_ARRAY_BUFFER_BINDING: c_uint = 0x8895;
const COPY_READ_BUFFER: c_uint = 0x8F36;
const FRAGMENT_SHADER: c_uint = 0x8B30;
const LINK_STATUS: c_uint = 0x8B82;
const ACTIVE_ATTRIBUTES: c_uint = 0x8B89;
const UNSIGNED_BYTE: c_uint = 0x1401;
const UNSIGNED_SHORT: c_uint = 0x1403;
const FLOAT: c_uint = 0x1406;
/// With more corners than this, finding out about their colours costs more than it may save.
const MAX_CORNERS: usize = 4096;

#[derive(Default)]
struct State {
    /// The buffers held back: framebuffer, then what they would be attached as.
    held: HashMap<c_uint, Held>,
    bound: c_uint,
    depth: bool,
    stencil: bool,
    /// The twins of fragment shaders.
    shaders: HashMap<c_uint, String>,
    programs: HashMap<c_uint, Program>,
    /// The program GNOME chose, and the one in use.
    program: c_uint,
    used: c_uint,
    vertices: c_uint,
    inputs: HashMap<c_uint, Input>,
}

#[derive(Default)]
struct Program {
    shaders: Vec<c_uint>,
    twin: Option<Twin>,
}

struct Twin {
    program: c_uint,
    /// Where the twin takes its colour, and where the original does.
    setting: c_int,
    input: c_uint,
    colour: [f32; 4],
    /// The same settings have other numbers in the twin.
    settings: HashMap<c_int, c_int>,
}

/// Where a program's input for each corner comes from.
#[derive(Clone, Copy)]
struct Input {
    from_buffer: bool,
    same: [f32; 4],
    buffer: c_uint,
    size: c_int,
    kind: c_uint,
    stride: usize,
    at: usize,
}

#[derive(Default)]
struct Held {
    buffers: Vec<(c_uint, c_uint)>,
    attached: bool,
    /// What should have been cleared while they were away.
    clear: c_uint,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_default();
    g
}

macro_rules! real {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        $(#[allow(non_snake_case)]
        fn $name() -> unsafe extern "C" fn($($arg),*) $(-> $ret)? {
            static REAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
            let mut p = REAL.load(Relaxed);
            if p.is_null() {
                p = lookup(concat!(stringify!($name), "\0"));
                REAL.store(p, Relaxed);
            }
            // SAFETY: OpenGL's own function of this name, which has this form.
            unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }
        })*
    };
}

real! {
    glBindFramebuffer(c_uint, c_uint);
    glFramebufferRenderbuffer(c_uint, c_uint, c_uint, c_uint);
    glGetFramebufferAttachmentParameteriv(c_uint, c_uint, c_uint, *mut c_int);
    glDeleteFramebuffers(c_int, *const c_uint);
    glEnable(c_uint);
    glDisable(c_uint);
    glIsEnabled(c_uint) -> u8;
    glGetIntegerv(c_uint, *mut c_int);
    glDepthMask(u8);
    glStencilMask(c_uint);
    glClear(c_uint);
    glShaderSource(c_uint, c_int, *const *const c_char, *const c_int);
    glCreateShader(c_uint) -> c_uint;
    glCompileShader(c_uint);
    glDeleteShader(c_uint);
    glCreateProgram() -> c_uint;
    glAttachShader(c_uint, c_uint);
    glLinkProgram(c_uint);
    glUseProgram(c_uint);
    glDeleteProgram(c_uint);
    glGetProgramiv(c_uint, c_uint, *mut c_int);
    glGetActiveAttrib(c_uint, c_uint, c_int, *mut c_int, *mut c_int, *mut c_uint, *mut c_char);
    glGetAttribLocation(c_uint, *const c_char) -> c_int;
    glBindAttribLocation(c_uint, c_uint, *const c_char);
    glGetUniformLocation(c_uint, *const c_char) -> c_int;
    glBindBuffer(c_uint, c_uint);
    glMapBufferRange(c_uint, isize, isize, c_uint) -> *const u8;
    glUnmapBuffer(c_uint) -> u8;
    glVertexAttribPointer(c_uint, c_int, c_uint, u8, c_int, *const c_void);
    glEnableVertexAttribArray(c_uint);
    glDisableVertexAttribArray(c_uint);
    glVertexAttrib4f(c_uint, f32, f32, f32, f32);
    glDrawArrays(c_uint, c_int, c_int);
    glDrawElements(c_uint, c_int, c_uint, *const c_void);
    glProgramUniform4f(c_uint, c_int, f32, f32, f32, f32);
}

type Lookup = unsafe extern "C" fn(*const c_char) -> *mut c_void;

fn lookup(name: &str) -> *mut c_void {
    // SAFETY: finds the next eglGetProcAddress after ours, which has this form; `name` ends in a zero.
    unsafe {
        let next = libc::dlsym(libc::RTLD_NEXT, c"eglGetProcAddress".as_ptr());
        if next.is_null() {
            return next;
        }
        std::mem::transmute::<*mut c_void, Lookup>(next)(name.as_ptr().cast())
    }
}

/// # Safety
/// `name` must be a C string, as OpenGL asks for.
#[no_mangle]
pub unsafe extern "C" fn eglGetProcAddress(name: *const c_char) -> *mut c_void {
    let name = CStr::from_ptr(name);
    let theirs = lookup(std::str::from_utf8_unchecked(name.to_bytes_with_nul()));
    if theirs.is_null() { theirs } else { ours(name.to_bytes()).unwrap_or(theirs) }
}

static GLX_FINDS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static GLX_CHOOSES: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Cinnamon goes by way of X11, and takes OpenGL's functions from its library by name, or from the function that finds more.
///
/// # Safety
/// As in GLib: `name` is a C string and `symbol` a place for the result.
#[no_mangle]
pub unsafe extern "C" fn g_module_symbol(module: *mut c_void, name: *const c_char, symbol: *mut *mut c_void) -> c_int {
    type Find = unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void) -> c_int;
    let next = libc::dlsym(libc::RTLD_NEXT, c"g_module_symbol".as_ptr());
    if next.is_null() {
        return 0;
    }
    let found = std::mem::transmute::<*mut c_void, Find>(next)(module, name, symbol);
    if found != 0 && !name.is_null() && !(*symbol).is_null() {
        *symbol = instead(CStr::from_ptr(name), *symbol);
    }
    found
}

/// What Cinnamon gets for this function of GLX or OpenGL.
unsafe fn instead(name: &CStr, theirs: *mut c_void) -> *mut c_void {
    match name.to_bytes() {
        b"glXGetProcAddress" | b"glXGetProcAddressARB" => {
            GLX_FINDS.store(theirs, Relaxed);
            glx_find as *mut c_void
        }
        b"glXChooseFBConfig" => {
            GLX_CHOOSES.store(theirs, Relaxed);
            glx_choose as *mut c_void
        }
        n => ours(n).unwrap_or(theirs),
    }
}

unsafe extern "C" fn glx_find(name: *const c_char) -> *mut c_void {
    let theirs = std::mem::transmute::<*mut c_void, Lookup>(GLX_FINDS.load(Relaxed))(name);
    if theirs.is_null() { theirs } else { instead(CStr::from_ptr(name), theirs) }
}

/// Cinnamon draws straight into its window, whose buffers for depth and stencil cannot be taken off. So it gets a window
/// without them, if there is one.
unsafe extern "C" fn glx_choose(display: *mut c_void, screen: c_int, wanted: *const c_int, n: *mut c_int) -> *mut c_void {
    type Choose = unsafe extern "C" fn(*mut c_void, c_int, *const c_int, *mut c_int) -> *mut c_void;
    const DEPTH_SIZE: c_int = 12;
    const STENCIL_SIZE: c_int = 13;
    let next = std::mem::transmute::<*mut c_void, Choose>(GLX_CHOOSES.load(Relaxed));
    let (mut list, mut at) = (vec![], wanted);
    while !at.is_null() && *at != 0 {
        // With 0 those without the buffer come first.
        list.extend([*at, if [DEPTH_SIZE, STENCIL_SIZE].contains(&*at) { 0 } else { *at.add(1) }]);
        at = at.add(2);
    }
    list.push(0);
    let found = next(display, screen, list.as_ptr(), n);
    if found.is_null() { next(display, screen, wanted, n) } else { found }
}

/// What takes the place of this function.
fn ours(name: &[u8]) -> Option<*mut c_void> {
    Some(match name {
        b"glBindFramebuffer" => bind_framebuffer as *mut c_void,
        b"glFramebufferRenderbuffer" => framebuffer_renderbuffer as *mut c_void,
        b"glGetFramebufferAttachmentParameteriv" => attachment_parameter as *mut c_void,
        b"glDeleteFramebuffers" => delete_framebuffers as *mut c_void,
        b"glEnable" => enable as *mut c_void,
        b"glDisable" => disable as *mut c_void,
        b"glClear" => clear as *mut c_void,
        b"glShaderSource" => shader_source as *mut c_void,
        b"glAttachShader" => attach_shader as *mut c_void,
        b"glLinkProgram" => link_program as *mut c_void,
        b"glUseProgram" => use_program as *mut c_void,
        b"glDeleteProgram" => delete_program as *mut c_void,
        b"glGetUniformLocation" => uniform_location as *mut c_void,
        b"glBindBuffer" => bind_buffer as *mut c_void,
        b"glVertexAttribPointer" => attrib_pointer as *mut c_void,
        b"glEnableVertexAttribArray" => enable_attrib as *mut c_void,
        b"glDisableVertexAttribArray" => disable_attrib as *mut c_void,
        b"glVertexAttrib4f" => attrib_4f as *mut c_void,
        b"glDrawArrays" => draw_arrays as *mut c_void,
        b"glDrawElements" => draw_elements as *mut c_void,
        other => return setting(other),
    })
}

impl Default for Input {
    fn default() -> Self {
        Self { from_buffer: false, same: [0.0, 0.0, 0.0, 1.0], buffer: 0, size: 0, kind: 0, stride: 0, at: 0 }
    }
}

impl State {
    /// Attaches the bound framebuffer's buffers if they are needed, or takes them off.
    unsafe fn settle(&mut self, needed: bool) {
        let Some(h) = self.held.get_mut(&self.bound) else { return };
        if h.attached == needed {
            return;
        }
        h.attached = needed;
        for &(kind, buffer) in &h.buffers {
            glFramebufferRenderbuffer()(FRAMEBUFFER, kind, RENDERBUFFER, if needed { buffer } else { 0 });
        }
        let clear = if needed { std::mem::take(&mut h.clear) } else { 0 };
        if clear != 0 {
            let (scissor, mut depth, mut stencil) = (glIsEnabled()(SCISSOR_TEST) != 0, 0, 0);
            glGetIntegerv()(DEPTH_WRITEMASK, &mut depth);
            glGetIntegerv()(STENCIL_WRITEMASK, &mut stencil);
            glDisable()(SCISSOR_TEST);
            glDepthMask()(1);
            glStencilMask()(!0);
            glClear()(clear);
            glDepthMask()(depth as u8);
            glStencilMask()(stencil as c_uint);
            if scissor {
                glEnable()(SCISSOR_TEST);
            }
        }
    }

    fn needed(&self) -> bool {
        self.depth || self.stencil
    }
}

unsafe extern "C" fn bind_framebuffer(target: c_uint, framebuffer: c_uint) {
    glBindFramebuffer()(target, framebuffer);
    if target != READ_FRAMEBUFFER {
        let mut g = state();
        let s = g.as_mut().unwrap_unchecked();
        s.bound = framebuffer;
        s.settle(s.needed());
    }
}

unsafe extern "C" fn framebuffer_renderbuffer(target: c_uint, attachment: c_uint, kind: c_uint, buffer: c_uint) {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    if target == READ_FRAMEBUFFER || s.bound == 0 || ![DEPTH, STENCIL, DEPTH_STENCIL].contains(&attachment) {
        return glFramebufferRenderbuffer()(target, attachment, kind, buffer);
    }
    s.settle(false);
    let h = s.held.entry(s.bound).or_default();
    h.buffers.retain(|b| b.0 != attachment);
    if buffer != 0 {
        h.buffers.push((attachment, buffer));
    }
    s.settle(s.needed());
}

/// GNOME asks how many bits of depth and stencil it has.
unsafe extern "C" fn attachment_parameter(target: c_uint, attachment: c_uint, name: c_uint, value: *mut c_int) {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    let ours = [DEPTH, STENCIL, DEPTH_STENCIL].contains(&attachment) && target != READ_FRAMEBUFFER;
    if ours {
        s.settle(true);
    }
    glGetFramebufferAttachmentParameteriv()(target, attachment, name, value);
    if ours {
        s.settle(s.needed());
    }
}

unsafe extern "C" fn delete_framebuffers(n: c_int, list: *const c_uint) {
    {
        let mut g = state();
        let s = g.as_mut().unwrap_unchecked();
        for i in 0..n.max(0) as usize {
            let gone = *list.add(i);
            s.held.remove(&gone);
            if s.bound == gone {
                s.bound = 0;
            }
        }
    }
    glDeleteFramebuffers()(n, list);
}

unsafe fn switch(what: c_uint, on: bool) {
    if what == DEPTH_TEST || what == STENCIL_TEST {
        let mut g = state();
        let s = g.as_mut().unwrap_unchecked();
        *if what == DEPTH_TEST { &mut s.depth } else { &mut s.stencil } = on;
        s.settle(s.needed());
    }
}

unsafe extern "C" fn enable(what: c_uint) {
    glEnable()(what);
    switch(what, true);
}

unsafe extern "C" fn disable(what: c_uint) {
    glDisable()(what);
    switch(what, false);
}

unsafe extern "C" fn clear(mut mask: c_uint) {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    if let Some(h) = s.held.get_mut(&s.bound).filter(|h| !h.attached) {
        h.clear |= mask & (DEPTH_BIT | STENCIL_BIT);
        mask &= !(DEPTH_BIT | STENCIL_BIT);
        if mask == 0 {
            return;
        }
    }
    glClear()(mask);
}

unsafe extern "C" fn shader_source(shader: c_uint, n: c_int, parts: *const *const c_char, lengths: *const c_int) {
    let mut whole = vec![];
    for i in 0..n.max(0) as usize {
        let part = *parts.add(i);
        match if lengths.is_null() { -1 } else { *lengths.add(i) } {
            len if len >= 0 => whole.extend_from_slice(std::slice::from_raw_parts(part.cast::<u8>(), len as usize)),
            _ => whole.extend_from_slice(CStr::from_ptr(part).to_bytes()),
        }
    }
    let whole = std::str::from_utf8(&whole).unwrap_or_default();
    let text = crate::rewrite(whole);
    match crate::one_colour(text.as_deref().unwrap_or(whole)) {
        Some(twin) => state().as_mut().unwrap_unchecked().shaders.insert(shader, twin),
        None => state().as_mut().unwrap_unchecked().shaders.remove(&shader),
    };
    match text {
        Some(text) => set_source(shader, &text),
        None => glShaderSource()(shader, n, parts, lengths),
    }
}

unsafe fn set_source(shader: c_uint, text: &str) {
    glShaderSource()(shader, 1, &text.as_ptr().cast(), &(text.len() as c_int));
}

unsafe extern "C" fn attach_shader(program: c_uint, shader: c_uint) {
    glAttachShader()(program, shader);
    state().as_mut().unwrap_unchecked().programs.entry(program).or_default().shaders.push(shader);
}

unsafe extern "C" fn link_program(program: c_uint) {
    glLinkProgram()(program);
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    let Some(p) = s.programs.get_mut(&program) else { return };
    if let Some(old) = p.twin.take() {
        glDeleteProgram()(old.program);
    }
    p.twin = make_twin(program, &p.shaders, &s.shaders);
}

unsafe fn make_twin(program: c_uint, shaders: &[c_uint], twins: &HashMap<c_uint, String>) -> Option<Twin> {
    let input = c_uint::try_from(glGetAttribLocation()(program, c"cogl_color_in".as_ptr())).ok()?;
    if !shaders.iter().any(|s| twins.contains_key(s)) {
        return None;
    }
    let twin = glCreateProgram()();
    for &s in shaders {
        if let Some(text) = twins.get(&s) {
            let shader = glCreateShader()(FRAGMENT_SHADER);
            set_source(shader, text);
            glCompileShader()(shader);
            glAttachShader()(twin, shader);
            // It stays for as long as the program does.
            glDeleteShader()(shader);
        } else {
            glAttachShader()(twin, s);
        }
    }
    // Both have to take the corners' values in the same places.
    let mut n = 0;
    glGetProgramiv()(program, ACTIVE_ATTRIBUTES, &mut n);
    for i in 0..n.max(0) as c_uint {
        let (mut name, mut len, mut size, mut kind) = ([0 as c_char; 256], 0, 0, 0);
        glGetActiveAttrib()(program, i, 256, &mut len, &mut size, &mut kind, name.as_mut_ptr());
        if let Ok(at) = c_uint::try_from(glGetAttribLocation()(program, name.as_ptr())) {
            glBindAttribLocation()(twin, at, name.as_ptr());
        }
    }
    glLinkProgram()(twin);
    let mut linked = 0;
    glGetProgramiv()(twin, LINK_STATUS, &mut linked);
    let setting = if linked != 0 { glGetUniformLocation()(twin, c"slip_color".as_ptr()) } else { -1 };
    if setting < 0 {
        glDeleteProgram()(twin);
        return None;
    }
    Some(Twin { program: twin, setting, input, colour: [0.0; 4], settings: HashMap::new() })
}

unsafe extern "C" fn use_program(program: c_uint) {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    (s.program, s.used) = (program, program);
    glUseProgram()(program);
}

unsafe extern "C" fn delete_program(program: c_uint) {
    if let Some(Program { twin: Some(t), .. }) = state().as_mut().unwrap_unchecked().programs.remove(&program) {
        glDeleteProgram()(t.program);
    }
    glDeleteProgram()(program);
}

unsafe extern "C" fn uniform_location(program: c_uint, name: *const c_char) -> c_int {
    let at = glGetUniformLocation()(program, name);
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    if let Some(t) = s.programs.get_mut(&program).and_then(|p| p.twin.as_mut()).filter(|_| at >= 0) {
        t.settings.insert(at, glGetUniformLocation()(t.program, name));
    }
    at
}

/// The twin of the program in use, and what it calls this setting.
unsafe fn twin_setting(at: c_int) -> Option<(c_uint, c_int)> {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    let t = s.programs.get(&s.program)?.twin.as_ref()?;
    Some((t.program, *t.settings.get(&at).filter(|a| **a >= 0)?))
}

/// GNOME's settings go to the program and to its twin.
macro_rules! settings {
    ($($name:ident $twin:ident $ours:ident ($($arg:ident: $ty:ty),*);)*) => {
        real! { $($name(c_int, $($ty),*); $twin(c_uint, c_int, $($ty),*);)* }
        $(unsafe extern "C" fn $ours(at: c_int, $($arg: $ty),*) {
            // The original has to be in use to be set.
            let twin = twin_setting(at);
            original();
            $name()(at, $($arg),*);
            if let Some((program, at)) = twin {
                $twin()(program, at, $($arg),*);
            }
        })*
        fn setting(name: &[u8]) -> Option<*mut c_void> {
            $(if name == stringify!($name).as_bytes() { return Some($ours as *mut c_void); })*
            None
        }
    };
}

settings! {
    glUniform1i glProgramUniform1i uniform_1i(a: c_int);
    glUniform1f glProgramUniform1f uniform_1f(a: f32);
    glUniform1iv glProgramUniform1iv uniform_1iv(n: c_int, v: *const c_int);
    glUniform2iv glProgramUniform2iv uniform_2iv(n: c_int, v: *const c_int);
    glUniform3iv glProgramUniform3iv uniform_3iv(n: c_int, v: *const c_int);
    glUniform4iv glProgramUniform4iv uniform_4iv(n: c_int, v: *const c_int);
    glUniform1fv glProgramUniform1fv uniform_1fv(n: c_int, v: *const f32);
    glUniform2fv glProgramUniform2fv uniform_2fv(n: c_int, v: *const f32);
    glUniform3fv glProgramUniform3fv uniform_3fv(n: c_int, v: *const f32);
    glUniform4fv glProgramUniform4fv uniform_4fv(n: c_int, v: *const f32);
    glUniformMatrix2fv glProgramUniformMatrix2fv matrix_2fv(n: c_int, turned: u8, v: *const f32);
    glUniformMatrix3fv glProgramUniformMatrix3fv matrix_3fv(n: c_int, turned: u8, v: *const f32);
    glUniformMatrix4fv glProgramUniformMatrix4fv matrix_4fv(n: c_int, turned: u8, v: *const f32);
}

unsafe fn original() {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    if s.used != s.program {
        s.used = s.program;
        glUseProgram()(s.program);
    }
}

unsafe extern "C" fn bind_buffer(target: c_uint, buffer: c_uint) {
    if target == ARRAY_BUFFER {
        state().as_mut().unwrap_unchecked().vertices = buffer;
    }
    glBindBuffer()(target, buffer);
}

unsafe fn input(at: c_uint, change: impl FnOnce(&mut Input)) {
    change(state().as_mut().unwrap_unchecked().inputs.entry(at).or_default());
}

unsafe extern "C" fn attrib_pointer(at: c_uint, size: c_int, kind: c_uint, unit: u8, stride: c_int, from: *const c_void) {
    glVertexAttribPointer()(at, size, kind, unit, stride, from);
    let buffer = state().as_mut().unwrap_unchecked().vertices;
    // Only colours of these two forms are of interest, and those are never packed without a stride.
    let known = stride > 0 && size == 4 && ((kind == UNSIGNED_BYTE && unit != 0) || kind == FLOAT);
    input(at, |i| *i = Input { buffer, size: if known { size } else { 0 }, kind, stride: stride.max(0) as usize, at: from as usize, ..*i });
}

unsafe extern "C" fn enable_attrib(at: c_uint) {
    glEnableVertexAttribArray()(at);
    input(at, |i| i.from_buffer = true);
}

unsafe extern "C" fn disable_attrib(at: c_uint) {
    glDisableVertexAttribArray()(at);
    input(at, |i| i.from_buffer = false);
}

unsafe extern "C" fn attrib_4f(at: c_uint, a: f32, b: f32, c: f32, d: f32) {
    glVertexAttrib4f()(at, a, b, c, d);
    input(at, |i| i.same = [a, b, c, d]);
}

/// Part of a buffer. This way works in OpenGL and in OpenGL ES.
unsafe fn read(target: c_uint, at: usize, len: usize) -> Option<Vec<u8>> {
    const READ_BIT: c_uint = 1;
    let p = glMapBufferRange()(target, at as isize, len as isize, READ_BIT);
    if p.is_null() {
        return None;
    }
    let data = std::slice::from_raw_parts(p, len).to_vec();
    glUnmapBuffer()(target);
    Some(data)
}

/// The one colour of all these corners, if it is one.
unsafe fn colour(i: Input, first: usize, count: usize) -> Option<[f32; 4]> {
    if !i.from_buffer {
        return Some(i.same);
    }
    let bytes = if i.kind == FLOAT { 16 } else { 4 };
    if i.size == 0 || i.buffer == 0 || count == 0 || count > MAX_CORNERS || i.stride > 256 {
        return None;
    }
    glBindBuffer()(COPY_READ_BUFFER, i.buffer);
    let data = read(COPY_READ_BUFFER, i.at + first * i.stride, (count - 1) * i.stride + bytes);
    glBindBuffer()(COPY_READ_BUFFER, 0);
    let data = data?;
    let one = &data[..bytes];
    if !data.chunks(i.stride).all(|c| c.starts_with(one)) {
        return None;
    }
    Some(std::array::from_fn(|n| match i.kind {
        FLOAT => f32::from_ne_bytes(std::array::from_fn(|b| one[n * 4 + b])),
        _ => f32::from(one[n]) / 255.0,
    }))
}

/// Chooses between the program and its twin for what comes next.
unsafe fn choose(corners: impl FnOnce() -> Option<(usize, usize)>) {
    let mut g = state();
    let s = g.as_mut().unwrap_unchecked();
    let mut wanted = s.program;
    if let Some(t) = s.programs.get_mut(&s.program).and_then(|p| p.twin.as_mut()) {
        let from = s.inputs.get(&t.input).copied().unwrap_or_default();
        if let Some(c) = corners().and_then(|(first, count)| colour(from, first, count)) {
            wanted = t.program;
            if t.colour != c {
                t.colour = c;
                glProgramUniform4f()(t.program, t.setting, c[0], c[1], c[2], c[3]);
            }
        }
    }
    if s.used != wanted {
        s.used = wanted;
        glUseProgram()(wanted);
    }
}

unsafe extern "C" fn draw_arrays(mode: c_uint, first: c_int, count: c_int) {
    choose(|| Some((usize::try_from(first).ok()?, usize::try_from(count).ok()?)));
    glDrawArrays()(mode, first, count);
}

unsafe extern "C" fn draw_elements(mode: c_uint, count: c_int, kind: c_uint, from: *const c_void) {
    choose(|| {
        let n = usize::try_from(count).ok().filter(|n| (1..=MAX_CORNERS).contains(n))?;
        let size = match kind {
            UNSIGNED_BYTE => 1,
            UNSIGNED_SHORT => 2,
            _ => return None,
        };
        let mut buffer = 0;
        glGetIntegerv()(ELEMENT_ARRAY_BUFFER_BINDING, &mut buffer);
        if buffer == 0 {
            return None;
        }
        let data = read(ELEMENT_ARRAY_BUFFER, from as usize, n * size)?;
        let list = data.chunks(size).map(|c| if size == 1 { c[0].into() } else { usize::from(u16::from_ne_bytes([c[0], c[1]])) });
        let (low, high) = list.fold((usize::MAX, 0), |(l, h), i| (l.min(i), h.max(i)));
        Some((low, high - low + 1))
    });
    glDrawElements()(mode, count, kind, from);
}

/// The programs the desktop starts are not to load this too.
extern "C" fn forget() {
    // SAFETY: runs before the program itself, so nothing else reads the environment.
    unsafe { libc::unsetenv(c"LD_PRELOAD".as_ptr()) };
}

#[used]
#[link_section = ".init_array"]
static FORGET: extern "C" fn() = forget;
