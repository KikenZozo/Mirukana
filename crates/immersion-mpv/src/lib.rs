//! A thin, safe wrapper over **libmpv**'s client API (`mpv/client.h`, version 2), loaded with `dlopen`.
//!
//! Why libmpv: the webview's `<video>` cannot play most anime releases (MKV, HEVC, embedded ASS subtitles, multiple audio
//! tracks). mpv plays them all, renders ASS with libass, and tells us the text of the current subtitle line, which is all the
//! dictionary, the translation overlay and Anki need.
//!
//! Why `dlopen`: no build-time dependency and no crash at start-up on a machine without libmpv: [`Mpv::available`] says so and the
//! caller falls back to the browser's player.
//!
//! By default mpv draws in **its own native window**. With [`Options::embedded`] there is no window: mpv renders with the
//! software render API into memory and [`Mpv::start_frames`] hands each frame (`rgb0`) to the caller, which shows it inside
//! the application window. Either way this crate sends commands and forwards property changes (`time-pos`, `pause`, `sub-text`, `track-list`…) as
//! [`Event`]s, delivered on a dedicated thread.

use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use libloading::Library;
use thiserror::Error;

/// The properties observed and reported as [`Event::Property`]. Values arrive as mpv's own string form
/// (`"12.345"`, `"yes"`/`"no"`, JSON for `track-list`); `None` when the property has no value (nothing playing, no subtitle).
pub const OBSERVED: [&str; 14] = [
    "time-pos", "duration", "pause", "speed", "volume", "sub-text", "secondary-sub-text", "track-list", "sid", "secondary-sid", "aid",
    "ab-loop-a", "ab-loop-b", "eof-reached",
];

#[derive(Debug, Error)]
pub enum MpvError {
    #[error("libmpv is not installed (looked for: {0})")]
    NotInstalled(String),
    #[error("libmpv is too old or incompatible: {0}")]
    Incompatible(String),
    #[error("mpv: {0}")]
    Mpv(String),
    #[error("the player is closed")]
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Property { name: String, value: Option<String> },
    FileLoaded,
    /// `error` is mpv's message when the file could not be played; `None` for a normal end or a stop.
    EndFile { eof: bool, error: Option<String> },
    /// The player is gone (window closed, `quit`): no more events follow.
    Shutdown,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// No window, no sound: tests and servers.
    pub headless: bool,
    pub title: Option<String>,
    /// Extra `--name=value` options, applied before start-up. Names and values are not interpreted here.
    pub extra: Vec<(String, String)>,
    /// No window of its own: the picture is rendered to memory (`vo=libmpv`, software renderer) and handed to
    /// [`Mpv::start_frames`]. Sound and every other property work as usual.
    pub embedded: bool,
}

// ---------------------------------------------------------------------------------------------------- raw API

#[repr(C)]
struct RawEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}
#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}
#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
}

const EV_SHUTDOWN: c_int = 1;
const EV_END_FILE: c_int = 7;
const EV_FILE_LOADED: c_int = 8;
const EV_PROPERTY_CHANGE: c_int = 22;
const FORMAT_STRING: c_int = 1;
const END_EOF: c_int = 0;
const MIN_API: u64 = 2 << 16;

type Handle = *mut c_void;
struct Api {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    command: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, c_double) -> *mut RawEvent,
    terminate_destroy: unsafe extern "C" fn(Handle),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    // render API (software renderer): looked up lazily so that a libmpv without it still plays in its own window
    render: Option<RenderApi>,
    // keeps the library mapped for as long as the function pointers above can be called
    _lib: Library,
}

#[cfg(target_os = "windows")]
const CANDIDATES: &[&str] = &["libmpv-2.dll", "mpv-2.dll", "libmpv.dll", "mpv-1.dll"];
#[cfg(target_os = "macos")]
const CANDIDATES: &[&str] = &["libmpv.2.dylib", "libmpv.dylib", "/opt/homebrew/lib/libmpv.dylib", "/usr/local/lib/libmpv.dylib"];
#[cfg(all(unix, not(target_os = "macos")))]
const CANDIDATES: &[&str] = &["libmpv.so.2", "libmpv.so.1", "libmpv.so"];

/// Folders searched before the system's own library path: the one an installer puts libmpv in (next to the executable, or in its
/// resources). Set once at start-up by the application.
static SEARCH_DIRS: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// Look for libmpv in `dir` first. Safe to call several times; a folder that does not exist is simply skipped when loading.
pub fn add_search_dir(dir: impl Into<std::path::PathBuf>) {
    let dir = dir.into();
    let mut dirs = SEARCH_DIRS.lock().unwrap_or_else(|e| e.into_inner());
    if !dirs.contains(&dir) {
        dirs.push(dir);
    }
}

impl Api {
    fn load() -> Result<Api, MpvError> {
        let dirs = SEARCH_DIRS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // The bundled copy wins over a system one: it is the version the application was built and tested with.
        let mut bundled = dirs.iter().flat_map(|d| CANDIDATES.iter().map(move |n| d.join(n))).filter(|p| p.is_file());
        // SAFETY: loading a shared library runs its initialisers; libmpv's are the ones every mpv front-end relies on.
        let lib = bundled
            .find_map(|p| unsafe { Library::new(p).ok() })
            .or_else(|| CANDIDATES.iter().find_map(|n| unsafe { Library::new(n).ok() }))
            .ok_or_else(|| MpvError::NotInstalled(CANDIDATES.join(", ")))?;
        // SAFETY: each symbol is declared with the signature of `mpv/client.h` (API version 2); a missing one is an error, not UB.
        unsafe {
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| MpvError::Incompatible(format!("{}: {e}", $name)))?
                };
            }
            let version: unsafe extern "C" fn() -> std::ffi::c_ulong = sym!("mpv_client_api_version");
            // `c_ulong` is 32 bits on Windows, 64 on Unix: the cast is needed on one of them.
            #[allow(clippy::unnecessary_cast)]
            let v = version() as u64;
            if v < MIN_API {
                return Err(MpvError::Incompatible(format!("client API {}.{} (2.x needed)", v >> 16, v & 0xffff)));
            }
            Ok(Api {
                create: sym!("mpv_create"),
                initialize: sym!("mpv_initialize"),
                set_option_string: sym!("mpv_set_option_string"),
                set_property_string: sym!("mpv_set_property_string"),
                get_property_string: sym!("mpv_get_property_string"),
                free: sym!("mpv_free"),
                command: sym!("mpv_command"),
                observe_property: sym!("mpv_observe_property"),
                wait_event: sym!("mpv_wait_event"),
                terminate_destroy: sym!("mpv_terminate_destroy"),
                error_string: sym!("mpv_error_string"),
                render: RenderApi::load(&lib),
                _lib: lib,
            })
        }
    }

    fn err(&self, code: c_int) -> MpvError {
        // SAFETY: mpv_error_string returns a static NUL-terminated string for any code.
        let s = unsafe { CStr::from_ptr((self.error_string)(code)) }.to_string_lossy().into_owned();
        MpvError::Mpv(s)
    }
}

// ------------------------------------------------------------------------------------------ software render API

type RenderCtx = *mut c_void;
#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}
const RP_API_TYPE: c_int = 1;
const RP_SW_SIZE: c_int = 17;
const RP_SW_FORMAT: c_int = 18;
const RP_SW_STRIDE: c_int = 19;
const RP_SW_POINTER: c_int = 20;
const UPDATE_FRAME: u64 = 1;

struct RenderApi {
    create: unsafe extern "C" fn(*mut RenderCtx, Handle, *mut RenderParam) -> c_int,
    set_update_callback: unsafe extern "C" fn(RenderCtx, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    update: unsafe extern "C" fn(RenderCtx) -> u64,
    render: unsafe extern "C" fn(RenderCtx, *mut RenderParam) -> c_int,
    free: unsafe extern "C" fn(RenderCtx),
}

impl RenderApi {
    fn load(lib: &Library) -> Option<RenderApi> {
        // SAFETY: signatures of `mpv/render.h`; a missing symbol simply means "no render API".
        unsafe {
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).ok()?
                };
            }
            Some(RenderApi {
                create: sym!("mpv_render_context_create"),
                set_update_callback: sym!("mpv_render_context_set_update_callback"),
                update: sym!("mpv_render_context_update"),
                render: sym!("mpv_render_context_render"),
                free: sym!("mpv_render_context_free"),
            })
        }
    }
}

/// A rendered picture: `width × height` pixels, 4 bytes each in the order R, G, B, unused (`rgb0`), rows `width * 4` bytes apart.
pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub rgb0: &'a [u8],
}

/// Wake-up shared with mpv's update callback: set when a new picture (or a size change) must be rendered.
struct Wake {
    flag: Mutex<bool>,
    cv: std::sync::Condvar,
    /// Render once more even if mpv has nothing new ([`Mpv::resend`]).
    resend: AtomicBool,
}

unsafe extern "C" fn on_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is the `Arc<Wake>` leaked in `start_frames`, alive until the render context is freed.
    let wake = unsafe { &*(ctx as *const Wake) };
    *wake.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
    wake.cv.notify_one();
}

struct Renderer {
    wake: Arc<Wake>,
    stop: Arc<AtomicBool>,
    size: Arc<(std::sync::atomic::AtomicU32, std::sync::atomic::AtomicU32)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Renderer {
    fn shut_down(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        *self.wake.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Core {
    api: Api,
    /// `None` once destroyed. Taken by the event thread at the very end; every other use holds the read lock.
    handle: RwLock<Option<Handle>>,
}
// SAFETY: libmpv's client API is thread-safe by contract (every function may be called from any thread, concurrently).
unsafe impl Send for Core {}
unsafe impl Sync for Core {}

fn c(s: &str) -> Result<CString, MpvError> {
    CString::new(s).map_err(|_| MpvError::Mpv("a value contains a NUL character".into()))
}

pub struct Mpv {
    renderer: Mutex<Option<Renderer>>,
    core: Arc<Core>,
    closing: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Mpv {
    /// Whether libmpv can be loaded on this machine, and why not.
    pub fn available() -> Result<(), MpvError> {
        Api::load().map(|_| ())
    }

    /// Starts a player. `on_event` runs on a dedicated thread and must not block for long.
    pub fn start(opts: &Options, on_event: impl Fn(Event) + Send + 'static) -> Result<Mpv, MpvError> {
        let api = Api::load()?;
        // mpv refuses to start under a locale whose decimal separator is not '.': GTK (the webview) sets the user's locale.
        #[cfg(unix)]
        // SAFETY: setlocale with a valid category and a NUL-terminated string.
        unsafe {
            libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        }
        // SAFETY: mpv_create has no preconditions.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(MpvError::Mpv("could not create the player".into()));
        }
        let core = Arc::new(Core { api, handle: RwLock::new(Some(handle)) });
        let set = |k: &str, v: &str| -> Result<(), MpvError> {
            let (k, v) = (c(k)?, c(v)?);
            // SAFETY: valid handle and NUL-terminated strings; options are set before initialisation.
            let r = unsafe { (core.api.set_option_string)(handle, k.as_ptr(), v.as_ptr()) };
            if r < 0 {
                Err(core.api.err(r))
            } else {
                Ok(())
            }
        };
        let init = (|| -> Result<(), MpvError> {
            // No user configuration or scripts: the same behaviour on every machine, and nothing the user installed can run.
            for (k, v) in [("config", "no"), ("load-scripts", "no"), ("ytdl", "no"), ("terminal", "no"), ("idle", "yes"), ("keep-open", "yes"), ("input-default-bindings", "yes"), ("input-vo-keyboard", "yes"), ("osc", "yes"), ("audio-display", "no"), ("alang", "ja,jpn,en"), ("slang", "ja,jpn")] {
                // some libmpv builds lack parts (no Lua: no `osc`, `ytdl`): a missing optional option is not an error
                let _ = set(k, v);
            }
            if opts.headless {
                set("vo", "null")?;
                set("ao", "null")?;
            } else if opts.embedded {
                // no window: the picture goes to memory. Hardware decoding in its "copy" form is allowed (frames come back to the CPU anyway).
                set("vo", "libmpv")?;
                set("hwdec", "auto-copy-safe")?;
                let _ = set("osc", "no");
                let _ = set("input-default-bindings", "no");
                let _ = set("input-vo-keyboard", "no");
                set("sub-visibility", "no")?;   // the page draws the subtitles (clickable); `sub-text` is still reported
            } else {
                set("force-window", "yes")?;
            }
            if let Some(t) = &opts.title {
                set("title", t)?;
            }
            for (k, v) in &opts.extra {
                set(k, v)?;
            }
            // SAFETY: valid handle, options set.
            let r = unsafe { (core.api.initialize)(handle) };
            if r < 0 {
                return Err(core.api.err(r));
            }
            for (i, name) in OBSERVED.iter().enumerate() {
                let n = c(name)?;
                // SAFETY: valid handle; the name is copied by mpv.
                let r = unsafe { (core.api.observe_property)(handle, i as u64 + 1, n.as_ptr(), FORMAT_STRING) };
                if r < 0 {
                    return Err(core.api.err(r));
                }
            }
            Ok(())
        })();
        if let Err(e) = init {
            // SAFETY: the handle was created above and is not used again.
            unsafe { (core.api.terminate_destroy)(handle) };
            *core.handle.write().unwrap() = None;
            return Err(e);
        }
        let closing = Arc::new(AtomicBool::new(false));
        let thread = {
            let core = core.clone();
            std::thread::Builder::new().name("mpv-events".into()).spawn(move || event_loop(&core, &on_event)).map_err(|e| MpvError::Mpv(e.to_string()))?
        };
        Ok(Mpv { renderer: Mutex::new(None), core, closing, thread: Mutex::new(Some(thread)) })
    }

    /// Starts rendering the picture to memory (the player must have been started with [`Options::embedded`]). `on_frame` runs on a
    /// dedicated thread, once per new video frame (and once after [`Mpv::resize`]); it must not block for long. The picture is
    /// scaled to fit `width × height` with black bars, like any other video output.
    pub fn start_frames(&self, width: u32, height: u32, mut on_frame: impl FnMut(Frame<'_>) + Send + 'static) -> Result<(), MpvError> {
        let mut slot = self.renderer.lock().unwrap();
        if slot.is_some() {
            return Err(MpvError::Mpv("the picture is already being rendered".into()));
        }
        let (w, h) = (width.clamp(64, 4096), height.clamp(64, 4096));
        let wake = Arc::new(Wake { flag: Mutex::new(true), cv: std::sync::Condvar::new(), resend: AtomicBool::new(false) });
        let size = Arc::new((std::sync::atomic::AtomicU32::new(w), std::sync::atomic::AtomicU32::new(h)));
        let stop = Arc::new(AtomicBool::new(false));
        let core = self.core.clone();
        // the context is created here (some platforms require the creating thread) and handed to the render thread
        let ctx = self.with_handle(|api, handle| {
            let r = api.render.as_ref().ok_or_else(|| MpvError::Incompatible("this libmpv has no render API".into()))?;
            let mut ctx: RenderCtx = std::ptr::null_mut();
            let kind = c("sw")?;
            let mut params = [RenderParam { kind: RP_API_TYPE, data: kind.as_ptr() as *mut c_void }, RenderParam { kind: 0, data: std::ptr::null_mut() }];
            // SAFETY: valid handle and a zero-terminated parameter list that outlives the call.
            let code = unsafe { (r.create)(&mut ctx, handle, params.as_mut_ptr()) };
            if code < 0 {
                return Err(api.err(code));
            }
            let raw = Arc::into_raw(wake.clone()) as *mut c_void;
            // SAFETY: `ctx` was just created; `raw` stays valid until the context is freed (released in the render thread).
            unsafe { (r.set_update_callback)(ctx, Some(on_update), raw) };
            Ok((ctx as usize, raw as usize))
        })?;
        let (ctx_addr, raw_addr) = ctx;
        let thread = {
            let (wake, stop, size) = (wake.clone(), stop.clone(), size.clone());
            std::thread::Builder::new()
                .name("mpv-frames".into())
                .spawn(move || {
                    let r = core.api.render.as_ref().expect("checked above");
                    let ctx = ctx_addr as RenderCtx;
                    let mut buf: Vec<u8> = Vec::new();
                    loop {
                        {
                            let mut f = wake.flag.lock().unwrap_or_else(|e| e.into_inner());
                            while !*f && !stop.load(Ordering::SeqCst) {
                                f = wake.cv.wait_timeout(f, std::time::Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
                            }
                            *f = false;
                        }
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        // SAFETY: valid context; the update flags tell what changed.
                        let flags = unsafe { (r.update)(ctx) };
                        let (w, h) = (size.0.load(Ordering::SeqCst), size.1.load(Ordering::SeqCst));
                        let resized = buf.len() != (w as usize) * (h as usize) * 4;
                        if flags & UPDATE_FRAME == 0 && !resized && !buf.is_empty() && !wake.resend.swap(false, Ordering::SeqCst) {
                            continue;
                        }
                        if resized {
                            buf = vec![0u8; (w as usize) * (h as usize) * 4];
                        }
                        let mut dims = [w as c_int, h as c_int];
                        let mut stride = (w as usize) * 4;
                        let format = CString::new("rgb0").expect("static");
                        let mut params = [
                            RenderParam { kind: RP_SW_SIZE, data: dims.as_mut_ptr().cast() },
                            RenderParam { kind: RP_SW_FORMAT, data: format.as_ptr() as *mut c_void },
                            RenderParam { kind: RP_SW_STRIDE, data: (&mut stride as *mut usize).cast() },
                            RenderParam { kind: RP_SW_POINTER, data: buf.as_mut_ptr().cast() },
                            RenderParam { kind: 0, data: std::ptr::null_mut() },
                        ];
                        // SAFETY: the buffer is `w*h*4` bytes with that stride; the parameter list is zero-terminated.
                        let code = unsafe { (r.render)(ctx, params.as_mut_ptr()) };
                        if code >= 0 {
                            on_frame(Frame { width: w, height: h, rgb0: &buf });
                        }
                    }
                    // SAFETY: nothing renders any more; the context is freed once, then the leaked wake-up is released.
                    unsafe {
                        (r.set_update_callback)(ctx, None, std::ptr::null_mut());
                        (r.free)(ctx);
                        drop(Arc::from_raw(raw_addr as *const Wake));
                    }
                })
                .map_err(|e| MpvError::Mpv(e.to_string()))?
        };
        *slot = Some(Renderer { wake, stop, size, thread: Some(thread) });
        Ok(())
    }

    /// New target size for the rendered picture (clamped); the next frame has it, and one is sent even while paused.
    pub fn resize(&self, width: u32, height: u32) {
        if let Some(r) = self.renderer.lock().unwrap().as_ref() {
            r.size.0.store(width.clamp(64, 4096), Ordering::SeqCst);
            r.size.1.store(height.clamp(64, 4096), Ordering::SeqCst);
            *r.wake.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
            r.wake.cv.notify_one();
        }
    }

    /// Asks for the current picture again (a client that connected while the video was paused).
    pub fn resend(&self) {
        if let Some(r) = self.renderer.lock().unwrap().as_ref() {
            r.wake.resend.store(true, Ordering::SeqCst);
            *r.wake.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
            r.wake.cv.notify_one();
        }
    }

    fn with_handle<T>(&self, f: impl FnOnce(&Api, Handle) -> Result<T, MpvError>) -> Result<T, MpvError> {
        let guard = self.core.handle.read().unwrap();
        match *guard {
            Some(h) => f(&self.core.api, h),
            None => Err(MpvError::Closed),
        }
    }

    /// `mpv_command`: `["loadfile", url]`, `["seek", "10", "absolute"]`…
    pub fn command(&self, args: &[&str]) -> Result<(), MpvError> {
        let owned: Vec<CString> = args.iter().map(|a| c(a)).collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        self.with_handle(|api, h| {
            // SAFETY: a NULL-terminated array of NUL-terminated strings that outlives the call.
            let r = unsafe { (api.command)(h, ptrs.as_mut_ptr()) };
            if r < 0 {
                Err(api.err(r))
            } else {
                Ok(())
            }
        })
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), MpvError> {
        let (n, v) = (c(name)?, c(value)?);
        self.with_handle(|api, h| {
            // SAFETY: valid handle and strings.
            let r = unsafe { (api.set_property_string)(h, n.as_ptr(), v.as_ptr()) };
            if r < 0 {
                Err(api.err(r))
            } else {
                Ok(())
            }
        })
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let n = c(name).ok()?;
        self.with_handle(|api, h| {
            // SAFETY: valid handle; the result is copied then released with mpv_free.
            unsafe {
                let p = (api.get_property_string)(h, n.as_ptr());
                if p.is_null() {
                    return Ok(None);
                }
                let s = CStr::from_ptr(p).to_string_lossy().into_owned();
                (api.free)(p.cast());
                Ok(Some(s))
            }
        })
        .ok()
        .flatten()
    }

    /// Asks the player to quit and waits for its thread: after this, nothing runs any more.
    pub fn close(&self) {
        if self.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        // the render context must be freed before the core is destroyed
        if let Some(mut r) = self.renderer.lock().unwrap().take() {
            r.shut_down();
        }
        let _ = self.command(&["quit"]);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.close();
    }
}

fn event_loop(core: &Core, on_event: &dyn Fn(Event)) {
    let Some(handle) = *core.handle.read().unwrap() else { return };
    loop {
        // SAFETY: valid handle until this thread destroys it below; the returned event is valid until the next wait.
        let ev = unsafe { &*(core.api.wait_event)(handle, 0.25) };
        match ev.event_id {
            0 => continue,
            EV_SHUTDOWN => break,
            EV_FILE_LOADED => on_event(Event::FileLoaded),
            EV_END_FILE if !ev.data.is_null() => {
                // SAFETY: for END_FILE `data` points to an mpv_event_end_file.
                let end = unsafe { &*(ev.data as *const RawEndFile) };
                let error = (end.error < 0).then(|| core.api.err(end.error).to_string());
                on_event(Event::EndFile { eof: end.reason == END_EOF, error });
            }
            EV_PROPERTY_CHANGE if !ev.data.is_null() => {
                // SAFETY: for PROPERTY_CHANGE `data` points to an mpv_event_property, `name` is a NUL-terminated string.
                let (name, value) = unsafe {
                    let p = &*(ev.data as *const RawProperty);
                    let name = CStr::from_ptr(p.name).to_string_lossy().into_owned();
                    let value = if p.format == FORMAT_STRING && !p.data.is_null() {
                        let s = *(p.data as *const *const c_char);
                        (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
                    } else {
                        None
                    };
                    (name, value)
                };
                on_event(Event::Property { name, value });
            }
            _ => {}
        }
    }
    // the handle is taken under the write lock: no command can be running on it, and later ones get `Closed`
    let h = core.handle.write().unwrap().take();
    if let Some(h) = h {
        // SAFETY: the handle is destroyed exactly once, here.
        unsafe { (core.api.terminate_destroy)(h) };
    }
    on_event(Event::Shutdown);
}
