//! A thin, safe wrapper over **libmpv**'s client API (`mpv/client.h`, version 2), loaded with `dlopen`.
//!
//! Why libmpv: the webview's `<video>` cannot play most anime releases (MKV, HEVC, embedded ASS subtitles, multiple audio
//! tracks). mpv plays them all, renders ASS with libass, and tells us the text of the current subtitle line, which is all the
//! dictionary, the translation overlay and Anki need.
//!
//! Why `dlopen`: no build-time dependency and no crash at start-up on a machine without libmpv: [`Mpv::available`] says so and the
//! caller falls back to the browser's player.
//!
//! mpv draws in **its own native window** (no embedding in the webview: that is platform-specific and fragile). This crate does
//! not touch the video; it sends commands and forwards property changes (`time-pos`, `pause`, `sub-text`, `track-list`…) as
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
                set(k, v)?;
            }
            if opts.headless {
                set("vo", "null")?;
                set("ao", "null")?;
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
        Ok(Mpv { core, closing, thread: Mutex::new(Some(thread)) })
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
