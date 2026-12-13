use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, anyhow, bail};
use glow::HasContext;
use libloading::Library;
use serde::{Deserialize, Serialize};

// Constantes C officielles de libmpv (client.h & render_gl.h)
const MPV_FORMAT_STRING: c_int = 1;
const MPV_FORMAT_NODE_MAP: c_int = 8;
const MPV_FORMAT_BYTE_ARRAY: c_int = 9;
const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;

const MPV_RENDER_UPDATE_FRAME: u64 = 1;

const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_END_FILE: c_int = 7;

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address:
        Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

type MpvUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

/// `mpv_node` of libmpv's client API (only what `screenshot-raw` needs).
#[repr(C)]
struct MpvNode {
    u: MpvNodeValue,
    format: c_int,
}

#[repr(C)]
union MpvNodeValue {
    string: *mut c_char,
    flag: c_int,
    int64: i64,
    double_: c_double,
    list: *mut MpvNodeList,
    ba: *mut MpvByteArray,
}

#[repr(C)]
struct MpvNodeList {
    num: c_int,
    values: *mut MpvNode,
    keys: *mut *mut c_char,
}

#[repr(C)]
struct MpvByteArray {
    data: *mut c_void,
    size: usize,
}

/// Takes the current video frame (no subtitles, no interface) with mpv's `screenshot-raw` and encodes it as a JPEG here. mpv's own
/// encoders are not in every libmpv build (the macOS one has none), the raw pixels always are.
unsafe fn screenshot_raw_jpeg(vtable: &MpvVTable, handle: *mut c_void) -> Result<Vec<u8>> {
    let args = [c"screenshot-raw".as_ptr(), c"video".as_ptr(), ptr::null()];
    let mut node = MpvNode { u: MpvNodeValue { flag: 0 }, format: 0 };
    let rc = unsafe { (vtable.command_ret)(handle, args.as_ptr(), &mut node) };
    if rc < 0 {
        bail!("mpv screenshot-raw failed (code {rc})");
    }
    let result = (|| -> Result<(u32, u32, usize, String, Vec<u8>)> {
        if node.format != MPV_FORMAT_NODE_MAP {
            bail!("screenshot-raw returned an unexpected value");
        }
        let list = unsafe { &*node.u.list };
        let (mut w, mut h, mut stride) = (0i64, 0i64, 0i64);
        let mut format = String::new();
        let mut data: Vec<u8> = Vec::new();
        for i in 0..list.num.max(0) as usize {
            let key = unsafe { CStr::from_ptr(*list.keys.add(i)) }.to_string_lossy().into_owned();
            let v = unsafe { &*list.values.add(i) };
            match (key.as_str(), v.format) {
                ("w", MPV_FORMAT_INT64) => w = unsafe { v.u.int64 },
                ("h", MPV_FORMAT_INT64) => h = unsafe { v.u.int64 },
                ("stride", MPV_FORMAT_INT64) => stride = unsafe { v.u.int64 },
                ("format", MPV_FORMAT_STRING) => format = unsafe { CStr::from_ptr(v.u.string) }.to_string_lossy().into_owned(),
                ("data", MPV_FORMAT_BYTE_ARRAY) => {
                    let ba = unsafe { &*v.u.ba };
                    data = unsafe { std::slice::from_raw_parts(ba.data as *const u8, ba.size) }.to_vec();
                }
                _ => {}
            }
        }
        if w <= 0 || h <= 0 || stride < w * 4 || data.len() < (stride * h) as usize {
            bail!("screenshot-raw returned an empty or inconsistent picture ({w}x{h}, stride {stride}, {} bytes)", data.len());
        }
        Ok((w as u32, h as u32, stride as usize, format, data))
    })();
    unsafe { (vtable.free_node_contents)(&mut node) };
    let (w, h, stride, format, data) = result?;
    // "bgr0" is mpv's default for screenshot-raw; "rgb0" would only swap the channels
    let blue_first = format != "rgb0";
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h as usize {
        let row = &data[y * stride..y * stride + w as usize * 4];
        for px in row.chunks_exact(4) {
            if blue_first {
                rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            } else {
                rgb.extend_from_slice(&[px[0], px[1], px[2]]);
            }
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| anyhow!("JPEG encoding failed: {e}"))?;
    Ok(out)
}

struct MpvVTable {
    _lib: Library,
    create: unsafe extern "C" fn() -> *mut c_void,
    initialize: unsafe extern "C" fn(ctx: *mut c_void) -> c_int,
    terminate_destroy: unsafe extern "C" fn(ctx: *mut c_void),
    set_option_string:
        unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char, data: *const c_char) -> c_int,
    command: unsafe extern "C" fn(ctx: *mut c_void, args: *const *const c_char) -> c_int,
    command_ret: unsafe extern "C" fn(ctx: *mut c_void, args: *const *const c_char, result: *mut MpvNode) -> c_int,
    free_node_contents: unsafe extern "C" fn(node: *mut MpvNode),
    set_property: unsafe extern "C" fn(
        ctx: *mut c_void,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    set_property_string:
        unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char, data: *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(
        ctx: *mut c_void,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    wait_event: unsafe extern "C" fn(ctx: *mut c_void, timeout: c_double) -> *mut MpvEvent,
    free: unsafe extern "C" fn(data: *mut c_void),
    render_context_create: unsafe extern "C" fn(
        res: *mut *mut c_void,
        mpv: *mut c_void,
        params: *mut MpvRenderParam,
    ) -> c_int,
    render_context_set_update_callback: unsafe extern "C" fn(
        ctx: *mut c_void,
        callback: Option<MpvUpdateFn>,
        callback_ctx: *mut c_void,
    ),
    render_context_update: unsafe extern "C" fn(ctx: *mut c_void) -> u64,
    render_context_render:
        unsafe extern "C" fn(ctx: *mut c_void, params: *mut MpvRenderParam) -> c_int,
    render_context_free: unsafe extern "C" fn(ctx: *mut c_void),
}

impl MpvVTable {
    unsafe fn load() -> Result<(Self, PathBuf)> {
        let candidates = candidate_dll_paths();
        let mut last_err = String::new();

        for path in candidates {
            match unsafe { Library::new(&path) } {
                Ok(lib) => {
                    let vtable = unsafe {
                        Self {
                            create: *lib.get(b"mpv_create\0")?,
                            initialize: *lib.get(b"mpv_initialize\0")?,
                            terminate_destroy: *lib.get(b"mpv_terminate_destroy\0")?,
                            set_option_string: *lib.get(b"mpv_set_option_string\0")?,
                            command: *lib.get(b"mpv_command\0")?,
                            command_ret: *lib.get(b"mpv_command_ret\0")?,
                            free_node_contents: *lib.get(b"mpv_free_node_contents\0")?,
                            set_property: *lib.get(b"mpv_set_property\0")?,
                            set_property_string: *lib.get(b"mpv_set_property_string\0")?,
                            get_property: *lib.get(b"mpv_get_property\0")?,
                            wait_event: *lib.get(b"mpv_wait_event\0")?,
                            free: *lib.get(b"mpv_free\0")?,
                            render_context_create: *lib.get(b"mpv_render_context_create\0")?,
                            render_context_set_update_callback: *lib
                                .get(b"mpv_render_context_set_update_callback\0")?,
                            render_context_update: *lib.get(b"mpv_render_context_update\0")?,
                            render_context_render: *lib.get(b"mpv_render_context_render\0")?,
                            render_context_free: *lib.get(b"mpv_render_context_free\0")?,
                            _lib: lib,
                        }
                    };
                    return Ok((vtable, path));
                }
                Err(e) => {
                    last_err = e.to_string();
                }
            }
        }

        bail!(
            "libmpv not found ({last_err}). Windows: place `libmpv-2.dll` next to Mirukana.exe (scripts/setup-libmpv.ps1). macOS: the application bundle ships it in Contents/Frameworks (or `brew install mpv`). Linux: install libmpv2."
        )
    }
}

fn candidate_dll_paths() -> Vec<PathBuf> {
    let mut list = Vec::new();
    let names: &[&str] = if cfg!(target_os = "windows") {
        &["libmpv-2.dll", "mpv-2.dll", "mpv-1.dll", "libmpv.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for name in names {
            list.push(dir.join(name));
        }
        if let Some(parent) = dir.parent() {
            for name in names {
                list.push(parent.join(name));
            }
            if let Some(root) = parent.parent() {
                for name in names {
                    list.push(root.join(name));
                }
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        for name in names {
            list.push(cwd.join(name));
            list.push(cwd.join("bin").join(name));
        }
    }

    // Homebrew (Intel: /usr/local, Apple Silicon: /opt/homebrew), the app bundle and the usual Unix library directories.
    #[cfg(not(target_os = "windows"))]
    {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            dirs.push(dir.join("../Frameworks"));
            dirs.push(dir.join("../Resources"));
            dirs.push(dir.join("lib"));
        }
        for d in ["/usr/local/lib", "/opt/homebrew/lib", "/usr/lib", "/usr/lib/x86_64-linux-gnu"] {
            dirs.push(PathBuf::from(d));
        }
        for d in dirs {
            for name in names {
                list.push(d.join(name));
            }
        }
    }

    for name in names {
        list.push(PathBuf::from(name));
    }
    list
}

#[cfg(target_os = "windows")]
unsafe extern "C" fn gl_get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    #[link(name = "opengl32")]
    unsafe extern "system" {
        fn wglGetProcAddress(lpszProc: *const c_char) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(lpModuleName: *const c_char) -> *mut c_void;
        fn LoadLibraryA(lpLibFileName: *const c_char) -> *mut c_void;
        fn GetProcAddress(hModule: *mut c_void, lpProcName: *const c_char) -> *mut c_void;
    }

    let p = unsafe { wglGetProcAddress(name) };
    let addr = p as usize;
    if addr > 3 && addr != usize::MAX {
        return p;
    }

    let mut module = unsafe { GetModuleHandleA(c"opengl32.dll".as_ptr()) };
    if module.is_null() {
        module = unsafe { LoadLibraryA(c"opengl32.dll".as_ptr()) };
    }
    if module.is_null() {
        return ptr::null_mut();
    }
    unsafe { GetProcAddress(module, name) }
}

#[cfg(not(target_os = "windows"))]
unsafe extern "C" fn gl_get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if cfg!(target_os = "linux") {
        if let Ok(lib) = unsafe { Library::new("libGL.so.1") }
            && let Ok(sym) = unsafe {
                lib.get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(
                    b"glXGetProcAddressARB\0",
                )
            }
        {
            let ptr = unsafe { sym(name) };
            std::mem::forget(lib);
            return ptr;
        }
    }
    #[cfg(target_os = "macos")]
    {
        // macOS has no *GetProcAddress: the OpenGL framework exports every function as a plain symbol
        static GL: std::sync::OnceLock<Option<Library>> = std::sync::OnceLock::new();
        let lib = GL.get_or_init(|| unsafe { Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL").ok() });
        if let Some(lib) = lib
            && !name.is_null()
        {
            let sym = unsafe { std::ffi::CStr::from_ptr(name) }.to_bytes_with_nul();
            if let Ok(f) = unsafe { lib.get::<*mut c_void>(sym) } {
                return *f;
            }
        }
    }
    ptr::null_mut()
}

struct UpdateCallbackState {
    dirty: AtomicBool,
    egui_ctx: egui::Context,
}

unsafe extern "C" fn on_mpv_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let state = unsafe { &*(cb_ctx as *const UpdateCallbackState) };
    state.dirty.store(true, Ordering::Release);
    state.egui_ctx.request_repaint();
}

/// Informations sur une piste embarquée (audio ou sous-titre) dans un `.mkv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaTrackInfo {
    pub id: i64,
    pub track_type: String,
    pub lang: String,
    pub title: String,
    pub codec: String,
    pub selected: bool,
}

impl MediaTrackInfo {
    pub fn display_label(&self) -> String {
        match (self.lang.is_empty(), self.title.is_empty()) {
            (false, false) => format!("#{} [{}] {}", self.id, self.lang, self.title),
            (false, true) => format!("#{} [{}]", self.id, self.lang),
            (true, false) => format!("#{} {}", self.id, self.title),
            (true, true) => format!("Track #{}", self.id),
        }
    }

    /// Indique si la piste de sous-titres est sous forme d'images (Blu-ray PGS / DVD VobSub)
    /// plutôt que du texte découpable.
    pub fn is_bitmap_sub(&self) -> bool {
        let c = self.codec.to_ascii_lowercase();
        c.contains("pgs") || c.contains("dvd_subtitle") || c.contains("vobsub") || c.contains("dvb_subtitle")
    }

    pub fn is_japanese_lang(&self) -> bool {
        let l = self.lang.to_ascii_lowercase();
        let t = self.title.to_ascii_lowercase();
        matches!(l.as_str(), "jpn" | "ja" | "jp" | "japanese")
            || l.starts_with("ja-")
            || l.starts_with("jpn-")
            || t.contains("jap")
            || self.title.contains("日本語")
    }

    pub fn is_french_lang(&self) -> bool {
        let l = self.lang.to_ascii_lowercase();
        let t = self.title.to_ascii_lowercase();
        matches!(l.as_str(), "fre" | "fra" | "fr" | "french")
            || l.starts_with("fr-")
            || t.contains("fran")
            || t.contains("vostfr")
            || t.contains("vf")
    }

    pub fn is_english_lang(&self) -> bool {
        let l = self.lang.to_ascii_lowercase();
        let t = self.title.to_ascii_lowercase();
        matches!(l.as_str(), "eng" | "en" | "english")
            || l.starts_with("en-")
            || t.contains("english")
    }

    /// Indique si la piste ne contient que les panneaux/chansons ("Signs / Songs / Forced")
    /// plutôt que les dialogues complets de l'épisode.
    pub fn is_signs_only(&self) -> bool {
        let t = self.title.to_ascii_lowercase();
        (t.contains("sign") || t.contains("song") || t.contains("forced") || t.contains("panneau"))
            && !t.contains("dialog")
            && !t.contains("full")
            && !t.contains("complet")
    }
}

/// Sous-titre embarqué actuellement décodé par `mpv`.
#[derive(Debug, Clone, Default)]
pub struct LiveMpvSubs {
    pub primary_text: String,
    pub primary_start: Option<f64>,
    pub primary_end: Option<f64>,
    pub secondary_text: String,
    pub secondary_start: Option<f64>,
    pub secondary_end: Option<f64>,
}

pub type GlProcFn = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

unsafe extern "C" fn tramp_get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if !ctx.is_null() && !name.is_null() {
        let cb = unsafe { &*(ctx as *const GlProcFn) };
        let p = cb(unsafe { CStr::from_ptr(name) }) as *mut c_void;
        if !p.is_null() {
            return p;
        }
    }
    unsafe { gl_get_proc_address(ptr::null_mut(), name) }
}

/// Configure les options de décodage de sous-titres sur une instance `mpv` :
///IMPORTANT : dans `mpv` récent (2025+), `sub-visibility=no` désactive le décodage de `sub-text` !
/// On garde donc `sub-visibility=yes` + `subs-with-matching-audio=yes`, tout en rendant
/// l'OSD texte interne de `mpv` invisible pour laisser Mirukana dessiner ses Furigana interactifs.
unsafe fn configure_subtitle_options(vtable: &MpvVTable, mpv_handle: *mut c_void) {
    unsafe {
        set_opt(vtable, mpv_handle, "subs-with-matching-audio", "yes");
        set_opt(vtable, mpv_handle, "alang", "jpn,ja,ja-JP,jp");
        set_opt(
            vtable,
            mpv_handle,
            "slang",
            "jpn,ja,ja-JP,jp,fre,fr,fra,fr-FR,eng,en,en-US",
        );
        set_opt(vtable, mpv_handle, "sub-visibility", "yes");
        set_opt(vtable, mpv_handle, "secondary-sub-visibility", "no");
        // Masquer le texte dessiné par libass/mpv sans couper le décodeur `sub-text` :
        set_opt(vtable, mpv_handle, "sub-ass-override", "strip");
        set_opt(vtable, mpv_handle, "sub-scale", "0.001");
        set_opt(vtable, mpv_handle, "sub-color", "#00000000");
        set_opt(vtable, mpv_handle, "sub-border-color", "#00000000");
        set_opt(vtable, mpv_handle, "sub-shadow-color", "#00000000");
        set_opt(vtable, mpv_handle, "sub-back-color", "#00000000");
    }
}

/// Who paints the subtitles (see [`MpvGlPlayer::set_sub_draw_mode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubDrawMode {
    Hidden,
    Bitmap,
    Official,
}

/// Lecteur vidéo matériel `libmpv` couplé à un Framebuffer OpenGL (`glow`) pour `egui`.
pub struct MpvGlPlayer {
    vtable: MpvVTable,
    pub loaded_dll_path: PathBuf,
    mpv_handle: *mut c_void,
    render_ctx: *mut c_void,
    cb_state: Arc<UpdateCallbackState>,
    _proc_fn: Option<Box<GlProcFn>>,
    fbo: glow::NativeFramebuffer,
    tex: glow::NativeTexture,
    tex_size: (u32, u32),
    fbo_internal_format: u32,
    pub egui_tex_id: Option<egui::TextureId>,
    native_osd_shown: bool,
    sub_mode: SubDrawMode,
    /// mpv options of the "official" look (style override, size, weight, outline), applied whenever mpv paints the subtitles itself.
    official_look: Vec<(String, String)>,
}

impl MpvGlPlayer {
    /// Initializes `libmpv`, the OpenGL render context, and the FBO texture registered with `egui`.
    pub fn new(
        gl: &Arc<glow::Context>,
        egui_ctx: egui::Context,
        proc_fn: Option<GlProcFn>,
        mut register_tex: impl FnMut(glow::NativeTexture) -> egui::TextureId,
    ) -> Result<Self> {
        let (vtable, loaded_dll_path) = unsafe { MpvVTable::load()? };

        let mpv_handle = unsafe { (vtable.create)() };
        if mpv_handle.is_null() {
            bail!("mpv_create() failed");
        }

        unsafe {
            set_opt(&vtable, mpv_handle, "vo", "libmpv");
            // diagnostics: MIRUKANA_MPV_LOG=/path/to/file writes libmpv's own log there
            if let Ok(f) = std::env::var("MIRUKANA_MPV_LOG") {
                set_opt(&vtable, mpv_handle, "log-file", &f);
                set_opt(&vtable, mpv_handle, "msg-level", "all=v");
            }
            set_opt(&vtable, mpv_handle, "hwdec", "auto-safe");
            // the application finds and loads subtitle files itself: mpv must not pick up the ones lying next to a local video
            set_opt(&vtable, mpv_handle, "sub-auto", "no");
            set_opt(&vtable, mpv_handle, "keep-open", "yes");
            // Torrent streaming over loopback HTTP: generous read-ahead, patient network timeout
            // (pieces can take a while to arrive) and a short initial buffer before playback.
            set_opt(&vtable, mpv_handle, "cache", "yes");
            set_opt(&vtable, mpv_handle, "demuxer-max-bytes", "200MiB");
            set_opt(&vtable, mpv_handle, "demuxer-max-back-bytes", "50MiB");
            set_opt(&vtable, mpv_handle, "demuxer-readahead-secs", "200");
            set_opt(&vtable, mpv_handle, "network-timeout", "300");
            set_opt(&vtable, mpv_handle, "cache-pause-initial", "yes");
            set_opt(&vtable, mpv_handle, "cache-pause-wait", "4");
            set_opt(&vtable, mpv_handle, "deinterlace", "auto");
            set_opt(&vtable, mpv_handle, "scale", "spline36");
            set_opt(&vtable, mpv_handle, "cscale", "spline36");
            set_opt(&vtable, mpv_handle, "dscale", "mitchell");
            set_opt(&vtable, mpv_handle, "correct-downscaling", "yes");
            set_opt(&vtable, mpv_handle, "sigmoid-upscaling", "yes");
            set_opt(&vtable, mpv_handle, "dither-depth", "auto");
            set_opt(&vtable, mpv_handle, "deband", "yes");
            set_opt(&vtable, mpv_handle, "screenshot-format", "jpg");
            set_opt(&vtable, mpv_handle, "screenshot-jpeg-quality", "88");
            configure_subtitle_options(&vtable, mpv_handle);

            let rc = (vtable.initialize)(mpv_handle);
            if rc < 0 {
                (vtable.terminate_destroy)(mpv_handle);
                bail!("mpv_initialize() failed (code {rc})");
            }
        }

        let boxed_proc = proc_fn.map(Box::new);
        let proc_ctx_ptr = boxed_proc
            .as_ref()
            .map(|b| (&**b as *const GlProcFn) as *mut c_void)
            .unwrap_or(ptr::null_mut());

        let mut gl_init = MpvOpenGlInitParams {
            get_proc_address: Some(tramp_get_proc_address),
            get_proc_address_ctx: proc_ctx_ptr,
        };
        let api_type = c"opengl";
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut gl_init as *mut MpvOpenGlInitParams).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let mut render_ctx: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            (vtable.render_context_create)(&mut render_ctx, mpv_handle, params.as_mut_ptr())
        };
        if rc < 0 || render_ctx.is_null() {
            unsafe { (vtable.terminate_destroy)(mpv_handle) };
            bail!("mpv_render_context_create() failed (code {rc})");
        }

        let cb_state = Arc::new(UpdateCallbackState {
            dirty: AtomicBool::new(true),
            egui_ctx,
        });
        unsafe {
            (vtable.render_context_set_update_callback)(
                render_ctx,
                Some(on_mpv_render_update),
                Arc::as_ptr(&cb_state) as *mut c_void,
            );
        }

        let initial_w = 1280u32;
        let initial_h = 720u32;
        let (fbo, tex, fbo_internal_format) =
            unsafe { create_fbo_and_texture(gl, initial_w, initial_h)? };
        let egui_tex_id = Some(register_tex(tex));

        Ok(Self {
            vtable,
            loaded_dll_path,
            mpv_handle,
            render_ctx,
            cb_state,
            _proc_fn: boxed_proc,
            fbo,
            tex,
            tex_size: (initial_w, initial_h),
            fbo_internal_format,
            egui_tex_id,
            native_osd_shown: false,
            sub_mode: SubDrawMode::Hidden,
            official_look: Vec::new(),
        })
    }

    /// Active l'affichage natif des sous-titres par `mpv` uniquement pour les pistes images (PGS / VobSub),
    /// et le masque pour les pistes texte afin que l'overlay interactif Mirukana prenne le relais.
    pub fn set_native_bitmap_sub_mode(&mut self, enable_native: bool) {
        self.set_sub_draw_mode(if enable_native { SubDrawMode::Bitmap } else { SubDrawMode::Hidden });
    }

    /// Who draws the subtitles: Mirukana (mpv keeps decoding but paints nothing), mpv for picture subtitles, or mpv with the
    /// file's own ASS styles exactly as authored ("official": the application only adds invisible click boxes on top).
    pub fn set_sub_draw_mode(&mut self, mode: SubDrawMode) {
        if self.sub_mode == mode {
            return;
        }
        self.sub_mode = mode;
        self.native_osd_shown = mode != SubDrawMode::Hidden;
        match mode {
            SubDrawMode::Bitmap => {
                self.set_prop_str("sub-scale", "1.0");
                self.set_prop_str("sub-ass-override", "yes");
                self.set_prop_str("sub-color", "#FFFFFFFF");
                self.set_prop_str("sub-border-color", "#FF000000");
            }
            SubDrawMode::Official => {
                self.set_prop_str("sub-scale", "1.0");
                self.set_prop_str("sub-ass-override", "no");
                self.set_prop_str("sub-color", "#FFFFFFFF");
                self.set_prop_str("sub-border-color", "#FF000000");
                self.set_prop_str("sub-shadow-color", "#FF000000");
                self.set_prop_str("sub-back-color", "#00000000");
                self.apply_official_look();
            }
            SubDrawMode::Hidden => {
                self.set_prop_str("sub-ass-override", "strip");
                self.set_prop_str("sub-scale", "0.001");
                self.set_prop_str("sub-color", "#00000000");
                self.set_prop_str("sub-border-color", "#00000000");
                self.set_prop_str("sub-shadow-color", "#00000000");
                self.set_prop_str("sub-back-color", "#00000000");
            }
        }
        self.refresh_if_paused();
    }

    /// Sets how mpv paints the subtitles in the official mode (the same options must be given to the measuring probe).
    pub fn set_official_look(&mut self, options: Vec<(String, String)>) {
        if self.official_look == options {
            return;
        }
        self.official_look = options;
        if self.sub_mode == SubDrawMode::Official {
            self.apply_official_look();
            self.refresh_if_paused();
        }
    }

    fn apply_official_look(&self) {
        for (k, v) in &self.official_look {
            self.set_prop_str(k, v);
        }
    }

    /// Adds a subtitle file as a track and selects it (the previous external ones are removed first).
    pub fn add_subtitle_file(&self, path: &Path) -> Result<()> {
        let p = path.to_str().ok_or_else(|| anyhow!("Non-UTF-8 subtitle path"))?;
        let remove = CString::new("sub-remove")?;
        let r = [remove.as_ptr(), ptr::null()];
        // removing when there is none is an error we do not care about
        unsafe { (self.vtable.command)(self.mpv_handle, r.as_ptr()) };
        let cmd = CString::new("sub-add")?;
        let arg = CString::new(p)?;
        let how = CString::new("select")?;
        let ptrs = [cmd.as_ptr(), arg.as_ptr(), how.as_ptr(), ptr::null()];
        let rc = unsafe { (self.vtable.command)(self.mpv_handle, ptrs.as_ptr()) };
        if rc < 0 {
            bail!("mpv sub-add failed (code {rc})");
        }
        self.refresh_if_paused();
        Ok(())
    }

    /// Positive: the subtitles appear later (same sign as the application's `offset_sec`).
    pub fn set_sub_delay(&self, seconds: f64) {
        self.set_prop_str("sub-delay", &format!("{seconds:.3}"));
        self.refresh_if_paused();
    }

    /// Capture instantanément la frame vidéo actuelle (sans OSD/interface) au format JPEG
    /// pour l'intégrer directement dans une carte Anki.
    pub fn capture_video_screenshot_jpg(&self) -> Result<Vec<u8>> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        match unsafe { screenshot_raw_jpeg(&self.vtable, self.mpv_handle) } {
            Ok(jpg) => return Ok(jpg),
            Err(e) => log::warn!("raw screenshot failed ({e}); trying mpv's own encoder"),
        }
        // fallback: mpv's own encoder (JPEG, or PNG when the build has no JPEG encoder; the card code names the file after its content)
        let mut tmp_path = std::path::PathBuf::new();
        let mut last_rc = 0;
        for fmt in ["jpg", "png"] {
            self.set_prop_str("screenshot-format", fmt);
            tmp_path = std::env::temp_dir().join(format!("mirukana_shot_{stamp}.{fmt}"));
            let path_str = tmp_path
                .to_str()
                .ok_or_else(|| anyhow!("Non-UTF-8 temporary path"))?;
            let cmd = c"screenshot-to-file";
            let arg_path = CString::new(path_str)?;
            let mode = c"video";
            let ptrs = [cmd.as_ptr(), arg_path.as_ptr(), mode.as_ptr(), ptr::null()];
            last_rc = unsafe { (self.vtable.command)(self.mpv_handle, ptrs.as_ptr()) };
            if last_rc >= 0 {
                break;
            }
        }
        if last_rc < 0 {
            bail!("mpv video screenshot failed (code {last_rc})");
        }

        let bytes = std::fs::read(&tmp_path)
            .map_err(|e| anyhow!("Failed to read generated screenshot: {e}"))?;
        let _ = std::fs::remove_file(&tmp_path);
        if bytes.is_empty() {
            bail!("Generated video screenshot is empty");
        }
        Ok(bytes)
    }

    /// Extrait un court extrait audio WAV (mono 24 kHz) pour une carte Anki.
    pub fn extract_anki_audio_clip_wav(
        &self,
        media_path: &Path,
        start_sec: f64,
        end_sec: f64,
        audio_track_id: Option<i64>,
    ) -> Result<Vec<u8>> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let tmp_wav = std::env::temp_dir().join(format!("mirukana_clip_{stamp}.wav"));
        let start = (start_sec - 0.12).max(0.0);
        let end = (end_sec + 0.22).max(start + 0.35);

        let res = extract_audio_wav_standalone(
            media_path,
            &tmp_wav,
            Some((start, end)),
            24_000,
            audio_track_id,
        );
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp_wav);
            return Err(e);
        }
        let bytes = std::fs::read(&tmp_wav)
            .map_err(|e| anyhow!("Failed to read generated WAV clip: {e}"))?;
        let _ = std::fs::remove_file(&tmp_wav);
        if bytes.len() <= 44 {
            bail!("Generated WAV audio clip is empty");
        }
        Ok(bytes)
    }

    pub fn load_file(&self, path: &Path) -> Result<()> {
        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow!("Non-UTF-8 file path"))?;
        self.load_url(path_str)
    }

    /// Loads a file path or a stream URL (e.g. the loopback torrent streaming server).
    pub fn load_url(&self, url: &str) -> Result<()> {
        let cmd = CString::new("loadfile")?;
        let arg = CString::new(url)?;
        let ptrs = [cmd.as_ptr(), arg.as_ptr(), ptr::null()];
        let rc = unsafe { (self.vtable.command)(self.mpv_handle, ptrs.as_ptr()) };
        if rc < 0 {
            bail!("mpv loadfile failed (code {rc})");
        }
        self.set_paused(false);
        self.cb_state.dirty.store(true, Ordering::Release);
        Ok(())
    }

    /// Met à jour la texture OpenGL si une nouvelle frame vidéo est prête ou si la taille change.
    pub fn render_frame_if_needed(&mut self, gl: &glow::Context, target_w: u32, target_h: u32) {
        let w = target_w.clamp(64, 3840);
        let h = target_h.clamp(64, 2160);

        let size_changed = self.tex_size != (w, h);
        if size_changed {
            unsafe {
                resize_texture(gl, self.tex, self.fbo_internal_format, w, h);
            }
            self.tex_size = (w, h);
        }

        let dirty = self.cb_state.dirty.swap(false, Ordering::AcqRel);
        let flags = if dirty {
            unsafe { (self.vtable.render_context_update)(self.render_ctx) }
        } else {
            0
        };

        if !size_changed && (flags & MPV_RENDER_UPDATE_FRAME == 0) {
            return;
        }

        let raw_fbo_id: NonZeroU32 = self.fbo.0;
        let mut fbo_param = MpvOpenGlFbo {
            fbo: raw_fbo_id.get() as c_int,
            w: w as c_int,
            h: h as c_int,
            internal_format: self.fbo_internal_format as c_int,
        };
        let mut flip_y: c_int = 0;
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo_param as *mut MpvOpenGlFbo).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip_y as *mut c_int).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        unsafe {
            let _ = (self.vtable.render_context_render)(self.render_ctx, params.as_mut_ptr());
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.get_flag("pause").unwrap_or(true)
    }

    pub fn set_paused(&self, paused: bool) {
        let mut val: c_int = if paused { 1 } else { 0 };
        let name = c"pause";
        unsafe {
            let _ = (self.vtable.set_property)(
                self.mpv_handle,
                name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut val as *mut c_int).cast(),
            );
        }
    }

    pub fn toggle_pause(&self) {
        self.set_paused(!self.is_paused());
    }

    pub fn time_pos(&self) -> f64 {
        self.get_double("time-pos").unwrap_or(0.0)
    }

    /// End (in seconds) of the part of the stream already buffered by the demuxer.
    pub fn cache_end_sec(&self) -> f64 {
        self.get_double("demuxer-cache-time").unwrap_or(0.0)
    }

    pub fn duration(&self) -> f64 {
        self.get_double("duration").unwrap_or(0.0)
    }

    /// Size of the video in pixels, once mpv knows it.
    pub fn video_size(&self) -> Option<(u32, u32)> {
        let w = self.get_i64("video-params/w")?;
        let h = self.get_i64("video-params/h")?;
        (w > 0 && h > 0).then_some((w as u32, h as u32))
    }

    pub fn video_aspect(&self) -> f32 {
        self.get_double("video-params/aspect")
            .filter(|&a| a > 0.2 && a < 5.0)
            .map(|a| a as f32)
            .unwrap_or(16.0 / 9.0)
    }

    pub fn seek_absolute(&self, sec: f64) {
        let cmd = c"seek";
        let pos_s = CString::new(format!("{:.3}", sec.max(0.0))).unwrap_or_default();
        let mode = c"absolute+exact";
        let ptrs = [cmd.as_ptr(), pos_s.as_ptr(), mode.as_ptr(), ptr::null()];
        unsafe {
            let _ = (self.vtable.command)(self.mpv_handle, ptrs.as_ptr());
        }
    }

    pub fn set_volume(&self, volume_pct: f64) {
        let mut v = volume_pct.clamp(0.0, 130.0);
        let name = c"volume";
        unsafe {
            let _ = (self.vtable.set_property)(
                self.mpv_handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut v as *mut c_double).cast(),
            );
        }
    }

    pub fn set_speed(&self, speed: f64) {
        let mut s = speed.clamp(0.25, 2.5);
        let name = c"speed";
        unsafe {
            let _ = (self.vtable.set_property)(
                self.mpv_handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut s as *mut c_double).cast(),
            );
        }
    }

    /// Ajuste le zoom plein-cadre (`0.0` = proportions d'origine, `1.0` = remplir tout l'écran sans bandes noires).
    pub fn set_panscan(&self, panscan: f64) {
        let mut p = panscan.clamp(0.0, 1.0);
        let name = c"panscan";
        unsafe {
            let _ = (self.vtable.set_property)(
                self.mpv_handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut p as *mut c_double).cast(),
            );
        }
        self.cb_state.dirty.store(true, Ordering::Release);
    }

    pub fn tracks(&self) -> Vec<MediaTrackInfo> {
        let count = self.get_i64("track-list/count").unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count {
            let id = self.get_i64(&format!("track-list/{i}/id")).unwrap_or(0);
            let track_type = self
                .get_string(&format!("track-list/{i}/type"))
                .unwrap_or_default();
            let lang = self
                .get_string(&format!("track-list/{i}/lang"))
                .unwrap_or_default();
            let title = self
                .get_string(&format!("track-list/{i}/title"))
                .unwrap_or_default();
            let codec = self
                .get_string(&format!("track-list/{i}/codec"))
                .unwrap_or_default();
            let selected = self
                .get_flag(&format!("track-list/{i}/selected"))
                .unwrap_or(false);
            out.push(MediaTrackInfo {
                id,
                track_type,
                lang,
                title,
                codec,
                selected,
            });
        }
        out
    }

    pub fn current_sid(&self) -> Option<i64> {
        self.get_i64("sid")
    }

    pub fn set_audio_track(&self, id: i64) {
        self.set_prop_str("aid", &id.to_string());
    }

    pub fn set_primary_sub_track(&self, id: Option<i64>) {
        match id {
            Some(v) => self.set_prop_str("sid", &v.to_string()),
            None => self.set_prop_str("sid", "no"),
        }
        self.refresh_if_paused();
    }

    pub fn set_secondary_sub_track(&self, id: Option<i64>) {
        match id {
            Some(v) => self.set_prop_str("secondary-sid", &v.to_string()),
            None => self.set_prop_str("secondary-sid", "no"),
        }
        self.refresh_if_paused();
    }

    fn refresh_if_paused(&self) {
        if self.is_paused() {
            let cmd = c"seek";
            let zero = c"0";
            let mode = c"relative+exact";
            let ptrs = [cmd.as_ptr(), zero.as_ptr(), mode.as_ptr(), ptr::null()];
            unsafe {
                let _ = (self.vtable.command)(self.mpv_handle, ptrs.as_ptr());
            }
        }
        self.cb_state.dirty.store(true, Ordering::Release);
    }

    /// Lit en direct les sous-titres embarqués décodés par `mpv`.
    pub fn poll_embedded_subs(&self) -> LiveMpvSubs {
        LiveMpvSubs {
            primary_text: self.get_string("sub-text").unwrap_or_default(),
            primary_start: self.get_double("sub-start"),
            primary_end: self.get_double("sub-end"),
            secondary_text: self.get_string("secondary-sub-text").unwrap_or_default(),
            secondary_start: self.get_double("secondary-sub-start"),
            secondary_end: self.get_double("secondary-sub-end"),
        }
    }

    fn set_prop_str(&self, name: &str, val: &str) {
        if let (Ok(n), Ok(v)) = (CString::new(name), CString::new(val)) {
            unsafe {
                let _ = (self.vtable.set_property_string)(self.mpv_handle, n.as_ptr(), v.as_ptr());
            }
        }
    }

    fn get_flag(&self, name: &str) -> Option<bool> {
        let cname = CString::new(name).ok()?;
        let mut out: c_int = 0;
        let rc = unsafe {
            (self.vtable.get_property)(
                self.mpv_handle,
                cname.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut out as *mut c_int).cast(),
            )
        };
        (rc >= 0).then_some(out != 0)
    }

    fn get_i64(&self, name: &str) -> Option<i64> {
        let cname = CString::new(name).ok()?;
        let mut out: i64 = 0;
        let rc = unsafe {
            (self.vtable.get_property)(
                self.mpv_handle,
                cname.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut out as *mut i64).cast(),
            )
        };
        (rc >= 0).then_some(out)
    }

    fn get_double(&self, name: &str) -> Option<f64> {
        let cname = CString::new(name).ok()?;
        let mut out: c_double = 0.0;
        let rc = unsafe {
            (self.vtable.get_property)(
                self.mpv_handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut out as *mut c_double).cast(),
            )
        };
        (rc >= 0).then_some(out)
    }

    fn get_string(&self, name: &str) -> Option<String> {
        let cname = CString::new(name).ok()?;
        let mut ptr_str: *mut c_char = ptr::null_mut();
        let rc = unsafe {
            (self.vtable.get_property)(
                self.mpv_handle,
                cname.as_ptr(),
                MPV_FORMAT_STRING,
                (&mut ptr_str as *mut *mut c_char).cast(),
            )
        };
        if rc < 0 || ptr_str.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr_str).to_string_lossy().into_owned() };
        unsafe {
            (self.vtable.free)(ptr_str.cast());
        }
        Some(s)
    }

    pub fn destroy_gl(&mut self, gl: &glow::Context) {
        if !self.render_ctx.is_null() {
            unsafe {
                (self.vtable.render_context_set_update_callback)(
                    self.render_ctx,
                    None,
                    ptr::null_mut(),
                );
                (self.vtable.render_context_free)(self.render_ctx);
            }
            self.render_ctx = ptr::null_mut();
        }
        unsafe {
            gl.delete_framebuffer(self.fbo);
        }
    }
}

impl Drop for MpvGlPlayer {
    fn drop(&mut self) {
        if !self.render_ctx.is_null() {
            unsafe {
                (self.vtable.render_context_set_update_callback)(
                    self.render_ctx,
                    None,
                    ptr::null_mut(),
                );
                (self.vtable.render_context_free)(self.render_ctx);
            }
            self.render_ctx = ptr::null_mut();
        }
        if !self.mpv_handle.is_null() {
            unsafe {
                (self.vtable.terminate_destroy)(self.mpv_handle);
            }
            self.mpv_handle = ptr::null_mut();
        }
    }
}

unsafe fn set_opt(vtable: &MpvVTable, handle: *mut c_void, key: &str, val: &str) -> c_int {
    if let (Ok(k), Ok(v)) = (CString::new(key), CString::new(val)) {
        unsafe { (vtable.set_option_string)(handle, k.as_ptr(), v.as_ptr()) }
    } else {
        -1
    }
}

unsafe fn create_fbo_and_texture(
    gl: &glow::Context,
    w: u32,
    h: u32,
) -> Result<(glow::NativeFramebuffer, glow::NativeTexture, u32)> {
    unsafe {
        let tex = gl
            .create_texture()
            .map_err(|e| anyhow!("gl.create_texture: {e}"))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );

        let fbo = gl
            .create_framebuffer()
            .map_err(|e| anyhow!("gl.create_framebuffer: {e}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));

        // Prefer 16-bit half-float FBO to preserve 10-bit HEVC anime color precision; fall back to RGBA8.
        let mut chosen_fmt = glow::RGBA16F;
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA16F as i32,
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            glow::HALF_FLOAT,
            glow::PixelUnpackData::Slice(None),
        );
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(tex),
            0,
        );
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            chosen_fmt = glow::RGBA8;
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w as i32,
                h as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
        }

        gl.clear_color(0.05, 0.05, 0.08, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);

        Ok((fbo, tex, chosen_fmt))
    }
}

unsafe fn resize_texture(
    gl: &glow::Context,
    tex: glow::NativeTexture,
    internal_format: u32,
    w: u32,
    h: u32,
) {
    let pixel_type = if internal_format == glow::RGBA16F {
        glow::HALF_FLOAT
    } else {
        glow::UNSIGNED_BYTE
    };
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            internal_format as i32,
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            pixel_type,
            glow::PixelUnpackData::Slice(None),
        );
        gl.bind_texture(glow::TEXTURE_2D, None);
    }
}

/// Extrait en mode headless (sans UI ni fenêtre) l'audio d'une vidéo (ou d'un extrait `[start, end]`)
/// au format WAV PCM 16-bit mono via `libmpv` (`ao=pcm`), utilisable dans n'importe quel thread.
pub fn extract_audio_wav_standalone(
    media_path: &Path,
    out_wav_path: &Path,
    clip_range_sec: Option<(f64, f64)>,
    sample_rate: u32,
    audio_track_id: Option<i64>,
) -> Result<()> {
    let media_str = media_path
        .to_str()
        .ok_or_else(|| anyhow!("Non-UTF-8 media path"))?;
    let wav_str = out_wav_path
        .to_str()
        .ok_or_else(|| anyhow!("Non-UTF-8 WAV output path"))?;

    let (vtable, _) = unsafe { MpvVTable::load()? };
    let handle = unsafe { (vtable.create)() };
    if handle.is_null() {
        bail!("mpv_create() failed for audio extraction");
    }

    let timeout_secs = match clip_range_sec {
        Some((s, e)) => 25.0 + (e - s).max(0.0) * 0.3,
        None => 240.0,
    };

    let res = (|| -> Result<()> {
        unsafe {
            set_opt(&vtable, handle, "vid", "no");
            set_opt(&vtable, handle, "sid", "no");
            set_opt(&vtable, handle, "vo", "null");
            set_opt(&vtable, handle, "keep-open", "no");

            if let Some(aid) = audio_track_id {
                set_opt(&vtable, handle, "aid", &aid.to_string());
            } else {
                set_opt(&vtable, handle, "alang", "jpn,ja,ja-JP,jp");
            }

            if let Some((s, e)) = clip_range_sec {
                let start_s = format!("{:.3}", s.max(0.0));
                let end_s = format!("{:.3}", e.max(s.max(0.0) + 0.25));
                set_opt(&vtable, handle, "start", &start_s);
                set_opt(&vtable, handle, "end", &end_s);
            }

            set_opt(&vtable, handle, "audio-channels", "mono");
            set_opt(&vtable, handle, "audio-samplerate", &sample_rate.to_string());
            set_opt(&vtable, handle, "audio-format", "s16");
            set_opt(&vtable, handle, "ao", "pcm");
            set_opt(&vtable, handle, "ao-pcm-waveheader", "yes");
            set_opt(&vtable, handle, "ao-pcm-file", wav_str);

            let rc = (vtable.initialize)(handle);
            if rc < 0 {
                bail!("mpv_initialize() audio headless a échoué (code {rc})");
            }

            let cmd_load = c"loadfile";
            let arg_media = CString::new(media_str)?;
            let ptrs = [cmd_load.as_ptr(), arg_media.as_ptr(), ptr::null()];
            let rc_load = (vtable.command)(handle, ptrs.as_ptr());
            if rc_load < 0 {
                bail!("Échec loadfile extraction audio (code {rc_load})");
            }

            let started = std::time::Instant::now();
            loop {
                if started.elapsed().as_secs_f64() > timeout_secs {
                    bail!("Timeout lors de l'extraction audio mpv");
                }
                let ev_ptr = (vtable.wait_event)(handle, 0.2);
                if ev_ptr.is_null() {
                    continue;
                }
                let ev = &*ev_ptr;
                if ev.event_id == MPV_EVENT_END_FILE {
                    if ev.error < 0 {
                        bail!("Erreur mpv pendant l'extraction audio (code {})", ev.error);
                    }
                    break;
                }
                if ev.event_id == MPV_EVENT_SHUTDOWN {
                    break;
                }
            }
        }
        Ok(())
    })();

    unsafe {
        (vtable.terminate_destroy)(handle);
    }

    res?;

    let meta = std::fs::metadata(out_wav_path)
        .map_err(|e| anyhow!("WAV file missing after audio extraction: {e}"))?;
    if meta.len() <= 44 {
        bail!("Extracted WAV file is empty ({} bytes)", meta.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vérifie avec la vraie DLL `libmpv-2.dll` que toutes nos options de sous-titres
    /// sont acceptées et que `sub-text` décode bien les répliques quand `sub-visibility=yes` !
    #[test]
    fn test_libmpv_subtitle_decoding_live() {
        let Ok((vtable, _)) = (unsafe { MpvVTable::load() }) else {
            return; // Ignoré si libmpv-2.dll n'est pas installé sur la machine de CI
        };

        unsafe {
            let handle = (vtable.create)();
            assert!(!handle.is_null());

            assert!(set_opt(&vtable, handle, "vo", "null") >= 0);
            assert!(set_opt(&vtable, handle, "ao", "null") >= 0);
            configure_subtitle_options(&vtable, handle);
            assert!((vtable.initialize)(handle) >= 0);

            // Créer un petit fichier SRT temporaire et le charger sur une source lavfi color
            let tmp_srt = std::env::temp_dir().join("mirukana_test_sub.srt");
            std::fs::write(
                &tmp_srt,
                "1\n00:00:00,000 --> 00:00:05,000\n魔法の世界だよ\n",
            )
            .unwrap();

            // a small black grey-scale Y4M video written here (not every libmpv build has the lavfi generators)
            let tmp_y4m = std::env::temp_dir().join("mirukana_test_black.y4m");
            {
                let mut data = b"YUV4MPEG2 W320 H240 F1:1 Ip A1:1 Cmono\n".to_vec();
                for _ in 0..6 {
                    data.extend_from_slice(b"FRAME\n");
                    data.resize(data.len() + 320 * 240, 0);
                }
                std::fs::write(&tmp_y4m, data).unwrap();
            }
            let cmd_load = c"loadfile";
            let y4m_c = CString::new(tmp_y4m.to_str().unwrap()).unwrap();
            let ptrs = [cmd_load.as_ptr(), y4m_c.as_ptr(), ptr::null()];
            assert!((vtable.command)(handle, ptrs.as_ptr()) >= 0);

            std::thread::sleep(std::time::Duration::from_millis(250));

            let cmd_sub = c"sub-add";
            let srt_c = CString::new(tmp_srt.to_str().unwrap()).unwrap();
            let sub_ptrs = [cmd_sub.as_ptr(), srt_c.as_ptr(), ptr::null()];
            let _ = (vtable.command)(handle, sub_ptrs.as_ptr());

            let mut decoded = String::new();
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let mut ptr_str: *mut c_char = ptr::null_mut();
                let rc = (vtable.get_property)(
                    handle,
                    c"sub-text".as_ptr(),
                    MPV_FORMAT_STRING,
                    (&mut ptr_str as *mut *mut c_char).cast(),
                );
                if rc >= 0 && !ptr_str.is_null() {
                    let s = CStr::from_ptr(ptr_str).to_string_lossy().into_owned();
                    (vtable.free)(ptr_str.cast());
                    if !s.trim().is_empty() {
                        decoded = s;
                        break;
                    }
                }
            }

            // Capture d'une image vidéo : pixels bruts de libmpv encodés en JPEG ici (marche même sans encodeur dans libmpv)
            let tmp_jpg = std::env::temp_dir().join("mirukana_test_frame.jpg");
            let jpg = screenshot_raw_jpeg(&vtable, handle).expect("screenshot-raw");
            assert_eq!(&jpg[0..2], &[0xFF, 0xD8], "a JPEG starts with FF D8");
            std::fs::write(&tmp_jpg, &jpg).unwrap();
            let shot_bytes = std::fs::read(&tmp_jpg).unwrap_or_default();
            assert!(shot_bytes.len() > 100, "JPEG screenshot should not be empty");

            let _ = std::fs::remove_file(&tmp_jpg);
            let _ = std::fs::remove_file(&tmp_srt);
            let _ = std::fs::remove_file(&tmp_y4m);
            (vtable.terminate_destroy)(handle);

            assert_eq!(decoded.trim(), "魔法の世界だよ");
        }
    }

    #[test]
    fn test_extract_audio_wav_standalone() {
        if unsafe { MpvVTable::load() }.is_err() {
            return;
        }
        let tmp_wav = std::env::temp_dir().join("mirukana_test_audio.wav");
        let _ = std::fs::remove_file(&tmp_wav);

        // the input is a WAV written here: not every libmpv build has the `sine` generator
        let src = std::env::temp_dir().join("mirukana_test_source.wav");
        {
            let rate = 44_100u32;
            let n = rate * 2;
            let mut data: Vec<u8> = Vec::new();
            for i in 0..n {
                let v = ((i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16;
                data.extend_from_slice(&v.to_le_bytes());
            }
            let mut f = Vec::new();
            f.extend_from_slice(b"RIFF");
            f.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
            f.extend_from_slice(b"WAVEfmt ");
            f.extend_from_slice(&16u32.to_le_bytes());
            f.extend_from_slice(&1u16.to_le_bytes()); // PCM
            f.extend_from_slice(&1u16.to_le_bytes()); // mono
            f.extend_from_slice(&rate.to_le_bytes());
            f.extend_from_slice(&(rate * 2).to_le_bytes());
            f.extend_from_slice(&2u16.to_le_bytes());
            f.extend_from_slice(&16u16.to_le_bytes());
            f.extend_from_slice(b"data");
            f.extend_from_slice(&(data.len() as u32).to_le_bytes());
            f.extend_from_slice(&data);
            std::fs::write(&src, f).unwrap();
        }
        extract_audio_wav_standalone(
            &src,
            &tmp_wav,
            Some((0.2, 1.2)),
            16_000,
            None,
        )
        .expect("headless WAV extraction should succeed");

        let bytes = std::fs::read(&tmp_wav).unwrap();
        let _ = std::fs::remove_file(&tmp_wav);
        assert!(bytes.len() > 10_000, "WAV too small: {}", bytes.len());
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
    }
}
