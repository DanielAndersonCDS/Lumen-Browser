//! Lumen: a very light, bright, single-window browser. WebView2 on Windows 11.
//! Design rules: one idle event loop (zero CPU), lazy tab webviews, sleeping
//! background tabs, no favicons, no extensions, no background services.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod adblock;
mod icons;
mod scripts;
mod store;
mod update;
mod vault;

use serde_json::{json, Value};
use std::{
    cell::Cell,
    collections::HashSet,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    borrow::Cow,
    collections::{hash_map::RandomState, HashMap},
    hash::{BuildHasher, Hasher},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Theme, Window, WindowBuilder},
};
use wry::{
    dpi::{LogicalPosition, LogicalSize as LS},
    http::Response,
    NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, Rect, WebContext, WebView, WebViewBuilder,
};

// ---- embedded assets (the whole browser is one .exe) -----------------------
static UI_HTML: &str = include_str!("../assets/ui.html");
static F_REG: &[u8] = include_bytes!("../assets/JetBrainsMono-Regular.woff2");
static F_MED: &[u8] = include_bytes!("../assets/JetBrainsMono-Medium.woff2");
static F_BOLD: &[u8] = include_bytes!("../assets/JetBrainsMono-Bold.woff2");
static KEYS_JS: &str = include_str!("../assets/keys.js");
static HIDE_JS: &str = include_str!("../assets/hide.js");
static ADBLOCK_JS: &str = include_str!("../assets/adblock.js");
static READER_JS: &str = include_str!("../assets/reader.js");
static PICKER_JS: &str = include_str!("../assets/picker.js");
static FAVICON_JS: &str = include_str!("../assets/favicon.js");
static SITELOOK_JS: &str = include_str!("../assets/sitelook.js");
static PM_JS: &str = include_str!("../assets/pm.js");
static FILL_JS: &str = include_str!("../assets/fill.js");
const SPLIT_GAP: f64 = 6.0;
const SPLIT_TOP: f64 = 6.0;
// Recent real pop-up windows (window.open with a size), for the limiter.
static POPUPS: std::sync::Mutex<Vec<Instant>> = std::sync::Mutex::new(Vec::new());
static ICON_PNG: &[u8] = include_bytes!("../assets/icon-96.png");
static ICON_RGBA: &[u8] = include_bytes!("../assets/icon-64.rgba");

#[cfg(windows)]
const UI_ORIGIN: &str = "http://lumen.localhost/";
#[cfg(not(windows))]
const UI_ORIGIN: &str = "lumen://localhost/";
#[cfg(windows)]
const UI_URL: &str = "http://lumen.localhost/ui.html";
#[cfg(not(windows))]
const UI_URL_NIX: &str = "lumen://localhost/ui.html";

// Strict policy for the browser's own UI page: nothing external, no network.
const UI_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; font-src 'self'; connect-src 'none'; img-src 'self' data:; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

// Files that run code when opened. Blocked from auto-saving unless settings.json allows it.
const RISKY_EXT: &[&str] = &[
    "exe", "msi", "msix", "msixbundle", "appx", "bat", "cmd", "com", "scr", "pif", "ps1", "psm1", "vbs", "vbe",
    "js", "jse", "wsf", "wsh", "hta", "lnk", "jar", "reg", "dll", "cpl", "msp", "gadget", "inf", "url", "vhd", "vhdx",
    "scf", "msc", "chm", "application", "appref-ms", "settingcontent-ms", "library-ms", "search-ms", "diagcab", "iso", "img",
    "xll", "wll", "sct", "ws", "msh", "msh1", "msh2", "mshxml", "ps1xml", "ps2", "ps2xml", "psc1", "psc2", "mst", "ade", "adp",
    "cer", "crt", "pfx", "sys", "drv", "ocx", "vb", "vbscript", "docm", "xlsm", "pptm", "dotm", "xlam", "ppam", "iqy", "slk",
];

/// True for names that would run code. Windows ignores trailing dots and spaces ("a.exe." is "a.exe") and ":" starts an
/// alternate data stream, so those are normalised or refused before the extension is looked at.
fn risky_name(name: &str) -> bool {
    if name.contains(':') {
        return true;
    }
    let n = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    let ext = Path::new(&n).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    RISKY_EXT.contains(&ext.as_str())
}

const TAB_KEYS: &[&str] = &[
    "address", "new", "private", "close", "reopen", "next", "prev", "bookmark", "history", "bookmarks", "fold",
    "reader", "hide", "unhide", "settings", "fill", "split", "tab1", "tab2", "tab3", "tab4", "tab5", "tab6", "tab7", "tab8", "tab9",
];

// Same flags for every webview (WebView2 requires that when sharing a profile).
// Low-end-device mode is NOT on by default: it caps the JS heap at about 256 MB and slows heavy sites.
static LOW_MEM: AtomicBool = AtomicBool::new(false);
// 0 = light, 1 = dark, 2 = follow system
static THEME: AtomicU8 = AtomicU8::new(0);
// Custom UI colors as JSON ("null" when none), so the UI page can paint them from its first frame.
static AUTO_UPDATE: AtomicBool = AtomicBool::new(true);
static COLORS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

const COLOR_KEYS: [&str; 4] = ["accent", "bg", "side", "text"];

fn lum(h: &str) -> Option<f64> {
    let h = h.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let c = |i: usize| -> Option<f64> {
        let v = u8::from_str_radix(h.get(i..i + 2)?, 16).ok()? as f64 / 255.0;
        Some(if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) })
    };
    Some(0.2126 * c(0)? + 0.7152 * c(2)? + 0.0722 * c(4)?)
}

fn contrast(a: &str, b: &str) -> Option<f64> {
    let (x, y) = (lum(a)?, lum(b)?);
    Some((x.max(y) + 0.05) / (x.min(y) + 0.05))
}

/// Accepts a full set of four #rrggbb colors that stay readable. Returns None otherwise.
fn valid_colors(v: &Value) -> Option<Value> {
    let o = v.as_object()?;
    let mut out = serde_json::Map::new();
    for k in COLOR_KEYS {
        let c = o.get(k)?.as_str()?.to_ascii_lowercase();
        lum(&c)?;
        out.insert(k.to_string(), json!(c));
    }
    let g = |k: &str| out[k].as_str().unwrap_or("#000000").to_string();
    let (a, b, sd, t) = (g("accent"), g("bg"), g("side"), g("text"));
    (contrast(&t, &b)? >= 4.0 && contrast(&t, &sd)? >= 3.5 && contrast(&a, &b)? >= 2.5).then(|| Value::Object(out))
}

#[cfg(windows)]
fn wv2_args() -> String {
    let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI,msEdgeShoppingUi --no-pings");
    if LOW_MEM.load(Ordering::Relaxed) {
        a.push_str(" --enable-low-end-device-mode");
    }
    a
}

fn theme_id(name: &str) -> u8 {
    match name {
        "dark" => 1,
        "system" => 2,
        _ => 0,
    }
}

fn theme_name() -> &'static str {
    match THEME.load(Ordering::Relaxed) {
        1 => "dark",
        2 => "system",
        _ => "light",
    }
}

fn bg_color() -> (u8, u8, u8, u8) {
    if THEME.load(Ordering::Relaxed) == 1 {
        (20, 22, 27, 255)
    } else {
        (255, 255, 255, 255)
    }
}

const SIDEBAR_W: f64 = 240.0;
// Height of the horizontal browser chrome (tab strip + toolbar) when the "top" layout is used.
const TOPBAR_H: f64 = 76.0;

enum Ev {
    Ui(Value),
    Tab(u64, Value),
    Title(u64, String),
    Load(u64, bool, String),
    Open(String),
    Toast(String),
    Update(update::Outcome),
    Icon(String, Option<String>),
    Tick,
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    pinned: bool,
    private: bool,
    loading: bool,
    group: u64,
    used: Instant,
    wv: Option<WebView>,
}

struct PmPending {
    tab: u64,
    host: String,
    user: String,
    pass: zeroize::Zeroizing<String>,
}

struct Group {
    id: u64,
    name: String,
    color: String,
    collapsed: bool,
}

const GROUP_COLORS: [&str; 8] = ["#2563eb", "#16a34a", "#dc2626", "#d97706", "#7c3aed", "#0891b2", "#db2777", "#4b5563"];

struct App {
    window: Window,
    ui: WebView,
    ctx: WebContext,
    proxy: EventLoopProxy<Ev>,
    tabs: Vec<Tab>,
    active: u64,
    next: u64,
    closed: Vec<(String, String)>,
    bm: Vec<(String, String)>,
    hist: Vec<(String, String)>,
    hidden: HashMap<String, Vec<String>>,
    search: String,
    sleep_after: Duration,
    adblock: Option<String>,
    sleep_min: u64,
    sw: f64,
    downloads: PathBuf,
    dirty_session: bool,
    dirty_hist: bool,
    nonce: String,
    picking: Option<u64>,
    popups: Vec<Instant>,
    allow_risky: bool,
    scripts_on: bool,
    script_prompt: bool,
    pw_set: bool,
    unlocked_until: Option<Instant>,
    fails: u32,
    lockout_until: Option<Instant>,
    pending: Vec<(u64, String, String)>,
    editor: bool,
    colors: Value,
    groups: Vec<Group>,
    next_group: u64,
    rename_group: Cell<u64>,
    decks: Vec<Value>,
    notes: serde_json::Map<String, Value>,
    notes_banner: bool,
    reminder: Option<(u64, String)>,
    sites: serde_json::Map<String, Value>,
    force_dark: bool,
    vault: Option<vault::Vault>,
    pm_exists: bool,
    pm_last: Instant,
    pm_fails: u32,
    pm_lock_until: Option<Instant>,
    pm_lock_secs: u64,
    pm_autolock: u64,
    pm_auto: bool,
    pm_autofill: bool,
    pick_token: String,
    icons: HashMap<String, String>,
    icon_order: Vec<String>,
    icon_busy: Vec<String>,
    pm_field: Option<u64>,
    pm_pending: Option<PmPending>,
    pm_never: Vec<String>,
    pm_offer: bool,
    split: Option<(u64, u64)>,
    update_repo: String,
    update_status: String,
    update_ready: Option<String>,
    auto_update: bool,
    // "sidebar" (default) or "top": where the browser chrome lives.
    layout_mode: String,
    // Height the UI asked for in top mode (toolbar, banners and toast).
    top_h: f64,
    // The UI page is showing a full-window page (settings, panels) over the web content.
    overlay: bool,
    quit: bool,
}

fn builder<'a>(ctx: &'a mut WebContext) -> WebViewBuilder<'a> {
    let b = WebViewBuilder::new_with_web_context(ctx);
    #[cfg(windows)]
    let b = {
        use wry::WebViewBuilderExtWindows;
        let t = match THEME.load(Ordering::Relaxed) {
            1 => wry::Theme::Dark,
            2 => wry::Theme::Auto,
            _ => wry::Theme::Light,
        };
        b.with_additional_browser_args(wv2_args()).with_theme(t)
    };
    b
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(x, y).into(),
        size: LS::new(w.max(1.0), h.max(1.0)).into(),
    }
}

fn urlencode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            b' ' => o.push('+'),
            _ => o.push_str(&format!("%{:02X}", b)),
        }
    }
    o
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("").to_string()
}

fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| Some((e.get(0)?.as_str()?.to_string(), e.get(1)?.as_str().unwrap_or("").to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// Hidden tabs ask WebView2 to trim their memory (Windows only).
fn set_mem(v: &WebView, low: bool) {
    #[cfg(windows)]
    {
        use wry::{MemoryUsageLevel, WebViewExtWindows};
        let _ = v.set_memory_usage_level(if low { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal });
    }
    #[cfg(not(windows))]
    {
        let _ = (v, low);
    }
}

/// Tiny cosmetic stylesheet; the real blocking happens at the network level (see adblock.rs).
fn adblock_script() -> String {
    ADBLOCK_JS.to_string()
}

fn window_theme() -> Option<Theme> {
    match THEME.load(Ordering::Relaxed) {
        1 => Some(Theme::Dark),
        2 => None,
        _ => Some(Theme::Light),
    }
}

fn ui_url() -> &'static str {
    #[cfg(windows)]
    {
        UI_URL
    }
    #[cfg(not(windows))]
    {
        UI_URL_NIX
    }
}

/// A per-site look: mode default/off/dark/custom. Custom needs three readable #rrggbb colors.
fn valid_site_cfg(v: &Value) -> Option<Value> {
    let o = v.as_object()?;
    let mode = o.get("mode")?.as_str()?;
    match mode {
        "default" | "off" | "dark" => Some(json!({"mode": mode})),
        "custom" => {
            let c = |k: &str| -> Option<String> {
                let x = o.get(k)?.as_str()?.to_ascii_lowercase();
                lum(&x)?;
                Some(x)
            };
            let (bg, text, link) = (c("bg")?, c("text")?, c("link")?);
            if contrast(&text, &bg)? < 3.0 || contrast(&link, &bg)? < 2.5 {
                return None;
            }
            let strong = o.get("strong").and_then(|x| x.as_bool()).unwrap_or(false);
            Some(json!({"mode": "custom", "bg": bg, "text": text, "link": link, "strong": strong}))
        }
        _ => None,
    }
}

/// Turns what a person typed (a URL or a bare host) into the host a login is saved under.
fn norm_site(s: &str) -> Option<String> {
    let t = s.trim().to_ascii_lowercase();
    let h = if t.contains("://") { url_host_of(&t)? } else { t.split(['/', '?', '#']).next()?.split(':').next()?.to_string() };
    let h = h.strip_prefix("www.").map(String::from).unwrap_or(h);
    (host_ok(&h) && (h.contains('.') || h == "localhost")).then_some(h)
}

fn url_host_of(url: &str) -> Option<String> {
    adblock::url_host(url)
}

fn note_host(url: &str) -> String {
    let h = host_of(url).to_ascii_lowercase();
    h.strip_prefix("www.").map(String::from).unwrap_or(h)
}

fn host_ok(h: &str) -> bool {
    !h.is_empty() && h.len() <= 253 && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
}

fn safe_url(u: &str) -> bool {
    let l = u.trim().to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://")
}

fn nav_allowed(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://") || l.starts_with("about:blank") || l.starts_with("blob:")
}

fn safe_selector(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && !s.contains(['{', '}', ';', '<', '\\', '@', '\n'])
}

fn unique_path(dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let base = Path::new(name);
    let stem = base.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let ext = base.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1..1000 {
        let c = dir.join(format!("{stem} ({n}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    p
}

fn random_nonce() -> String {
    let a = RandomState::new().build_hasher().finish();
    let b = RandomState::new().build_hasher().finish();
    format!("{a:016x}{b:016x}")
}

fn make_view(
    window: &Window,
    ctx: &mut WebContext,
    proxy: &EventLoopProxy<Ev>,
    id: u64,
    url: &str,
    private: bool,
    init: String,
    bounds: Rect,
    dl: PathBuf,
    allow_risky: bool,
    block_ads: bool,
) -> Option<WebView> {
    let (p_ipc, p_title, p_load, p_new, p_dl, p_dlb) =
        (proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone());
    let wv = builder(ctx)
        .with_url(url)
        .with_bounds(bounds)
        .with_initialization_script(init)
        .with_incognito(private)
        .with_clipboard(true)
        .with_hotkeys_zoom(true)
        .with_back_forward_navigation_gestures(true)
        .with_background_color(bg_color())
        .with_devtools(cfg!(debug_assertions))
        .with_ipc_handler(move |req| {
            if let Ok(v) = serde_json::from_str::<Value>(req.body()) {
                let _ = p_ipc.send_event(Ev::Tab(id, v));
            }
        })
        .with_navigation_handler(|u| nav_allowed(&u))
        .with_permission_handler(|k| match k {
            // Powerful APIs almost no site needs: refuse outright. The rest keep WebView2's own per-site prompt.
            PermissionKind::Midi | PermissionKind::Sensors | PermissionKind::LocalFonts | PermissionKind::WindowManagement => {
                PermissionResponse::Deny
            }
            _ => PermissionResponse::Default,
        })
        .with_document_title_changed_handler(move |t| {
            let _ = p_title.send_event(Ev::Title(id, t));
        })
        .with_on_page_load_handler(move |e, u| {
            let _ = p_load.send_event(Ev::Load(id, matches!(e, PageLoadEvent::Started), u));
        })
        .with_new_window_req_handler(move |u, f| {
            if !nav_allowed(&u) {
                return NewWindowResponse::Deny;
            }
            // window.open(url, name, "width=...") is a pop-up: let WebView2 open a real window so the
            // page keeps window.opener (OAuth and "Sign in with Google" depend on it).
            // Plain links and window.open without features become a normal tab.
            if f.size.is_some() || f.position.is_some() {
                let mut v = POPUPS.lock().unwrap_or_else(|e| e.into_inner());
                v.retain(|t| t.elapsed() < Duration::from_secs(10));
                if v.len() >= 3 {
                    let _ = p_new.send_event(Ev::Toast("Pop-up blocked".into()));
                    return NewWindowResponse::Deny;
                }
                v.push(Instant::now());
                return NewWindowResponse::Allow;
            }
            let _ = p_new.send_event(Ev::Open(u));
            NewWindowResponse::Deny
        })
        .with_download_started_handler(move |_url, path| {
            let Some(name) = path.file_name().map(|n| n.to_owned()) else { return false };
            let shown = name.to_string_lossy().into_owned();
            if !allow_risky && risky_name(&shown) {
                let _ = p_dlb.send_event(Ev::Toast(format!("Blocked {shown}: files like this can run code. Set allow_risky_downloads in settings.json to permit")));
                return false;
            }
            *path = unique_path(&dl, &name);
            true
        })
        .with_download_completed_handler(move |_url, path, ok| {
            let name = path
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "file".into());
            let _ = p_dl.send_event(Ev::Toast(if ok { format!("Saved {name} to Downloads") } else { "Download failed".into() }));
        })
        .build_as_child(window)
        .ok();
    if block_ads {
        if let Some(v) = &wv {
            adblock::attach(v);
        }
    }
    wv
}

impl App {
    fn size(&self) -> (f64, f64) {
        let s = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        (s.width, s.height)
    }

    fn top_mode(&self) -> bool {
        self.layout_mode == "top"
    }

    fn content_rect(&self) -> Rect {
        let (w, h) = self.size();
        if self.top_mode() {
            rect(0.0, self.top_h, w, h - self.top_h)
        } else {
            rect(self.sw, 0.0, w - self.sw, h)
        }
    }

    fn split_other(&self, id: u64) -> Option<u64> {
        match self.split {
            Some((l, r)) if id == l => Some(r),
            Some((l, r)) if id == r => Some(l),
            _ => None,
        }
    }

    /// (left x, right x, pane width, top) in logical pixels.
    fn split_geo(&self) -> Option<(f64, f64, f64, f64)> {
        self.split?;
        let (w, _) = self.size();
        let (x0, top) = if self.top_mode() { (0.0, self.top_h) } else { (self.sw, SPLIT_TOP) };
        let pw = ((w - x0 - SPLIT_GAP) / 2.0).max(1.0);
        Some((x0, x0 + pw + SPLIT_GAP, pw, top))
    }

    fn layout(&self) {
        let (w, h) = self.size();
        // The editor and full-window UI pages own the whole window; web content hides.
        if self.editor || self.overlay {
            let _ = self.ui.set_bounds(rect(0.0, 0.0, w, h));
            for t in &self.tabs {
                if let Some(v) = &t.wv {
                    let _ = v.set_visible(false);
                }
            }
            return;
        }
        if let (Some((l, r)), Some((xl, xr, pw, top))) = (self.split, self.split_geo()) {
            let _ = self.ui.set_bounds(rect(0.0, 0.0, w, h));
            for (id, x) in [(l, xl), (r, xr)] {
                if let Some(v) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.wv.as_ref()) {
                    let _ = v.set_bounds(rect(x, top, pw, h - top));
                    let _ = v.set_visible(true);
                }
            }
            return;
        }
        let page = self.tabs.iter().find(|t| t.id == self.active).map(|t| t.wv.is_some()).unwrap_or(false);
        let ui_rect = if !page {
            rect(0.0, 0.0, w, h)
        } else if self.top_mode() {
            rect(0.0, 0.0, w, self.top_h)
        } else if self.sw > 0.0 {
            rect(0.0, 0.0, self.sw, h)
        } else {
            rect(0.0, 0.0, 1.0, 1.0)
        };
        let _ = self.ui.set_bounds(ui_rect);
        if let Some(t) = self.tabs.iter().find(|t| t.id == self.active) {
            if let Some(v) = &t.wv {
                let _ = v.set_bounds(self.content_rect());
                let _ = v.set_visible(true);
            }
        }
    }

    fn unlocked(&self) -> bool {
        self.unlocked_until.map(|t| Instant::now() < t).unwrap_or(false)
    }

    /// True when a password is set and hasn't been entered in the last 10 minutes.
    fn locked(&self) -> bool {
        self.pw_set && !self.unlocked()
    }

    fn deny_locked(&self) -> bool {
        if self.locked() {
            self.eval_ui("toast('Locked. Enter your password first')");
            true
        } else {
            false
        }
    }

    fn apply_theme(&mut self, name: &str) {
        THEME.store(theme_id(name), Ordering::Relaxed);
        self.window.set_theme(window_theme());
        let bg = bg_color();
        let mut all: Vec<&WebView> = self.tabs.iter().filter_map(|t| t.wv.as_ref()).collect();
        all.push(&self.ui);
        for v in all {
            let _ = v.set_background_color(bg);
            #[cfg(windows)]
            {
                use wry::WebViewExtWindows;
                let t = match THEME.load(Ordering::Relaxed) {
                    1 => wry::Theme::Dark,
                    2 => wry::Theme::Auto,
                    _ => wry::Theme::Light,
                };
                let _ = v.set_theme(t);
            }
        }
    }

    // ---- scripts ----------------------------------------------------------

    fn exec_script(&self, tab_id: u64, name: &str) {
        let Some(code) = scripts::read(name) else { return };
        let Some(v) = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.wv.as_ref()) else { return };
        let n = json!(name);
        let _ = v.evaluate_script(&format!("(()=>{{try{{\n{code}\n}}catch(e){{console.error('[Lumen script]',{n},e)}}}})();"));
    }

    fn run_scripts(&mut self, id: u64, url: &str) {
        if !self.scripts_on || !safe_url(url) {
            return;
        }
        let host = host_of(url).to_ascii_lowercase();
        let meta = scripts::load_meta();
        for name in scripts::names() {
            let entry = meta.get(&name);
            if entry.and_then(|m| m.get("enabled")).and_then(|e| e.as_bool()) != Some(true) {
                continue;
            }
            let Some(code) = scripts::read(&name) else { continue };
            if !scripts::matches_of(&code).iter().any(|p| scripts::pattern_ok(p) && scripts::url_matches(p, url)) {
                continue;
            }
            match entry.and_then(|m| m.get("sites")).and_then(|x| x.get(&host)).and_then(|x| x.as_str()) {
                Some("allow") => self.exec_script(id, &name),
                Some("block") => {}
                _ => {
                    if self.script_prompt {
                        let key = (id, name.clone(), host.clone());
                        if !self.pending.contains(&key) {
                            self.pending.push(key);
                        }
                    } else {
                        self.exec_script(id, &name);
                    }
                }
            }
        }
    }

    fn set_consent(&self, name: &str, host: &str, state: &str) {
        let mut meta = scripts::load_meta();
        let e = meta.entry(name.to_string()).or_insert_with(|| json!({"enabled": true, "sites": {}}));
        if let Some(o) = e.as_object_mut() {
            let sites = o.entry("sites").or_insert_with(|| json!({}));
            if let Some(m) = sites.as_object_mut() {
                if state.is_empty() {
                    m.remove(host);
                } else {
                    m.insert(host.to_string(), json!(state));
                }
            }
        }
        scripts::save_meta(&meta);
    }

    fn push_scripts(&self) {
        let meta = scripts::load_meta();
        let list: Vec<Value> = scripts::names()
            .into_iter()
            .map(|n| {
                let m = meta.get(&n);
                let enabled = m.and_then(|m| m.get("enabled")).and_then(|e| e.as_bool()).unwrap_or(false);
                let sites: Vec<Value> = m
                    .and_then(|m| m.get("sites"))
                    .and_then(|x| x.as_object())
                    .map(|o| o.iter().map(|(h, st)| json!([h, st])).collect())
                    .unwrap_or_default();
                let matches = scripts::read(&n).map(|c| scripts::matches_of(&c)).unwrap_or_default();
                json!({"name": n, "enabled": enabled, "sites": sites, "matches": matches})
            })
            .collect();
        self.eval_ui(&format!("S.scripts={};render()", json!(list)));
    }

    fn unlock(&mut self, pw: &str) {
        if let Some(t) = self.lockout_until {
            if Instant::now() < t {
                self.eval_ui("toast('Too many tries. Wait 30 seconds')");
                return;
            }
            self.lockout_until = None;
            self.fails = 0;
        }
        if scripts::check_password(pw) {
            self.fails = 0;
            self.unlocked_until = Some(Instant::now() + Duration::from_secs(600));
            self.eval_ui("toast('Unlocked for 10 minutes')");
        } else {
            self.fails += 1;
            if self.fails >= 5 {
                self.lockout_until = Some(Instant::now() + Duration::from_secs(30));
            }
            self.eval_ui("toast('Wrong password')");
        }
        self.push();
    }

    fn script_cmd(&mut self, cmd: &str, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        if self.deny_locked() {
            return;
        }
        match cmd {
            "script-list" => self.push_scripts(),
            "script-new" => {
                self.editor = true;
                self.layout();
                self.eval_ui("openEditor('', null)");
            }
            "script-open" => {
                if let Some(code) = scripts::read(&s("name")) {
                    self.editor = true;
                    self.layout();
                    self.eval_ui(&format!("openEditor({},{})", json!(s("name")), json!(code)));
                }
            }
            "script-save" => {
                let name = s("name");
                let code = s("code");
                let pats = scripts::matches_of(&code);
                if scripts::clean_name(&name).is_none() {
                    self.eval_ui("toast('Name: letters, numbers, space, - and _ (max 40)')");
                } else if pats.is_empty() || !pats.iter().all(|p| scripts::pattern_ok(p)) {
                    self.eval_ui("toast('Add // @match lines naming sites, e.g. https://*.example.com/*. No all-sites patterns')");
                } else if !scripts::write(&name, &code) {
                    self.eval_ui("toast('Could not save (max 200 KB)')");
                } else {
                    let mut meta = scripts::load_meta();
                    meta.entry(name.clone()).or_insert_with(|| json!({"enabled": true, "sites": {}}));
                    scripts::save_meta(&meta);
                    self.eval_ui("toast('Saved')");
                    self.push_scripts();
                }
            }
            "script-delete" => {
                let name = s("name");
                scripts::delete(&name);
                let mut meta = scripts::load_meta();
                meta.remove(&name);
                scripts::save_meta(&meta);
                self.push_scripts();
            }
            "script-toggle" => {
                let name = s("name");
                let on = v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(false);
                let mut meta = scripts::load_meta();
                let e = meta.entry(name).or_insert_with(|| json!({"enabled": false, "sites": {}}));
                if let Some(o) = e.as_object_mut() {
                    o.insert("enabled".into(), json!(on));
                }
                scripts::save_meta(&meta);
                self.push_scripts();
            }
            "script-forget" => {
                self.set_consent(&s("name"), &s("host"), "");
                self.push_scripts();
            }
            _ => {}
        }
    }

    fn script_answer(&mut self, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let (name, host, choice) = (s("name"), s("host"), s("choice"));
        let id = self.active;
        let Some(i) = self.pending.iter().position(|p| p.0 == id && p.1 == name && p.2 == host) else { return };
        self.pending.remove(i);
        let same_site = host_of(&self.active_url()).eq_ignore_ascii_case(&host);
        match choice.as_str() {
            "block" => self.set_consent(&name, &host, "block"),
            "always" => {
                self.set_consent(&name, &host, "allow");
                if same_site {
                    self.exec_script(id, &name);
                }
            }
            "once" => {
                if same_site {
                    self.exec_script(id, &name);
                }
            }
            _ => {}
        }
        self.push();
    }

    fn tab(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn init_script(&self) -> String {
        let hidden = serde_json::to_string(&self.hidden).unwrap_or_else(|_| "{}".into());
        let mut s = KEYS_JS.replace("__NONCE__", &self.nonce);
        s.push('\n');
        s.push_str(&HIDE_JS.replace("__HIDE__", &hidden));
        s.push('\n');
        s.push_str(&FAVICON_JS.replace("__NONCE__", &self.nonce));
        s.push('\n');
        s.push_str(&PM_JS.replace("__NONCE__", &self.nonce));
        s.push('\n');
        s.push_str(&SITELOOK_JS.replace("__SITECFG__", &json!({"force": self.force_dark, "sites": self.sites}).to_string()));
        if let Some(a) = &self.adblock {
            s.push('\n');
            s.push_str(a);
        }
        s
    }

    fn ensure(&mut self, id: u64) {
        let (url, private, has) = match self.tabs.iter().find(|t| t.id == id) {
            Some(t) => (t.url.clone(), t.private, t.wv.is_some()),
            None => return,
        };
        if has || url.is_empty() || !safe_url(&url) {
            return;
        }
        let init = self.init_script();
        let bounds = self.content_rect();
        let wv = make_view(&self.window, &mut self.ctx, &self.proxy, id, &url, private, init, bounds, self.downloads.clone(), self.allow_risky, self.adblock.is_some());
        if let Some(t) = self.tab(id) {
            t.loading = wv.is_some();
            t.wv = wv;
        }
    }

    fn eval_ui(&self, js: &str) {
        let _ = self.ui.evaluate_script(js);
    }

    fn focus_address(&mut self) {
        if !self.top_mode() && self.sw == 0.0 {
            self.sw = SIDEBAR_W;
            self.layout();
            self.push();
        }
        let _ = self.ui.focus();
        self.eval_ui("focusAddr()");
    }

    fn select(&mut self, id: u64) {
        if !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        if let Some((l, r)) = self.split {
            if id != l && id != r {
                let old = self.active;
                self.split = if old == l { Some((id, r)) } else if old == r { Some((l, id)) } else { None };
            }
        }
        self.active = id;
        self.picking = None;
        self.editor = false;
        // Switching tabs leaves any full-window UI page (settings, panel) first.
        if self.overlay {
            self.overlay = false;
            self.eval_ui("window.closeOverlayUI&&closeOverlayUI()");
        }
        self.ensure(id);
        let other = self.split_other(id);
        if let Some(o) = other {
            self.ensure(o);
        }
        for t in &self.tabs {
            if let Some(v) = &t.wv {
                let vis = t.id == id || Some(t.id) == other;
                let _ = v.set_visible(vis);
                set_mem(v, !vis);
            }
        }
        self.layout();
        let mut blank = false;
        if let Some(t) = self.tab(id) {
            t.used = Instant::now();
            match &t.wv {
                Some(v) => {
                    let _ = v.focus();
                }
                None => blank = t.url.is_empty(),
            }
        }
        if blank {
            self.focus_address();
        }
        self.dirty_session = true;
        self.update_title();
        self.push();
    }

    fn new_tab(&mut self, url: &str, private: bool) {
        if !url.is_empty() && !safe_url(url) {
            return;
        }
        let id = self.next;
        self.next += 1;
        self.tabs.push(Tab { id, url: url.into(), title: String::new(), pinned: false, private, loading: false, group: 0, used: Instant::now(), wv: None });
        self.select(id);
    }

    fn close(&mut self, id: u64) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let in_split = self.split.map(|(l, r)| id == l || id == r).unwrap_or(false);
        if in_split {
            self.split = None;
        }
        let t = self.tabs.remove(i);
        if !t.private && !t.url.is_empty() {
            self.closed.push((t.url, t.title));
            if self.closed.len() > 20 {
                self.closed.remove(0);
            }
        }
        drop(t.wv);
        self.pending.retain(|p| p.0 != id);
        if self.tabs.is_empty() {
            self.new_tab("", false);
        } else if self.active == id {
            let n = self.tabs[i.min(self.tabs.len() - 1)].id;
            self.select(n);
        } else if in_split {
            let a = self.active;
            self.select(a);
        } else {
            self.dirty_session = true;
            self.push();
        }
    }

    fn resolve(&self, text: &str) -> String {
        let t = text.trim();
        if t.is_empty() {
            return String::new();
        }
        if safe_url(t) {
            return t.into();
        }
        let l = t.to_ascii_lowercase();
        let blocked = ["javascript:", "data:", "file:", "about:", "blob:", "vbscript:", "ms-", "edge:", "chrome:"];
        if t.contains("://") || blocked.iter().any(|b| l.starts_with(b)) {
            self.eval_ui("toast('Only http and https addresses are allowed')");
            return String::new();
        }
        if !t.contains(' ') && (t.contains('.') || t.starts_with("localhost")) {
            let local = t.starts_with("localhost") || t.starts_with("127.") || t.starts_with("192.168.") || t.starts_with("10.");
            return format!("{}://{}", if local { "http" } else { "https" }, t);
        }
        self.search.replace("%s", &urlencode(t))
    }

    fn go(&mut self, text: &str) {
        let url = self.resolve(text);
        if url.is_empty() {
            return;
        }
        self.go_url(&url);
    }

    fn go_url(&mut self, url: &str) {
        if !safe_url(url) {
            return;
        }
        if !self.tabs.iter().any(|t| t.id == self.active) {
            self.new_tab(url, false);
            return;
        }
        let id = self.active;
        let mut load = None;
        if let Some(t) = self.tab(id) {
            t.url = url.into();
            t.title.clear();
            t.loading = true;
            load = Some(t.wv.is_some());
        }
        if load == Some(true) {
            let _ = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.wv.as_ref()).map(|v| v.load_url(url));
        }
        self.select(id);
    }

    fn toast(&self, msg: &str) {
        self.eval_ui(&format!("toast({})", json!(msg)));
    }

    // ---- favicons (fetched here, never by the UI page) ----------------------

    fn icon_msg(&mut self, id: u64, v: &Value) {
        if v.get("n").and_then(|n| n.as_str()) != Some(self.nonce.as_str()) {
            return;
        }
        let Some(u) = v.get("u").and_then(|x| x.as_str()) else { return };
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else { return };
        if t.private {
            return;
        }
        let lower = host_of(&t.url).to_ascii_lowercase();
        let host = lower.strip_prefix("www.").unwrap_or(&lower).to_string();
        if host.is_empty() || self.icons.contains_key(&host) || self.icon_busy.contains(&host) || self.icon_busy.len() >= 4 {
            return;
        }
        self.icon_busy.push(host.clone());
        let (u, p) = (u.to_string(), self.proxy.clone());
        std::thread::spawn(move || {
            let _ = p.send_event(Ev::Icon(host, icons::fetch(&u).ok()));
        });
    }

    fn clear_icons(&mut self) {
        self.icons.clear();
        self.icon_order.clear();
        let _ = std::fs::remove_file(store::dir().join("icons.json"));
        self.eval_ui("S.icons={};render()");
    }

    // ---- tab groups and decks ---------------------------------------------

    /// Keep each group's tabs together, groups in order, ungrouped tabs last.
    fn normalize(&mut self) {
        let order: HashMap<u64, usize> = self.groups.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
        self.tabs.sort_by_key(|t| if t.group == 0 { usize::MAX } else { *order.get(&t.group).unwrap_or(&usize::MAX) });
    }

    fn after_group_change(&mut self) {
        let used: HashSet<u64> = self.tabs.iter().map(|t| t.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
        self.normalize();
        self.dirty_session = true;
        self.push();
    }

    fn push_decks(&self) {
        let list: Vec<Value> = self
            .decks
            .iter()
            .map(|d| json!({"name": d.get("name"), "color": d.get("color"), "count": d.get("tabs").and_then(|t| t.as_array()).map(|a| a.len()).unwrap_or(0)}))
            .collect();
        self.eval_ui(&format!("S.decks={};render()", json!(list)));
    }

    fn group_cmd(&mut self, cmd: &str, v: &Value) {
        let gid = v.get("gid").and_then(|x| x.as_u64()).unwrap_or(0);
        match cmd {
            "tab-group" => {
                let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                if self.tabs.iter().any(|t| t.id == id && t.private) {
                    self.toast("Private tabs can't be grouped");
                    return;
                }
                let target = match v.get("group") {
                    Some(Value::String(x)) if x == "new" => {
                        let g = self.next_group;
                        self.next_group += 1;
                        let color = GROUP_COLORS[self.groups.len() % GROUP_COLORS.len()].to_string();
                        self.groups.push(Group { id: g, name: format!("Group {g}"), color, collapsed: false });
                        self.rename_group.set(g);
                        g
                    }
                    Some(x) => x.as_u64().filter(|g| self.groups.iter().any(|gg| gg.id == *g)).unwrap_or(0),
                    None => 0,
                };
                if let Some(t) = self.tab(id) {
                    t.group = target;
                    if target != 0 {
                        t.pinned = false;
                    }
                }
                self.after_group_change();
            }
            "group-collapse" => {
                if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
                    g.collapsed = !g.collapsed;
                }
                self.dirty_session = true;
                self.push();
            }
            "group-rename" => {
                let name: String = v.get("name").and_then(|x| x.as_str()).unwrap_or("").chars().filter(|c| !c.is_control()).take(30).collect();
                if !name.trim().is_empty() {
                    if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
                        g.name = name.trim().to_string();
                    }
                }
                self.dirty_session = true;
                self.push();
            }
            "group-ungroup" => {
                for t in self.tabs.iter_mut().filter(|t| t.group == gid) {
                    t.group = 0;
                }
                self.after_group_change();
            }
            "group-close" => {
                let ids: Vec<u64> = self.tabs.iter().filter(|t| t.group == gid).map(|t| t.id).collect();
                for id in ids {
                    self.close(id);
                }
                self.after_group_change();
            }
            "group-deck" => {
                let stash = v.get("stash").and_then(|x| x.as_bool()).unwrap_or(false);
                let Some((name, color)) = self.groups.iter().find(|g| g.id == gid).map(|g| (g.name.clone(), g.color.clone())) else { return };
                let tabs: Vec<Value> = self
                    .tabs
                    .iter()
                    .filter(|t| t.group == gid && safe_url(&t.url))
                    .take(100)
                    .map(|t| json!({"url": t.url, "title": t.title}))
                    .collect();
                if tabs.is_empty() {
                    self.toast("Nothing to save: the group's tabs have no pages yet");
                    return;
                }
                if self.decks.len() >= 50 {
                    self.toast("Deck limit reached (50). Delete one first");
                    return;
                }
                self.decks.push(json!({"name": name, "color": color, "tabs": tabs}));
                store::save("decks.json", &json!(self.decks));
                if stash {
                    self.group_cmd("group-close", v);
                    self.toast(&format!("Stashed \"{name}\" as a deck"));
                } else {
                    self.toast(&format!("Saved \"{name}\" as a deck"));
                }
                self.push_decks();
            }
            "decks-list" => self.push_decks(),
            "deck-open" => {
                let idx = v.get("idx").and_then(|x| x.as_u64()).unwrap_or(u64::MAX) as usize;
                let Some(deck) = self.decks.get(idx).cloned() else { return };
                let g = self.next_group;
                self.next_group += 1;
                let name = deck.get("name").and_then(|x| x.as_str()).unwrap_or("Deck").to_string();
                let color = deck.get("color").and_then(|x| x.as_str()).filter(|c| lum(c).is_some()).unwrap_or(GROUP_COLORS[0]).to_string();
                let mut first = None;
                for t in deck.get("tabs").and_then(|t| t.as_array()).into_iter().flatten() {
                    let url = t.get("url").and_then(|x| x.as_str()).unwrap_or("");
                    if !safe_url(url) {
                        continue;
                    }
                    let id = self.next;
                    self.next += 1;
                    first.get_or_insert(id);
                    self.tabs.push(Tab {
                        id,
                        url: url.into(),
                        title: t.get("title").and_then(|x| x.as_str()).unwrap_or("").into(),
                        pinned: false,
                        private: false,
                        loading: false,
                        group: g,
                        used: Instant::now(),
                        wv: None,
                    });
                }
                if let Some(first) = first {
                    self.groups.push(Group { id: g, name, color, collapsed: false });
                    self.normalize();
                    self.select(first);
                } else {
                    self.toast("That deck has no usable tabs");
                }
            }
            "deck-delete" => {
                let idx = v.get("idx").and_then(|x| x.as_u64()).unwrap_or(u64::MAX) as usize;
                if idx < self.decks.len() {
                    self.decks.remove(idx);
                    store::save("decks.json", &json!(self.decks));
                }
                self.push_decks();
            }
            _ => {}
        }
    }

    // ---- notes for websites -----------------------------------------------

    fn note_cmd(&mut self, cmd: &str, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        match cmd {
            "note-get" => {
                let mut host = s("host");
                if host.is_empty() {
                    host = note_host(&self.active_url());
                }
                if !host_ok(&host) {
                    self.toast("Open a website first");
                    return;
                }
                let text = self.notes.get(&host).and_then(|n| n.get("text")).and_then(|t| t.as_str()).unwrap_or("").to_string();
                self.eval_ui(&format!("showNote({},{})", json!(host), json!(text)));
            }
            "note-save" => {
                let host = s("host");
                if !host_ok(&host) {
                    return;
                }
                let text: String = s("text").chars().take(5000).collect();
                if text.trim().is_empty() {
                    self.notes.remove(&host);
                } else {
                    if self.notes.len() >= 500 && !self.notes.contains_key(&host) {
                        self.toast("Note limit reached (500)");
                        return;
                    }
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    self.notes.insert(host, json!({"text": text, "t": t}));
                }
                store::save("notes.json", &Value::Object(self.notes.clone()));
                self.toast("Note saved");
                self.push();
            }
            "notes-list" => {
                let mut list: Vec<(u64, Value)> = self
                    .notes
                    .iter()
                    .map(|(h, n)| {
                        let t = n.get("t").and_then(|x| x.as_u64()).unwrap_or(0);
                        let prev: String = n.get("text").and_then(|x| x.as_str()).unwrap_or("").lines().next().unwrap_or("").chars().take(80).collect();
                        (t, json!([h, prev]))
                    })
                    .collect();
                list.sort_by(|a, b| b.0.cmp(&a.0));
                let list: Vec<Value> = list.into_iter().map(|x| x.1).collect();
                self.eval_ui(&format!("S.notes={};render()", json!(list)));
            }
            "remind-dismiss" => {
                self.reminder = None;
                self.push();
            }
            _ => {}
        }
    }

    // ---- per-site looks (force dark, custom colors) -----------------------

    /// Re-applies the look to the page that is showing, without reloading it.
    fn apply_site_live(&self) {
        let host = note_host(&self.active_url());
        let cfg = json!({"force": self.force_dark, "site": self.sites.get(&host)});
        if let Some(v) = self.active_view() {
            let _ = v.evaluate_script(&format!("window.__lumenSite&&window.__lumenSite({cfg})"));
        }
    }

    fn save_sites(&self) {
        store::save("sites.json", &Value::Object(self.sites.clone()));
    }

    fn site_cmd(&mut self, cmd: &str, v: &Value) {
        match cmd {
            "site-get" => {
                let host = note_host(&self.active_url());
                if !host_ok(&host) {
                    self.toast("Open a website first");
                    return;
                }
                let cfg = self.sites.get(&host).cloned().unwrap_or_else(|| json!({"mode": "default"}));
                let all: Vec<&String> = self.sites.keys().collect();
                self.eval_ui(&format!("showSite({},{},{})", json!(host), cfg, json!(all)));
            }
            "site-save" => {
                let host = v.get("host").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
                if !host_ok(&host) {
                    return;
                }
                let Some(cfg) = v.get("cfg").and_then(valid_site_cfg) else {
                    self.toast("Those colors are too hard to read together");
                    return;
                };
                if cfg.get("mode").and_then(|m| m.as_str()) == Some("default") {
                    self.sites.remove(&host);
                } else {
                    if self.sites.len() >= 300 && !self.sites.contains_key(&host) {
                        self.toast("Site look limit reached (300)");
                        return;
                    }
                    self.sites.insert(host, cfg);
                }
                self.save_sites();
                self.apply_site_live();
                self.push();
                self.toast("Saved");
            }
            "sites-reset" => {
                self.sites.clear();
                self.save_sites();
                self.apply_site_live();
                self.push();
                self.toast("All site looks reset");
            }
            "sites-export" => {
                if self.sites.is_empty() {
                    self.toast("You have no site looks to export yet");
                    return;
                }
                let doc = json!({"lumen_sites": 1, "sites": self.sites});
                let fname = "Lumen site looks.json";
                let path = unique_path(&self.downloads, std::ffi::OsStr::new(fname));
                let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| fname.into());
                match std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap_or_default()) {
                    Ok(_) => self.toast(&format!("Saved {shown} to Downloads")),
                    Err(_) => self.toast("Could not save the file"),
                }
            }
            "sites-import" => {
                let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
                let doc = if text.len() <= 200_000 { serde_json::from_str::<Value>(text).ok() } else { None };
                let sites = doc.as_ref().filter(|d| d.get("lumen_sites").and_then(|x| x.as_u64()) == Some(1)).and_then(|d| d.get("sites")).and_then(|x| x.as_object());
                let Some(sites) = sites else {
                    self.toast("That is not a Lumen site looks file");
                    return;
                };
                let mut n = 0;
                for (h, c) in sites {
                    let h = h.to_ascii_lowercase();
                    if !host_ok(&h) || self.sites.len() >= 300 && !self.sites.contains_key(&h) {
                        continue;
                    }
                    if let Some(c) = valid_site_cfg(c) {
                        if c.get("mode").and_then(|m| m.as_str()) != Some("default") {
                            self.sites.insert(h, c);
                            n += 1;
                        }
                    }
                }
                self.save_sites();
                self.apply_site_live();
                self.push();
                self.toast(&format!("Imported {n} site looks"));
            }
            _ => {}
        }
    }

    // ---- shareable color themes -------------------------------------------

    fn theme_cmd(&mut self, cmd: &str, v: &Value) {
        match cmd {
            "theme-export" => {
                let name: String = v.get("name").and_then(|x| x.as_str()).unwrap_or("").chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_').take(40).collect();
                let name = if name.trim().is_empty() { "My theme".to_string() } else { name.trim().to_string() };
                let Some(colors) = v.get("colors").and_then(valid_colors) else {
                    self.toast("Those colors are too hard to read to share");
                    return;
                };
                let doc = json!({"lumen_theme": 1, "name": name, "mode": theme_name(), "colors": colors});
                let fname = format!("Lumen theme - {name}.json");
                let path = unique_path(&self.downloads, std::ffi::OsStr::new(&fname));
                let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(fname);
                match std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap_or_default()) {
                    Ok(_) => self.toast(&format!("Saved {shown} to Downloads")),
                    Err(_) => self.toast("Could not save the file"),
                }
            }
            "theme-import" => {
                let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
                let doc = if text.len() <= 8000 { serde_json::from_str::<Value>(text).ok() } else { None };
                let Some(doc) = doc.filter(|d| d.get("lumen_theme").and_then(|x| x.as_u64()) == Some(1)) else {
                    self.toast("That is not a Lumen theme file");
                    return;
                };
                let Some(colors) = doc.get("colors").and_then(valid_colors) else {
                    self.toast("The theme's colors are missing or too hard to read");
                    return;
                };
                *COLORS.lock().unwrap() = colors.to_string();
                self.colors = colors;
                if let Some(m) = doc.get("mode").and_then(|x| x.as_str()) {
                    if ["light", "dark", "system"].contains(&m) {
                        self.apply_theme(m);
                    }
                }
                self.save_settings();
                self.push();
                let name: String = doc.get("name").and_then(|x| x.as_str()).unwrap_or("theme").chars().filter(|c| !c.is_control()).take(40).collect();
                self.toast(&format!("Imported {name}"));
            }
            _ => {}
        }
    }

    // ---- split view ------------------------------------------------------

    fn focus_pane(&mut self, id: u64) {
        if self.active == id || self.split_other(self.active) != Some(id) {
            return;
        }
        self.active = id;
        self.picking = None;
        if let Some(t) = self.tab(id) {
            t.used = Instant::now();
        }
        self.update_title();
        self.dirty_session = true;
        self.push();
    }

    fn split_exit(&mut self) {
        if self.split.take().is_some() {
            let id = self.active;
            self.select(id);
        }
    }

    fn split_with(&mut self, other: u64) {
        let cur = self.active;
        if cur == other || !self.tabs.iter().any(|t| t.id == other) {
            return;
        }
        self.split = Some((cur, other));
        self.select(other);
    }

    fn split_toggle(&mut self) {
        if self.split.is_some() {
            self.split_exit();
            return;
        }
        let cur = self.active;
        let i = self.tabs.iter().position(|t| t.id == cur).unwrap_or(0);
        let n = self.tabs.len();
        let next = (1..n).map(|k| &self.tabs[(i + k) % n]).find(|t| !t.pinned || n < 3).map(|t| t.id);
        match next {
            Some(o) => self.split_with(o),
            None => {
                self.new_tab("", false);
                let nid = self.active;
                self.split = Some((cur, nid));
                self.select(nid);
            }
        }
    }

    fn split_cmd(&mut self, cmd: &str, v: &Value) {
        match cmd {
            "split-open" => {
                let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                self.split_with(id);
            }
            "split-toggle" => self.split_toggle(),
            "split-exit" => self.split_exit(),
            "split-swap" => {
                if let Some((l, r)) = self.split {
                    self.split = Some((r, l));
                    self.layout();
                    self.push();
                }
            }
            _ => {}
        }
    }

    // ---- password manager ---------------------------------------------------

    fn pm_host(&self) -> String {
        vault::host_key(&host_of(&self.active_url()))
    }

    fn pm_normal_tab(&self) -> bool {
        self.tabs.iter().find(|t| t.id == self.active).map(|t| !t.private).unwrap_or(false)
    }

    fn pm_state(&self) -> Value {
        let host = self.pm_host();
        let matches: Vec<Value> = if self.pm_normal_tab() {
            self.vault.as_ref().map(|v| v.for_host(&host).into_iter().take(4).map(|e| json!({"id": e.id, "user": e.user})).collect()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let save = self.pm_pending.as_ref().filter(|p| p.tab == self.active).map(|p| {
            let update = self.vault.as_ref().map(|v| v.for_host(&p.host).iter().any(|e| e.user == p.user)).unwrap_or(false);
            json!({"host": p.host, "user": p.user, "update": update, "locked": self.vault.is_none()})
        });
        json!({"exists": self.pm_exists, "unlocked": self.vault.is_some(), "field": self.pm_field == Some(self.active), "matches": matches, "save": save})
    }

    /// After 3 wrong master passwords the vault refuses attempts for 5 s, doubling each time up to 5 minutes.
    fn pm_throttled(&mut self) -> bool {
        if let Some(t) = self.pm_lock_until {
            let now = Instant::now();
            if now < t {
                let left = (t - now).as_secs() + 1;
                self.toast(&format!("Too many wrong tries. Wait {left} seconds"));
                return true;
            }
            self.pm_lock_until = None;
        }
        false
    }

    fn pm_wrong(&mut self) {
        self.pm_fails += 1;
        if self.pm_fails >= 3 {
            self.pm_lock_secs = if self.pm_lock_secs == 0 { 5 } else { (self.pm_lock_secs * 2).min(300) };
            self.pm_lock_until = Some(Instant::now() + Duration::from_secs(self.pm_lock_secs));
            self.toast(&format!("Wrong master password. Locked out for {} seconds", self.pm_lock_secs));
        } else {
            self.toast("Wrong master password");
        }
    }

    fn pm_good(&mut self) {
        self.pm_fails = 0;
        self.pm_lock_secs = 0;
        self.pm_last = Instant::now();
    }

    fn pm_unlock(&mut self, pw: &str) -> bool {
        if self.pm_throttled() {
            return false;
        }
        let Ok(file) = std::fs::read_to_string(vault::path()) else {
            self.toast("No vault file was found");
            return false;
        };
        match vault::Vault::open(&file, pw) {
            Ok(v) => {
                self.vault = Some(v);
                self.pm_good();
                true
            }
            Err(e) => {
                if e.starts_with("Wrong") {
                    self.pm_wrong();
                } else {
                    self.toast(&e);
                }
                false
            }
        }
    }

    /// Checks the master password without changing what is unlocked.
    fn pm_verify(&mut self, pw: &str) -> bool {
        if self.pm_throttled() {
            return false;
        }
        let ok = std::fs::read_to_string(vault::path()).ok().and_then(|f| vault::Vault::open(&f, pw).ok()).is_some();
        if ok {
            self.pm_good();
        } else {
            self.pm_wrong();
        }
        ok
    }

    fn pm_need(&self) -> bool {
        if self.vault.is_none() {
            self.toast("Unlock the vault first");
            return false;
        }
        true
    }

    fn pm_persist(&mut self) {
        if let Some(v) = &self.vault {
            if let Err(e) = vault::save(v) {
                self.toast(&e);
            }
        }
        self.pm_last = Instant::now();
    }

    fn pm_list_push(&self, q: &str) {
        let Some(v) = &self.vault else {
            self.eval_ui("S.pmlist=[];render()");
            return;
        };
        let q = q.to_ascii_lowercase();
        let host = self.pm_host();
        let mut rows: Vec<&vault::Entry> = v.entries.iter().filter(|e| q.is_empty() || e.site.contains(&q) || e.user.to_ascii_lowercase().contains(&q)).collect();
        rows.sort_by(|a, b| (&a.site, &a.user).cmp(&(&b.site, &b.user)));
        let list: Vec<Value> = rows.iter().take(300).map(|e| json!({"id": e.id, "site": e.site, "user": e.user, "note": !e.note.is_empty(), "match": e.site == host})).collect();
        self.eval_ui(&format!("S.pmlist={};S.pmcount={};render()", json!(list), v.entries.len()));
    }

    /// Adds or updates one login in memory (the caller saves).
    fn pm_apply(&mut self, site: &str, user: &str, pass: &str, note: &str, id: Option<u64>) -> Result<(), String> {
        let Some(site) = norm_site(site) else { return Err("Enter a website such as example.com".into()) };
        let Some(v) = self.vault.as_mut() else { return Err("Unlock the vault first".into()) };
        let target = id.or_else(|| v.for_host(&site).into_iter().find(|e| e.user == user).map(|e| e.id));
        match target {
            Some(id) => v.update(id, &site, user, pass, note),
            None => v.add(&site, user, pass, note).map(|_| ()),
        }
    }

    fn pm_capture(&mut self, tab: u64, user: String, pass: String) {
        if !self.pm_exists || !self.pm_offer || pass.is_empty() || pass.chars().count() > 1024 {
            return;
        }
        let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return };
        if t.private || !t.url.to_ascii_lowercase().starts_with("https://") {
            return;
        }
        let host = vault::host_key(&host_of(&t.url));
        let user: String = user.chars().filter(|c| !c.is_control()).take(200).collect();
        if host.is_empty() || self.pm_never.contains(&host) {
            return;
        }
        // 0 = new login, 1 = same login with a different password, 2 = already saved
        let status = self.vault.as_ref().map(|v| match v.for_host(&host).into_iter().find(|e| e.user == user) {
            Some(e) if e.pass.as_str() == pass => 2,
            Some(_) => 1,
            None => 0,
        });
        match status {
            Some(2) => return,
            Some(0) if self.pm_auto => {
                // The optional "save new logins automatically" setting: new logins only, never an overwrite.
                match self.pm_apply(&host, &user, &pass, "", None) {
                    Ok(()) => {
                        self.pm_persist();
                        self.toast(&format!("Saved the login for {host} to your vault (you can turn this off in Settings)"));
                        return;
                    }
                    Err(e) => self.toast(&e),
                }
            }
            _ => {}
        }
        self.pm_pending = Some(PmPending { tab, host, user, pass: zeroize::Zeroizing::new(pass) });
        self.push();
    }

    fn pm_fill(&mut self, id: u64) {
        self.pm_fill_do(id, false)
    }

    fn pm_fill_do(&mut self, id: u64, quiet: bool) {
        if !self.pm_need() {
            return;
        }
        if !self.pm_normal_tab() {
            self.toast("Not filling passwords in a private tab");
            return;
        }
        let url = self.active_url();
        if !url.to_ascii_lowercase().starts_with("https://") {
            self.toast("Not filling on an unencrypted (http) page");
            return;
        }
        let host = self.pm_host();
        let Some(e) = self.vault.as_ref().and_then(|v| v.get(id)) else { return };
        if e.site != host {
            self.toast(&format!("That login is for {}, not this page", e.site));
            return;
        }
        let js = zeroize::Zeroizing::new(FILL_JS.replace("__U__", &json!(e.user).to_string()).replace("__P__", &json!(e.pass.as_str()).to_string()));
        self.pm_last = Instant::now();
        if let Some(view) = self.active_view() {
            if quiet {
                let _ = view.evaluate_script(&js);
                return;
            }
            let p = self.proxy.clone();
            let _ = view.evaluate_script_with_callback(&js, move |r| {
                let msg = if r.contains("\"p\":true") {
                    "Filled. Check the page, then sign in"
                } else if r.contains("\"u\":true") {
                    "Filled the username. Continue to the password step, then fill again"
                } else {
                    "No login fields found on this page"
                };
                let _ = p.send_event(Ev::Toast(msg.into()));
            });
        }
    }

    /// The in-page autofill list: hands the usernames saved for this exact site to the page's
    /// closed popup. The passwords never leave the vault until the user picks a login.
    fn pm_autofill(&mut self) {
        if self.vault.is_none() || !self.pm_normal_tab() {
            return;
        }
        if !self.active_url().to_ascii_lowercase().starts_with("https://") {
            return;
        }
        let host = self.pm_host();
        if host.is_empty() {
            return;
        }
        let entries: Vec<Value> = self
            .vault
            .as_ref()
            .map(|v| v.for_host(&host).into_iter().take(6).map(|e| json!({"id": e.id, "user": e.user})).collect())
            .unwrap_or_default();
        if entries.is_empty() {
            return;
        }
        self.pm_last = Instant::now();
        if let Some(view) = self.active_view() {
            let data = json!({"host": host, "entries": entries});
            let _ = view.evaluate_script(&format!("window.__lumenAutofillShow&&__lumenAutofillShow({data})"));
        }
    }

    /// Opt-in: fill the first saved login when a login page opens (never in private tabs or on http).
    fn pm_autofill_auto(&mut self) {
        if !self.pm_autofill || self.vault.is_none() || !self.pm_normal_tab() {
            return;
        }
        if !self.active_url().to_ascii_lowercase().starts_with("https://") {
            return;
        }
        let host = self.pm_host();
        let id = self.vault.as_ref().and_then(|v| v.for_host(&host).first().map(|e| e.id));
        if let Some(id) = id {
            self.pm_fill_do(id, true);
        }
    }

    fn pm_cmd(&mut self, cmd: &str, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        match cmd {
            "pm-create" => {
                if self.pm_exists {
                    self.toast("A vault already exists");
                    return;
                }
                match vault::Vault::create(&s("pw"), vault::KDF_M, vault::KDF_T, vault::KDF_P).and_then(|vl| vault::save(&vl).map(|_| vl)) {
                    Ok(vl) => {
                        self.vault = Some(vl);
                        self.pm_exists = true;
                        self.pm_good();
                        self.toast("Vault created. The master password cannot be recovered");
                        self.pm_list_push("");
                    }
                    Err(e) => self.toast(&e),
                }
                self.push();
            }
            "pm-unlock" => {
                if self.pm_unlock(&s("pw")) {
                    self.pm_list_push("");
                }
                self.push();
            }
            "pm-lock" => {
                self.vault = None;
                self.pm_pending = None;
                self.eval_ui("S.pmlist=undefined;S.pmshow=null;pmFormClose()");
                self.toast("Vault locked");
                self.push();
            }
            "pm-list" => {
                if self.pm_need() {
                    self.pm_last = Instant::now();
                    self.pm_list_push(&s("q"));
                }
            }
            "pm-copy" | "pm-reveal" | "pm-open" => {
                if !self.pm_need() {
                    return;
                }
                self.pm_last = Instant::now();
                let what = s("what");
                let Some(e) = self.vault.as_ref().and_then(|vl| vl.get(id)) else { return };
                let js = zeroize::Zeroizing::new(match cmd {
                    "pm-reveal" => format!("pmReveal({},{})", id, json!(e.pass.as_str())),
                    "pm-open" => format!("pmFormOpen({})", json!({"id": e.id, "site": e.site, "user": e.user, "pass": e.pass.as_str(), "note": e.note})),
                    _ if what == "user" => format!("pmCopy({},'username')", json!(e.user)),
                    _ => format!("pmCopy({},'password')", json!(e.pass.as_str())),
                });
                self.eval_ui(&js);
            }
            "pm-fill" => self.pm_fill(id),
            "pm-generate" => {
                let n = v.get("len").and_then(|x| x.as_u64()).unwrap_or(20) as usize;
                let b = |k: &str, d: bool| v.get(k).and_then(|x| x.as_bool()).unwrap_or(d);
                match vault::generate(n, b("lower", true), b("upper", true), b("digits", true), b("symbols", true)) {
                    Ok(p) => self.eval_ui(&format!("pmGenerated({})", json!(p))),
                    Err(e) => self.toast(&e),
                }
            }
            "pm-add" | "pm-edit" => {
                if !self.pm_need() {
                    return;
                }
                let target = (cmd == "pm-edit" && id != 0).then_some(id);
                match self.pm_apply(&s("site"), &s("user"), &s("pass"), &s("note"), target) {
                    Ok(()) => {
                        self.pm_persist();
                        self.eval_ui("pmFormClose()");
                        self.toast("Saved");
                        self.pm_list_push("");
                    }
                    Err(e) => self.toast(&e),
                }
            }
            "pm-delete" => {
                if !self.pm_need() {
                    return;
                }
                if let Some(vl) = self.vault.as_mut() {
                    vl.delete(id);
                }
                self.pm_persist();
                self.pm_list_push("");
                self.push();
            }
            "pm-save" => {
                if self.vault.is_none() {
                    let pw = s("pw");
                    if pw.is_empty() || !self.pm_unlock(&pw) {
                        self.push();
                        return;
                    }
                }
                let Some(p) = self.pm_pending.take() else { return };
                match self.pm_apply(&p.host, &p.user, p.pass.as_str(), "", None) {
                    Ok(()) => {
                        self.pm_persist();
                        self.toast("Saved to your vault");
                    }
                    Err(e) => self.toast(&e),
                }
                self.pm_list_push("");
                self.push();
            }
            "pm-never" => {
                if let Some(p) = self.pm_pending.take() {
                    if !self.pm_never.contains(&p.host) && self.pm_never.len() < 500 {
                        self.pm_never.push(p.host.clone());
                        self.save_settings();
                    }
                }
                self.push();
            }
            "pm-dismiss" => {
                self.pm_pending = None;
                self.push();
            }
            "pm-import" => {
                if !self.pm_need() {
                    return;
                }
                let mut n = 0;
                for r in v.get("rows").and_then(|x| x.as_array()).into_iter().flatten().take(3000) {
                    let g = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("");
                    if self.pm_apply(g("site"), g("user"), g("pass"), g("note"), None).is_ok() {
                        n += 1;
                    }
                }
                self.pm_persist();
                self.toast(&format!("Imported {n} logins. Delete the CSV file you imported from"));
                self.pm_list_push("");
            }
            "pm-change" => {
                if !self.pm_need() || !self.pm_verify(&s("old")) {
                    return;
                }
                match self.vault.as_mut().map(|vl| vl.change_master(&s("new"))) {
                    Some(Ok(())) => {
                        self.pm_persist();
                        self.toast("Master password changed");
                    }
                    Some(Err(e)) => self.toast(&e),
                    None => {}
                }
            }
            "pm-delete-vault" => {
                if !self.pm_verify(&s("pw")) {
                    return;
                }
                let p = vault::path();
                let _ = std::fs::remove_file(p.with_extension("json.bak"));
                let _ = std::fs::remove_file(&p);
                self.vault = None;
                self.pm_exists = false;
                self.pm_pending = None;
                self.eval_ui("S.pmlist=undefined");
                self.toast("Vault deleted");
                self.push();
            }
            _ => {}
        }
    }

    fn settings_json(&self) -> Value {
        json!({"search": self.search, "sleep_minutes": self.sleep_min, "adblock": self.adblock.is_some(), "allow_risky_downloads": self.allow_risky, "theme": theme_name(), "layout": self.layout_mode, "low_memory": LOW_MEM.load(Ordering::Relaxed), "scripts_enabled": self.scripts_on, "script_prompt": self.script_prompt, "colors": self.colors, "notes_banner": self.notes_banner, "force_dark": self.force_dark, "auto_update": self.auto_update, "update_repo": self.update_repo, "pm_offer": self.pm_offer, "pm_never": self.pm_never, "pm_auto": self.pm_auto, "pm_autofill": self.pm_autofill, "vault_autolock": self.pm_autolock})
    }

    fn save_settings(&self) {
        store::save("settings.json", &self.settings_json());
    }

    /// Drop every webview and rebuild the active one so new settings take effect.
    fn rebuild_views(&mut self) {
        for t in self.tabs.iter_mut() {
            t.wv = None;
            t.loading = false;
        }
        let id = self.active;
        self.select(id);
    }

    fn set_option(&mut self, key: &str, val: Option<&Value>) {
        let mut rebuild = false;
        match key {
            "adblock" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.adblock = b.then(adblock_script);
                    rebuild = true;
                }
            }
            "risky" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.allow_risky = b;
                    rebuild = true;
                }
            }
            "search" => {
                if let Some(u) = val.and_then(|x| x.as_str()) {
                    if u.starts_with("https://") && u.contains("%s") && u.len() < 200 {
                        self.search = u.to_string();
                    }
                }
            }
            "colors" => match val {
                None | Some(Value::Null) => {
                    self.colors = Value::Null;
                    *COLORS.lock().unwrap() = "null".into();
                }
                Some(v) => match valid_colors(v) {
                    Some(c) => {
                        *COLORS.lock().unwrap() = c.to_string();
                        self.colors = c;
                    }
                    None => {
                        self.eval_ui("toast('Those colors are too hard to read together')");
                        self.push();
                        return;
                    }
                },
            },
            "vault_autolock" => {
                if let Some(m) = val.and_then(|x| x.as_u64()).filter(|m| [1, 5, 10, 30, 60].contains(m)) {
                    self.pm_autolock = m;
                }
            }
            "pm_auto" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.pm_auto = b;
                }
            }
            "pm_autofill" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.pm_autofill = b;
                }
            }
            "pm_offer" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.pm_offer = b;
                    if !b {
                        self.pm_pending = None;
                    }
                }
            }
            "auto_update" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.auto_update = b;
                    AUTO_UPDATE.store(b, Ordering::Relaxed);
                }
            }
            "force_dark" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.force_dark = b;
                    self.apply_site_live();
                }
            }
            "notes_banner" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.notes_banner = b;
                    if !b {
                        self.reminder = None;
                    }
                }
            }
            "theme" => {
                if let Some(t) = val.and_then(|x| x.as_str()) {
                    self.apply_theme(t);
                }
            }
            "layout" => {
                if let Some(l) = val.and_then(|x| x.as_str()) {
                    if l == "sidebar" || l == "top" {
                        self.layout_mode = l.to_string();
                        self.sw = SIDEBAR_W;
                        self.layout();
                    }
                }
            }
            "low_memory" => {
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    LOW_MEM.store(b, Ordering::Relaxed);
                    self.eval_ui("toast('Takes effect after you restart Lumen')");
                }
            }
            "scripts" => {
                if self.deny_locked() {
                    return;
                }
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.scripts_on = b;
                }
            }
            "script_prompt" => {
                if self.deny_locked() {
                    return;
                }
                if let Some(b) = val.and_then(|x| x.as_bool()) {
                    self.script_prompt = b;
                }
            }
            "sleep" => {
                if let Some(m) = val.and_then(|x| x.as_u64()) {
                    self.sleep_min = m.min(1440);
                    self.sleep_after = if m == 0 { Duration::MAX } else { Duration::from_secs(self.sleep_min * 60) };
                }
            }
            _ => return,
        }
        self.save_settings();
        if rebuild {
            self.rebuild_views();
            self.eval_ui("toast('Applied. This tab was reloaded')");
        }
        self.push();
    }

    fn clear_data(&mut self, what: &str) {
        if (what == "all" || what == "site") && self.deny_locked() {
            return;
        }
        match what {
            "site" => {
                let _ = self.ui.clear_all_browsing_data();
                self.eval_ui("toast('Cache, cookies and site data cleared')");
            }
            "all" => {
                let _ = self.ui.clear_all_browsing_data();
                self.hist.clear();
                self.bm.clear();
                self.hidden.clear();
                self.closed.clear();
                scripts::erase_all();
                self.clear_icons();
                self.notes.clear();
                self.decks.clear();
                self.groups.clear();
                self.reminder = None;
                for f in ["notes.json", "decks.json"] {
                    let _ = std::fs::remove_file(store::dir().join(f));
                }
                self.pending.clear();
                self.eval_ui("S.scripts=[];render()");
                for f in ["history.json", "bookmarks.json", "hidden.json", "session.json"] {
                    let _ = std::fs::remove_file(store::dir().join(f));
                }
                self.tabs.clear();
                self.dirty_hist = false;
                self.new_tab("", false);
                self.push_hist();
                self.eval_ui("toast('Everything erased')");
            }
            _ => {}
        }
    }

    fn push(&self) {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| json!({"id": t.id, "title": t.title, "url": t.url, "pinned": t.pinned, "private": t.private, "loading": t.loading, "group": t.group, "sleeping": t.wv.is_none() && !t.url.is_empty()}))
            .collect();
        let s = json!({"tabs": tabs, "active": self.active, "bm": self.bm, "sw": self.sw, "settings": self.settings_json(), "update": {"version": update::CURRENT, "status": self.update_status, "ready": self.update_ready, "configured": update::configured(&self.update_repo)}, "pm": self.pm_state(), "split": self.split.and_then(|(l, r)| self.split_geo().map(|(xl, xr, pw, top)| json!({"left": l, "right": r, "xl": xl, "xr": xr, "w": pw, "top": top}))), "editor": self.editor, "groups": self.groups.iter().map(|g| json!({"id": g.id, "name": g.name, "color": g.color, "collapsed": g.collapsed})).collect::<Vec<_>>(), "rename": self.rename_group.replace(0), "has_note": self.notes.contains_key(&note_host(&self.active_url())), "site_mode": self.sites.get(&note_host(&self.active_url())).and_then(|s| s.get("mode")).and_then(|m| m.as_str()).unwrap_or("default"), "reminder": self.reminder.as_ref().filter(|r| r.0 == self.active).and_then(|r| self.notes.get(&r.1).map(|n| json!({"host": r.1, "text": n.get("text").and_then(|x| x.as_str()).unwrap_or("").chars().take(200).collect::<String>()}))), "locked": self.locked(), "pw_set": self.pw_set, "ask": self.pending.iter().find(|p| p.0 == self.active).map(|p| json!({"name": p.1, "host": p.2}))});
        self.eval_ui(&format!("window.__s({})", s));
    }

    fn push_hist(&self) {
        let h: Vec<&(String, String)> = self.hist.iter().take(300).collect();
        self.eval_ui(&format!("S.hist={};render()", json!(h)));
    }

    fn update_title(&self) {
        let t = self.tabs.iter().find(|t| t.id == self.active).map(|t| t.title.clone()).unwrap_or_default();
        self.window.set_title(&if t.is_empty() { "Lumen".to_string() } else { format!("{t} — Lumen") });
    }

    fn active_view(&self) -> Option<&WebView> {
        self.tabs.iter().find(|t| t.id == self.active).and_then(|t| t.wv.as_ref())
    }

    fn active_url(&self) -> String {
        self.tabs.iter().find(|t| t.id == self.active).map(|t| t.url.clone()).unwrap_or_default()
    }

    fn cycle(&mut self, dir: i64) {
        let n = self.tabs.len() as i64;
        if n < 2 {
            return;
        }
        let i = self.tabs.iter().position(|t| t.id == self.active).unwrap_or(0) as i64;
        let id = self.tabs[((i + dir + n) % n) as usize].id;
        self.select(id);
    }

    fn panel(&mut self, name: &str) {
        if !self.top_mode() && self.sw == 0.0 {
            self.sw = SIDEBAR_W;
            self.layout();
            self.push();
        }
        if name == "history" {
            self.push_hist();
        }
        let _ = self.ui.focus();
        self.eval_ui(&format!("showPanel('{name}')"));
    }

    fn toggle_bookmark(&mut self) {
        let url = self.active_url();
        if url.is_empty() {
            return;
        }
        if let Some(i) = self.bm.iter().position(|b| b.0 == url) {
            self.bm.remove(i);
        } else {
            let title = self.tabs.iter().find(|t| t.id == self.active).map(|t| t.title.clone()).unwrap_or_default();
            self.bm.push((url, title));
        }
        store::save("bookmarks.json", &json!(self.bm));
        self.push();
    }

    fn key(&mut self, combo: &str) {
        match combo {
            "address" => self.focus_address(),
            "new" => self.new_tab("", false),
            "private" => self.new_tab("", true),
            "close" => self.close(self.active),
            "reopen" => {
                if let Some((u, _)) = self.closed.pop() {
                    self.new_tab(&u, false);
                }
            }
            "next" => self.cycle(1),
            "prev" => self.cycle(-1),
            "bookmark" => self.toggle_bookmark(),
            "history" => self.panel("history"),
            "bookmarks" => self.panel("bookmarks"),
            "settings" => self.panel("settings"),
            "split" => self.split_toggle(),
            "fill" => {
                let host = self.pm_host();
                let id = self.vault.as_ref().and_then(|v| v.for_host(&host).first().map(|e| e.id));
                match (&self.vault, id) {
                    (Some(_), Some(id)) => self.pm_fill(id),
                    (Some(_), None) => self.toast("No saved login for this site"),
                    _ => self.panel("pm"),
                }
            }
            "fold" => {
                if !self.top_mode() {
                    self.sw = if self.sw == 0.0 { SIDEBAR_W } else { 0.0 };
                    self.layout();
                    self.push();
                }
            }
            "reader" => {
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script(READER_JS);
                }
            }
            "hide" => {
                let token = random_nonce();
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script(&PICKER_JS.replace("__TOKEN__", &token));
                    let _ = v.focus();
                    self.picking = Some(self.active);
                    self.pick_token = token;
                }
            }
            "unhide" => {
                let h = host_of(&self.active_url());
                if self.hidden.remove(&h).is_some() {
                    store::save("hidden.json", &json!(self.hidden));
                    if let Some(v) = self.active_view() {
                        let _ = v.reload();
                    }
                    self.eval_ui("toast('Hidden elements restored for this site')");
                }
            }
            c if c.starts_with("tab") => {
                if let Ok(n) = c[3..].parse::<usize>() {
                    let id = if n == 9 { self.tabs.last().map(|t| t.id) } else { self.tabs.get(n - 1).map(|t| t.id) };
                    if let Some(id) = id {
                        self.select(id);
                    }
                }
            }
            _ => {}
        }
    }

    /// Messages from web pages. A page can post anything to window.ipc, so only a
    /// secret-nonce key message from the visible tab, or a hide-save while the picker is armed, is honoured.
    fn tab_ipc(&mut self, id: u64, v: &Value) {
        let nonce_ok = v.get("n").and_then(|n| n.as_str()) == Some(self.nonce.as_str());
        match v.get("cmd").and_then(|c| c.as_str()).unwrap_or("") {
            "pm-seen" if nonce_ok => {
                self.pm_field = Some(id);
                self.push();
                return;
            }
            "pm-captured" if nonce_ok => {
                let g = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                self.pm_capture(id, g("user"), g("pass"));
                return;
            }
            "pm-autofill" if nonce_ok && id == self.active => {
                self.pm_autofill();
                return;
            }
            "pm-autofill-auto" if nonce_ok && id == self.active => {
                self.pm_autofill_auto();
                return;
            }
            "pm-autofill-pick" if nonce_ok && id == self.active => {
                self.pm_fill(v.get("id").and_then(|x| x.as_u64()).unwrap_or(0));
                return;
            }
            "pm-autofill-manage" if nonce_ok && id == self.active => {
                self.panel("pm");
                return;
            }
            "focus" if nonce_ok => {
                self.focus_pane(id);
                return;
            }
            _ => {}
        }
        // In split view a key press in the other pane switches to it first.
        if self.split_other(self.active) == Some(id) && nonce_ok && v.get("cmd").and_then(|c| c.as_str()) == Some("key") {
            self.focus_pane(id);
        }
        if v.get("cmd").and_then(|c| c.as_str()) == Some("icon") {
            self.icon_msg(id, v);
            return;
        }
        if id != self.active {
            return;
        }
        match v.get("cmd").and_then(|c| c.as_str()).unwrap_or("") {
            "key" => {
                let ok = v.get("n").and_then(|n| n.as_str()) == Some(self.nonce.as_str());
                let combo = v.get("combo").and_then(|c| c.as_str()).unwrap_or("");
                if ok && TAB_KEYS.contains(&combo) {
                    self.key(combo);
                }
            }
            "hide-save" if self.picking == Some(id) && !self.pick_token.is_empty() && v.get("t").and_then(|x| x.as_str()) == Some(self.pick_token.as_str()) => {
                self.picking = None;
                self.pick_token.clear();
                let sel = v.get("sel").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let host = host_of(&self.active_url());
                if !host.is_empty() && safe_selector(&sel) {
                    let e = self.hidden.entry(host).or_default();
                    if !e.contains(&sel) && e.len() < 50 {
                        e.push(sel);
                    }
                    store::save("hidden.json", &json!(self.hidden));
                    self.eval_ui("toast('Hidden for good on this site. Ctrl+Shift+U brings it back')");
                }
            }
            _ => {}
        }
    }

    fn ipc(&mut self, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        match v.get("cmd").and_then(|c| c.as_str()).unwrap_or("") {
            "ready" => {
                self.eval_ui(&format!("S.icons={};render()", json!(self.icons)));
                self.push();
                self.push_hist();
                self.select(self.active);
            }
            "go" => self.go(&s("text")),
            "open" => {
                if v.get("newtab").and_then(|x| x.as_bool()).unwrap_or(false) {
                    self.new_tab(&s("url"), false)
                } else {
                    self.go_url(&s("url"))
                }
            }
            "select" => self.select(id),
            "close" => self.close(id),
            "new" => self.new_tab("", false),
            "private" => self.new_tab("", true),
            "pin" => {
                if let Some(t) = self.tab(id) {
                    t.pinned = !t.pinned;
                    if t.pinned {
                        t.group = 0;
                    }
                }
                self.after_group_change();
                self.dirty_session = true;
                self.push();
            }
            "back" => {
                if let Some(w) = self.active_view() {
                    let _ = w.evaluate_script("history.back()");
                }
            }
            "fwd" => {
                if let Some(w) = self.active_view() {
                    let _ = w.evaluate_script("history.forward()");
                }
            }
            "reload" => {
                if let Some(w) = self.active_view() {
                    let _ = w.reload();
                }
            }
            "bookmark" => self.toggle_bookmark(),
            "delbm" => {
                let u = s("url");
                self.bm.retain(|b| b.0 != u);
                store::save("bookmarks.json", &json!(self.bm));
                self.push();
            }
            "fold" => self.key("fold"),
            "clearhist" => {
                self.clear_icons();
                self.hist.clear();
                self.dirty_hist = true;
                self.push_hist();
            }
            "key" => self.key(&s("combo")),
            "overlay" => {
                let on = v.get("on").and_then(|x| x.as_bool()).unwrap_or(false);
                if self.overlay != on {
                    self.overlay = on;
                    self.layout();
                    if !on {
                        if let Some(w) = self.active_view() {
                            let _ = w.focus();
                        }
                    }
                }
            }
            "ui-h" => {
                if let Some(hh) = v.get("h").and_then(|x| x.as_f64()) {
                    let (_, wh) = self.size();
                    let hh = hh.max(TOPBAR_H).min((wh * 0.75).max(TOPBAR_H));
                    if (self.top_h - hh).abs() > 0.5 {
                        self.top_h = hh;
                        if self.top_mode() && !self.overlay {
                            self.layout();
                        }
                    }
                }
            }
            "set" => self.set_option(&s("key"), v.get("value")),
            "unlock" => self.unlock(&s("pw")),
            "lock" => {
                self.unlocked_until = None;
                self.push();
            }
            "setpw" => {
                let pw = s("pw");
                if self.locked() {
                    self.eval_ui("toast('Unlock first')");
                } else if pw.chars().count() < 6 {
                    self.eval_ui("toast('Use at least 6 characters')");
                } else if scripts::set_password(&pw) {
                    self.pw_set = true;
                    self.unlocked_until = Some(Instant::now() + Duration::from_secs(600));
                    self.eval_ui("toast('Password set')");
                    self.push();
                }
            }
            "clearpw" => {
                if !self.deny_locked() {
                    scripts::clear_password();
                    self.pw_set = false;
                    self.unlocked_until = None;
                    self.eval_ui("toast('Password removed')");
                    self.push();
                }
            }
            "script-answer" => self.script_answer(v),
            "editor-close" => {
                self.editor = false;
                self.layout();
                if let Some(w) = self.active_view() {
                    let _ = w.focus();
                }
            }
            c if c.starts_with("group-") || c == "tab-group" || c.starts_with("deck") => self.group_cmd(c, v),
            c if c.starts_with("note") || c == "remind-dismiss" => self.note_cmd(c, v),
            "update-check" => {
                if !update::configured(&self.update_repo) {
                    self.update_status = "Updates are not set up yet (see the README)".into();
                } else {
                    self.update_status = "Checking...".into();
                    let (p, repo) = (self.proxy.clone(), self.update_repo.clone());
                    std::thread::spawn(move || {
                        let _ = p.send_event(Ev::Update(update::check_and_stage(&repo)));
                    });
                }
                self.push();
            }
            "update-apply" => {
                self.dirty_session = true;
                self.flush();
                match update::apply_staged() {
                    Ok(true) => {
                        update::relaunch();
                        self.quit = true;
                    }
                    Ok(false) => self.toast("No update is ready"),
                    Err(e) => self.toast(&e),
                }
            }
            c if c.starts_with("pm-") => self.pm_cmd(c, v),
            c if c.starts_with("split") => self.split_cmd(c, v),
            c if c.starts_with("theme-") => self.theme_cmd(c, v),
            c if c.starts_with("site") => self.site_cmd(c, v),
            c if c.starts_with("script-") => self.script_cmd(c, v),
            "clear" => self.clear_data(&s("what")),
            _ => {}
        }
    }

    fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Ui(v) => self.ipc(&v),
            Ev::Tab(id, v) => self.tab_ipc(id, &v),
            Ev::Open(u) => {
                // Popup limiter: at most 3 pop-up tabs per 10 seconds.
                self.popups.retain(|t| t.elapsed() < Duration::from_secs(10));
                if self.popups.len() >= 3 {
                    self.eval_ui("toast('Pop-up blocked')");
                } else {
                    self.popups.push(Instant::now());
                    let g = self.tabs.iter().find(|t| t.id == self.active && !t.private).map(|t| t.group).unwrap_or(0);
                    self.new_tab(&u, false);
                    if g != 0 {
                        if let Some(t) = self.tabs.last_mut() {
                            t.group = g;
                        }
                        self.after_group_change();
                    }
                }
            }
            Ev::Toast(m) => self.eval_ui(&format!("toast({})", json!(m))),
            Ev::Icon(host, uri) => {
                self.icon_busy.retain(|h| h != &host);
                if let Some(uri) = uri {
                    if self.icon_order.len() >= 150 {
                        let old = self.icon_order.remove(0);
                        self.icons.remove(&old);
                    }
                    self.icon_order.push(host.clone());
                    self.icons.insert(host.clone(), uri.clone());
                    store::save("icons.json", &json!(self.icons));
                    self.eval_ui(&format!("S.icons[{}]={};render()", json!(host), json!(uri)));
                }
            }
            Ev::Update(o) => {
                match o {
                    update::Outcome::UpToDate => self.update_status = "You're up to date".into(),
                    update::Outcome::Ready(v) => {
                        self.update_status = format!("Version {v} is ready");
                        self.update_ready = Some(v);
                    }
                    update::Outcome::Error(e) => self.update_status = format!("Update problem: {e}"),
                }
                self.push();
            }
            Ev::Title(id, title) => {
                let mut url = None;
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    t.title = title.clone();
                    if let Some(v) = &t.wv {
                        if let Ok(u) = v.url() {
                            t.url = u;
                        }
                    }
                    if !t.private {
                        url = Some(t.url.clone());
                    }
                }
                if let Some(u) = url {
                    if let Some(h) = self.hist.iter_mut().find(|h| h.0 == u) {
                        h.1 = title;
                        self.dirty_hist = true;
                    }
                }
                if id == self.active {
                    self.update_title();
                }
                self.push();
            }
            Ev::Load(id, started, url) => {
                let mut record = None;
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    t.loading = started;
                    if !url.is_empty() && url != "about:blank" {
                        t.url = url.clone();
                    }
                    if !started && !t.private && url.starts_with("http") {
                        record = Some(t.title.clone());
                    }
                }
                if started && self.reminder.as_ref().map(|r| r.0 == id).unwrap_or(false) {
                    self.reminder = None;
                }
                if started {
                    if self.pm_field == Some(id) {
                        self.pm_field = None;
                    }
                    let new_host = note_host(&url);
                    if self.pm_pending.as_ref().map(|p| p.tab == id && p.host != new_host).unwrap_or(false) {
                        self.pm_pending = None;
                    }
                }
                if !started {
                    self.run_scripts(id, &url);
                    let h = note_host(&url);
                    if self.notes_banner && self.notes.contains_key(&h) {
                        self.reminder = Some((id, h));
                    }
                }
                if let Some(title) = record {
                    self.hist.retain(|h| h.0 != url);
                    self.hist.insert(0, (url, title));
                    self.hist.truncate(3000);
                    self.dirty_hist = true;
                }
                self.dirty_session = true;
                self.push();
            }
            Ev::Tick => {
                let active = self.active;
                let partner = self.split_other(active);
                let after = self.sleep_after;
                let mut slept = false;
                if self.vault.is_some() && self.pm_last.elapsed() > Duration::from_secs(self.pm_autolock.max(1) * 60) {
                    self.vault = None; // auto-lock after 10 idle minutes
                    self.pm_pending = None;
                    self.eval_ui("S.pmlist=undefined;S.pmshow=null;pmFormClose()");
                    slept = true;
                }
                for t in self.tabs.iter_mut() {
                    if t.id != active && Some(t.id) != partner && t.wv.is_some() && t.used.elapsed() > after {
                        t.wv = None; // frees the renderer process for this tab
                        t.loading = false;
                        slept = true;
                    }
                }
                if slept {
                    self.push();
                }
                self.flush();
            }
        }
    }

    fn after_group_state_restore(&mut self) {
        let used: HashSet<u64> = self.tabs.iter().map(|t| t.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
        self.normalize();
    }

    fn flush(&mut self) {
        if self.dirty_session {
            let list: Vec<&Tab> = self.tabs.iter().filter(|t| !t.private && !t.url.is_empty()).collect();
            let active = list.iter().position(|t| t.id == self.active).unwrap_or(0);
            let tabs: Vec<Value> = list.iter().map(|t| json!({"url": t.url, "title": t.title, "pinned": t.pinned, "group": t.group})).collect();
            let groups: Vec<Value> = self.groups.iter().map(|g| json!({"id": g.id, "name": g.name, "color": g.color, "collapsed": g.collapsed})).collect();
            store::save("session.json", &json!({"active": active, "tabs": tabs, "groups": groups}));
            self.dirty_session = false;
        }
        if self.dirty_hist {
            store::save("history.json", &json!(self.hist));
            self.dirty_hist = false;
        }
    }
}

fn main() {
    // No console window in any build, so write panics to a file instead.
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(store::dir().join("crash.log"), info.to_string());
    }));
    let settings = store::load("settings.json");
    update::cleanup_old();
    let auto_update = settings.get("auto_update").and_then(|v| v.as_bool()).unwrap_or(true);
    AUTO_UPDATE.store(auto_update, Ordering::Relaxed);
    let update_repo = settings.get("update_repo").and_then(|v| v.as_str()).filter(|r| update::repo_ok(r)).unwrap_or(update::DEFAULT_REPO).to_string();
    // A verified update that was downloaded last time is installed before anything opens.
    if auto_update && update::configured(&update_repo) {
        if let Ok(true) = update::apply_staged() {
            update::relaunch();
            return;
        }
    }
    let colors = settings.get("colors").and_then(valid_colors).unwrap_or(Value::Null);
    *COLORS.lock().unwrap() = colors.to_string();
    let search = settings.get("search").and_then(|v| v.as_str()).unwrap_or("https://www.google.com/search?q=%s").to_string();
    let sleep_min = settings.get("sleep_minutes").and_then(|v| v.as_u64()).unwrap_or(15).min(1440);
    let adblock_on = settings.get("adblock").and_then(|v| v.as_bool()).unwrap_or(false);
    let allow_risky = settings.get("allow_risky_downloads").and_then(|v| v.as_bool()).unwrap_or(false);
    let scripts_on = settings.get("scripts_enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let script_prompt = settings.get("script_prompt").and_then(|v| v.as_bool()).unwrap_or(true);
    let layout_mode = settings.get("layout").and_then(|v| v.as_str()).filter(|l| *l == "top" || *l == "sidebar").unwrap_or("sidebar").to_string();
    LOW_MEM.store(settings.get("low_memory").and_then(|v| v.as_bool()).unwrap_or(false), Ordering::Relaxed);
    THEME.store(theme_id(settings.get("theme").and_then(|v| v.as_str()).unwrap_or("light")), Ordering::Relaxed);

    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Lumen")
        .with_inner_size(LogicalSize::new(1200.0, 780.0))
        .with_theme(window_theme())
        .with_window_icon(tao::window::Icon::from_rgba(ICON_RGBA.to_vec(), 64, 64).ok())
        .build(&event_loop)
        .expect("window");

    let mut ctx = WebContext::new(Some(store::dir().join("WebView2")));
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let p_ipc = proxy.clone();
    let ui_layout = serde_json::json!(layout_mode).to_string();
    let ui = builder(&mut ctx)
        .with_custom_protocol("lumen".into(), move |_id, req| {
            let (body, mime): (Cow<'static, [u8]>, &str) = match req.uri().path() {
                "/ui.html" => (Cow::Owned(UI_HTML.replace("__THEME__", theme_name()).replace("__LAYOUT__", &ui_layout).replace("__COLORS__", &COLORS.lock().map(|c| if c.is_empty() { "null".to_string() } else { c.clone() }).unwrap_or_else(|_| "null".into())).into_bytes()), "text/html; charset=utf-8"),
                "/f/JetBrainsMono-Regular.woff2" => (Cow::Borrowed(F_REG), "font/woff2"),
                "/f/JetBrainsMono-Medium.woff2" => (Cow::Borrowed(F_MED), "font/woff2"),
                "/f/JetBrainsMono-Bold.woff2" => (Cow::Borrowed(F_BOLD), "font/woff2"),
                "/icon.png" => (Cow::Borrowed(ICON_PNG), "image/png"),
                _ => (Cow::Borrowed(&b""[..]), "text/plain"),
            };
            Response::builder()
                .header("Content-Type", mime)
                .header("Content-Security-Policy", UI_CSP)
                .header("X-Content-Type-Options", "nosniff")
                .header("X-Frame-Options", "DENY")
                .header("Referrer-Policy", "no-referrer")
                .body(body)
                .unwrap()
        })
        .with_url(ui_url())
        .with_bounds(rect(0.0, 0.0, size.width, size.height))
        .with_initialization_script(KEYS_JS.replace("__NONCE__", "ui"))
        .with_background_color(bg_color())
        .with_focused(true)
        .with_ipc_handler(move |req| {
            // Only the browser's own page may command the browser (not any frame or page that ends up inside this webview).
            if !req.uri().to_string().starts_with(UI_ORIGIN) {
                return;
            }
            if let Ok(v) = serde_json::from_str::<Value>(req.body()) {
                let _ = p_ipc.send_event(Ev::Ui(v));
            }
        })
        .with_navigation_handler(|u| u.starts_with(UI_ORIGIN))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_permission_handler(|_| PermissionResponse::Deny)
        .build_as_child(&window)
        .expect("ui webview");

    let adblock = adblock_on.then(adblock_script);

    let hidden: HashMap<String, Vec<String>> = store::load("hidden.json")
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();

    let mut app = App {
        window,
        ui,
        ctx,
        proxy: proxy.clone(),
        tabs: Vec::new(),
        active: 0,
        next: 1,
        closed: Vec::new(),
        bm: pairs(&store::load("bookmarks.json")),
        hist: pairs(&store::load("history.json")),
        hidden,
        search,
        sleep_after: if sleep_min == 0 { Duration::MAX } else { Duration::from_secs(sleep_min * 60) },
        adblock,
        sleep_min,
        sw: SIDEBAR_W,
        downloads: dirs::download_dir().unwrap_or_else(std::env::temp_dir),
        dirty_session: false,
        dirty_hist: false,
        nonce: random_nonce(),
        picking: None,
        popups: Vec::new(),
        allow_risky,
        scripts_on,
        script_prompt,
        pw_set: scripts::has_password(),
        unlocked_until: None,
        fails: 0,
        lockout_until: None,
        pending: Vec::new(),
        editor: false,
        colors,
        groups: Vec::new(),
        next_group: 1,
        rename_group: Cell::new(0),
        decks: store::load("decks.json").as_array().cloned().unwrap_or_default(),
        notes: store::load("notes.json").as_object().cloned().unwrap_or_default(),
        notes_banner: settings.get("notes_banner").and_then(|v| v.as_bool()).unwrap_or(true),
        reminder: None,
        sites: store::load("sites.json").as_object().map(|o| o.iter().filter_map(|(h, c)| host_ok(h).then(|| valid_site_cfg(c).map(|c| (h.clone(), c))).flatten()).filter(|(_, c)| c.get("mode").and_then(|m| m.as_str()) != Some("default")).collect()).unwrap_or_default(),
        force_dark: settings.get("force_dark").and_then(|v| v.as_bool()).unwrap_or(false),
        vault: None,
        pm_exists: vault::exists(),
        pm_last: Instant::now(),
        pm_fails: 0,
        pm_lock_until: None,
        pm_lock_secs: 0,
        pm_autolock: settings.get("vault_autolock").and_then(|v| v.as_u64()).filter(|m| [1, 5, 10, 30, 60].contains(m)).unwrap_or(10),
        pm_auto: settings.get("pm_auto").and_then(|v| v.as_bool()).unwrap_or(false),
        pm_autofill: settings.get("pm_autofill").and_then(|v| v.as_bool()).unwrap_or(false),
        pick_token: String::new(),
        icons: store::load("icons.json").as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_str().filter(|u| u.starts_with("data:image/")).map(|u| (k.clone(), u.to_string()))).collect()).unwrap_or_default(),
        icon_order: Vec::new(),
        icon_busy: Vec::new(),
        pm_field: None,
        pm_pending: None,
        pm_never: settings.get("pm_never").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().filter(|h| host_ok(h)).map(String::from)).collect()).unwrap_or_default(),
        pm_offer: settings.get("pm_offer").and_then(|v| v.as_bool()).unwrap_or(true),
        split: None,
        update_repo: update_repo.clone(),
        update_status: String::new(),
        update_ready: None,
        auto_update,
        layout_mode,
        top_h: TOPBAR_H,
        overlay: false,
        quit: false,
    };

    if settings.is_null() {
        app.save_settings();
    }

    // Restore last session. Tabs come back asleep: no webview until selected.
    let session = store::load("session.json");
    let groups: Vec<Group> = session
        .get("groups")
        .and_then(|g| g.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|g| {
                    Some(Group {
                        id: g.get("id")?.as_u64()?,
                        name: g.get("name")?.as_str()?.chars().filter(|c| !c.is_control()).take(30).collect(),
                        color: g.get("color").and_then(|c| c.as_str()).filter(|c| lum(c).is_some()).unwrap_or(GROUP_COLORS[0]).to_string(),
                        collapsed: g.get("collapsed").and_then(|c| c.as_bool()).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    app.next_group = groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
    let mut restored_active = 0usize;
    if let Some(list) = session.get("tabs").and_then(|t| t.as_array()) {
        restored_active = session.get("active").and_then(|a| a.as_u64()).unwrap_or(0) as usize;
        for t in list {
            if !t.get("url").and_then(|x| x.as_str()).map(safe_url).unwrap_or(false) {
                continue;
            }
            let id = app.next;
            app.next += 1;
            app.tabs.push(Tab {
                id,
                url: t.get("url").and_then(|x| x.as_str()).unwrap_or("").into(),
                title: t.get("title").and_then(|x| x.as_str()).unwrap_or("").into(),
                pinned: t.get("pinned").and_then(|x| x.as_bool()).unwrap_or(false),
                private: false,
                loading: false,
                group: t.get("group").and_then(|x| x.as_u64()).filter(|g| groups.iter().any(|gg| gg.id == *g)).unwrap_or(0),
                used: Instant::now(),
                wv: None,
            });
        }
    }
    app.groups = groups;
    app.after_group_state_restore();
    if app.tabs.is_empty() {
        let id = app.next;
        app.next += 1;
        app.tabs.push(Tab { id, url: String::new(), title: String::new(), pinned: false, private: false, loading: false, group: 0, used: Instant::now(), wv: None });
        restored_active = 0;
    }
    app.active = app.tabs[restored_active.min(app.tabs.len() - 1)].id;

    // Background update check: shortly after start, then every 6 hours. Downloads are verified and
    // staged; they are installed the next time Lumen starts (or when you press Restart to update).
    let up = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        loop {
            if AUTO_UPDATE.load(Ordering::Relaxed) && update::configured(&update_repo) {
                let _ = up.send_event(Ev::Update(update::check_and_stage(&update_repo)));
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });

    // One timer thread: wakes once a minute to sleep idle tabs and flush to disk.
    let tick = proxy.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(60));
        if tick.send_event(Ev::Tick).is_err() {
            break;
        }
    });

    event_loop.run(move |event, _, cf| {
        *cf = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                app.dirty_session = true;
                app.flush();
                *cf = ControlFlow::Exit;
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => app.layout(),
            Event::UserEvent(ev) => {
                app.on_event(ev);
                if app.quit {
                    *cf = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(a: &str, b: &str, sd: &str, t: &str) -> Value {
        json!({"accent": a, "bg": b, "side": sd, "text": t})
    }

    #[test]
    fn presets_are_readable() {
        let presets = [
            set("#b45309", "#fbf6ec", "#f1e9d8", "#3b3226"),
            set("#0284c7", "#f4f9fc", "#e6f1f7", "#12303f"),
            set("#15803d", "#f6faf5", "#e8f1e6", "#1c2b1f"),
            set("#e11d48", "#fff7f8", "#fdeaed", "#3a1f26"),
            set("#f59e0b", "#1a1a1a", "#242424", "#eaeaea"),
            set("#8b7cff", "#0b1020", "#121935", "#e8ecff"),
        ];
        for p in presets {
            assert!(valid_colors(&p).is_some(), "{p}");
        }
    }

    #[test]
    fn unreadable_or_malformed_colors_are_refused() {
        assert!(valid_colors(&set("#2563eb", "#ffffff", "#ffffff", "#ffffff")).is_none());
        assert!(valid_colors(&set("#ffffff", "#ffffff", "#f5f6f8", "#1f2430")).is_none());
        assert!(valid_colors(&set("red", "#ffffff", "#f5f6f8", "#1f2430")).is_none());
        assert!(valid_colors(&json!({"accent": "#2563eb"})).is_none());
        assert!(valid_colors(&set("#2563eb", "#ffffff", "#f5f6f8", "#1f2430")).is_some());
    }

    #[test]
    fn site_looks_are_validated() {
        assert!(valid_site_cfg(&json!({"mode": "dark"})).is_some());
        assert!(valid_site_cfg(&json!({"mode": "evil"})).is_none());
        let ok = json!({"mode": "custom", "bg": "#14161b", "text": "#e6e8ee", "link": "#6ea8fe", "strong": true});
        assert!(valid_site_cfg(&ok).is_some());
        let low = json!({"mode": "custom", "bg": "#ffffff", "text": "#fafafa", "link": "#6ea8fe"});
        assert!(valid_site_cfg(&low).is_none());
        let inj = json!({"mode": "custom", "bg": "red;}body{display:none", "text": "#000000", "link": "#0000ff"});
        assert!(valid_site_cfg(&inj).is_none());
    }

    #[test]
    fn risky_download_names() {
        for n in ["setup.exe", "SETUP.EXE", "a.exe.", "a.exe  ", "run.ps1", "x.lnk", "macro.docm", "photo.png:evil.exe", "a.txt:hidden", "disk.iso", "task.js"] {
            assert!(risky_name(n), "{n} must be blocked");
        }
        for n in ["photo.png", "report.pdf", "notes.txt", "archive.zip", "song.mp3", "noextension"] {
            assert!(!risky_name(n), "{n} must be allowed");
        }
    }

    #[test]
    fn login_sites_are_normalised() {
        assert_eq!(norm_site("https://www.Example.com/login?x=1").as_deref(), Some("example.com"));
        assert_eq!(norm_site("example.com/path").as_deref(), Some("example.com"));
        assert_eq!(norm_site("accounts.example.com:8443").as_deref(), Some("accounts.example.com"));
        assert_eq!(norm_site("localhost").as_deref(), Some("localhost"));
        assert!(norm_site("").is_none() && norm_site("not a host").is_none() && norm_site("com").is_none());
        assert!(norm_site("javascript:alert(1)").is_none());
    }

    #[test]
    fn url_schemes() {
        assert!(safe_url("https://a.com") && safe_url("http://a.com"));
        assert!(!safe_url("file:///c:/x") && !safe_url("javascript:alert(1)") && !safe_url("data:text/html,x"));
        assert!(!safe_selector("a{color:red}") && safe_selector("div.ad>p:nth-of-type(2)"));
    }
}
