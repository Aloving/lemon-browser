#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod launcher;
mod metrics;
mod modules;
mod pac;
mod proxy_check;

use std::borrow::Cow;
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use config::{
    AppConfig, DockApp, GEMINI_HOME_URL, HistoryEntry, LEMON_HOME_URL, LEMON_SETTINGS_URL,
    LaunchMacro, ProxyMode, QuickLink, SystemApp, extract_host, strip_tracking_query_params,
};
use launcher::{IconCache, SystemSnapshot};
use metrics::MemorySnapshot;
use modules::{ModuleAction, ModuleRegistry};
use pac::PacServer;
use proxy_check::ProxyHealth;
use serde::Serialize;
use serde_json::Value;
use tao::{
    dpi::{LogicalSize, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Icon, Window, WindowBuilder},
};
use wry::{
    MemoryUsageLevel, NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, Rect,
    WebContext, WebView, WebViewBuilder,
    dpi::{PhysicalPosition as WryPos, PhysicalSize as WrySize},
    http::Response,
};

#[cfg(windows)]
use wry::{ScrollBarStyle, WebViewBuilderExtWindows, WebViewExtWindows};

const SHELL_HTML: &str = include_str!("ui/shell.html");
const HOME_HTML: &str = include_str!("ui/home.html");
const ICON_64_PNG: &[u8] = include_bytes!("../assets/icon-64.png");
const ICON_48_RGBA: &[u8] = include_bytes!("../assets/icon-48.rgba");

const TAB_STRIP_HEIGHT: f64 = 32.0;
const NAV_BAR_HEIGHT: f64 = 44.0;
const DOCK_STRIP_HEIGHT: f64 = 38.0;
const GEMINI_TAB_ID: u64 = 900_000;

/// Injected into every content tab to sync SPA navigation (YouTube, SPAs)
/// and forward browser keyboard shortcuts (Ctrl+L/T/W/Tab) to Rust.
const CONTENT_BRIDGE_JS: &str = r#"
(function() {
    if (window.__lemonBridgeInstalled) return;
    window.__lemonBridgeInstalled = true;

    let lastHref = location.href;
    function notifyUrl() {
        if (location.href !== lastHref) {
            lastHref = location.href;
            try {
                window.ipc.postMessage(JSON.stringify({ type: 'content:url', url: lastHref }));
            } catch (_) {}
        }
    }

    const origPush = history.pushState;
    history.pushState = function() {
        const res = origPush.apply(this, arguments);
        notifyUrl();
        return res;
    };

    const origReplace = history.replaceState;
    history.replaceState = function() {
        const res = origReplace.apply(this, arguments);
        notifyUrl();
        return res;
    };

    window.addEventListener('popstate', notifyUrl);
    window.addEventListener('yt-navigate-finish', notifyUrl);

    window.addEventListener('keydown', (e) => {
        if (!e.isTrusted) return;
        const mod = e.ctrlKey || e.metaKey;
        const key = (e.key || '').toLowerCase();
        const code = e.code || '';
        if (e.altKey && !mod && (key === 'g' || code === 'KeyG')) {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:toggle_gemini' })); } catch (_) {}
        } else if (mod && (key === 'l' || code === 'KeyL')) {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:focus_omnibox' })); } catch (_) {}
        } else if (mod && (key === 't' || code === 'KeyT')) {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:new_tab' })); } catch (_) {}
        } else if (mod && (key === 'w' || code === 'KeyW')) {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:close_tab' })); } catch (_) {}
        } else if (mod && e.key === 'Tab') {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:cycle_tab', reverse: e.shiftKey })); } catch (_) {}
        }
    }, true);
})();
"#;

#[derive(Debug)]
enum UserEvent {
    ShellIpc(String),
    TabIpc { tab_id: u64, origin: String, body: String },
    TabPageLoad { tab_id: u64, started: bool, url: String },
    TabTitleChanged { tab_id: u64, title: String },
    OpenInNewTab { url: String, activate: bool },
    MetricsUpdated(MemorySnapshot),
    ProxyHealthUpdated(ProxyHealth),
    SystemStatusUpdated(SystemSnapshot),
    LaunchNotice { text: String, ok: bool },
    DumpMetricsAndExit(String),
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    loading: bool,
    pinned: bool,
    isolated_proxy: Option<String>,
    allow_home_nav: Arc<AtomicBool>,
    webview: Option<WebView>,
}

#[derive(Serialize)]
struct TabDto {
    id: u64,
    url: String,
    title: String,
    loading: bool,
    proxied: bool,
    pinned: bool,
    isolated_proxy: Option<String>,
    loaded: bool,
}

#[derive(Serialize)]
struct ShellInitPayload<'a> {
    active_url: &'a str,
    active_tab_id: u64,
    active_proxied: bool,
    active_pinned: bool,
    active_isolated_proxy: Option<&'a str>,
    tabs: Vec<TabDto>,
    proxy_mode: &'a str,
    socks5_proxy: &'a str,
    http_proxy: &'a str,
    gemini_proxy: &'a str,
    low_memory_mode: bool,
    dock_pinned: bool,
    theme_css: String,
    modules: Vec<modules::ModuleStateDto>,
    dock_apps: &'a [DockApp],
    quick_links: &'a [QuickLink],
    history: &'a [HistoryEntry],
    proxy_health: &'a ProxyHealth,
    system_apps: &'a [SystemApp],
    launch_macros: &'a [LaunchMacro],
    system_status: &'a SystemSnapshot,
}

#[derive(Serialize)]
struct HomeStatePayload<'a> {
    proxy_mode: &'a str,
    socks5_proxy: &'a str,
    http_proxy: &'a str,
    gemini_proxy: &'a str,
    proxy_bypass: &'a str,
    proxy_domains: &'a [String],
    search_engine: &'a str,
    dock_pinned: bool,
    webrtc_protect: bool,
    smartscreen_enabled: bool,
    https_upgrades: bool,
    strip_tracking_params: bool,
    yt_clean: bool,
    theme_name: String,
    theme_css: String,
    dock_apps: &'a [DockApp],
    quick_links: &'a [QuickLink],
    history: &'a [HistoryEntry],
    proxy_health: &'a ProxyHealth,
    system_apps: &'a [SystemApp],
    launch_macros: &'a [LaunchMacro],
    system_status: &'a SystemSnapshot,
}

struct CliArgs {
    url: Option<String>,
    proxy_override: Option<ProxyMode>,
    low_ram_override: Option<bool>,
    restore_session: bool,
    dump_metrics_path: Option<String>,
    dump_metrics_delay_secs: u64,
}

fn parse_cli() -> CliArgs {
    let mut args = std::env::args().skip(1);
    let mut url = None;
    let mut proxy_override = None;
    let mut low_ram_override = None;
    let mut restore_session = false;
    let mut dump_metrics_path = None;
    let mut dump_metrics_delay_secs = 8;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => url = args.next(),
            "--proxy" => {
                if let Some(p) = args.next() {
                    proxy_override = Some(ProxyMode::from_str(&p));
                }
            }
            "--low-ram" => low_ram_override = Some(true),
            "--restore-session" => restore_session = true,
            "--dump-metrics" => {
                dump_metrics_path = args.next();
                if let Some(secs) = args.next() {
                    if let Ok(parsed) = secs.parse::<u64>() {
                        dump_metrics_delay_secs = parsed;
                    }
                }
            }
            _ => {}
        }
    }

    CliArgs {
        url,
        proxy_override,
        low_ram_override,
        restore_session,
        dump_metrics_path,
        dump_metrics_delay_secs,
    }
}

const MAX_OPEN_TABS: usize = 30;

fn is_trusted_home_origin(url: &str) -> bool {
    let u = url.trim();
    u == "http://lemon.localhost"
        || u.starts_with("http://lemon.localhost/")
        || u.starts_with("http://lemon.localhost?")
        || u.starts_with("http://lemon.localhost#")
        || u == "https://lemon.localhost"
        || u.starts_with("https://lemon.localhost/")
        || u.starts_with("https://lemon.localhost?")
        || u.starts_with("https://lemon.localhost#")
        || u.starts_with("lemon://")
}

fn is_home_url(url: &str) -> bool {
    is_trusted_home_origin(url)
}

fn is_safe_external_url(url: &str) -> bool {
    let u = url.trim();
    (u.starts_with("http://") || u.starts_with("https://")) && !is_trusted_home_origin(u)
}

fn is_gemini_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.eq_ignore_ascii_case("lemon://gemini") {
        return true;
    }
    if let Some(host) = extract_host(trimmed) {
        return host == "gemini.google.com" || host.ends_with(".gemini.google.com");
    }
    false
}

fn is_gemini_allowed_host(url: &str) -> bool {
    let Some(host) = extract_host(url) else {
        return false;
    };
    const ALLOWED: &[&str] = &[
        "gemini.google.com",
        "accounts.google.com",
        "accounts.youtube.com",
        "myaccount.google.com",
        "consent.google.com",
        "gds.google.com",
        "ogs.google.com",
        "aistudio.google.com",
        "googleusercontent.com",
        "g.co",
    ];
    ALLOWED
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{}", d)))
}

fn decode_query_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn split_gemini_prompt(url: &str) -> (String, Option<String>) {
    if let Some((base, frag)) = url.split_once("#lemon_prompt=") {
        let prompt = decode_query_component(frag).trim().to_string();
        if !prompt.is_empty() {
            return (base.to_string(), Some(prompt));
        }
        return (base.to_string(), None);
    }
    (url.to_string(), None)
}

fn build_gemini_prompt_js(prompt: &str) -> String {
    let prompt_json = serde_json::to_string(prompt).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(function(text) {{
            let attempts = 0;
            function tryInsert() {{
                const el = document.querySelector('rich-textarea .ql-editor, div.ql-editor[contenteditable="true"], [contenteditable="true"][role="textbox"], textarea');
                if (el) {{
                    el.focus();
                    if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {{
                        el.value = text;
                        el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    }} else {{
                        try {{
                            document.execCommand('selectAll', false, null);
                            document.execCommand('insertText', false, text);
                        }} catch (_) {{
                            el.textContent = text;
                            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                        }}
                    }}
                    return;
                }}
                if (++attempts < 28) setTimeout(tryInsert, 250);
            }}
            tryInsert();
        }})({});"#,
        prompt_json
    )
}

fn navigate_tab(tab: &Tab, url: &str) {
    tab.allow_home_nav
        .store(is_trusted_home_origin(url), Ordering::SeqCst);
    if let Some(ref wv) = tab.webview {
        let _ = wv.load_url(url);
    }
}

#[cfg(windows)]
fn open_url_in_system_browser(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    if !is_safe_external_url(url) {
        return Err("Можно открыть во внешнем браузере только http(s) URL".into());
    }
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (rc as isize) > 32 {
        Ok(())
    } else {
        Err("Не удалось открыть ссылку в системном браузере".into())
    }
}

#[cfg(not(windows))]
fn open_url_in_system_browser(_url: &str) -> Result<(), String> {
    Err("Не поддерживается на этой платформе".into())
}

fn calc_rects(size: PhysicalSize<u32>, scale_factor: f64, dock_pinned: bool) -> (Rect, Rect) {
    let logical_h = TAB_STRIP_HEIGHT
        + NAV_BAR_HEIGHT
        + if dock_pinned { DOCK_STRIP_HEIGHT } else { 0.0 };
    let toolbar_px = (logical_h * scale_factor).round() as u32;
    let toolbar_h = toolbar_px.min(size.height);
    let content_h = size.height.saturating_sub(toolbar_h);

    let toolbar_rect = Rect {
        position: WryPos::new(0i32, 0i32).into(),
        size: WrySize::new(size.width, toolbar_h).into(),
    };
    let content_rect = Rect {
        position: WryPos::new(0i32, toolbar_h as i32).into(),
        size: WrySize::new(size.width, content_h).into(),
    };

    (toolbar_rect, content_rect)
}

fn eval_shell_call(webview: &WebView, fn_name: &str, arg_json: &str) {
    let script = format!("if (window.__shell) window.__shell.{}({});", fn_name, arg_json);
    let _ = webview.evaluate_script(&script);
}

fn eval_home_call(webview: &WebView, fn_name: &str, arg_json: &str) {
    let script = format!("if (window.__home) window.__home.{}({});", fn_name, arg_json);
    let _ = webview.evaluate_script(&script);
}

fn gen_id(prefix: &str) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{}-{}", prefix, ts)
}

fn restart_preserving_tabs(tabs: &[Tab], active_tab_id: u64, cfg: &mut AppConfig) {
    let regular: Vec<&Tab> = tabs.iter().filter(|t| !t.pinned).collect();
    let urls: Vec<String> = regular.iter().map(|t| t.url.clone()).collect();
    let active_idx = regular
        .iter()
        .position(|t| t.id == active_tab_id)
        .unwrap_or(0);
    cfg.restore_tabs = urls;
    cfg.restore_active_tab = active_idx;
    let _ = cfg.save();

    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("--restore-session").spawn();
    }
}

fn build_isolated_gemini_webview(
    url: &str,
    bounds: Rect,
    window: &Window,
    cfg: &AppConfig,
    proxy: &EventLoopProxy<UserEvent>,
    ctx_slot: &RefCell<Option<WebContext>>,
) -> wry::Result<WebView> {
    let profile_dir = AppConfig::ensure_gemini_profile_dir();
    let mut ctx = WebContext::new(Some(profile_dir));
    let gemini_args = cfg.gemini_browser_args();

    let mut builder = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url(url)
        .with_bounds(bounds)
        .with_visible(true)
        .with_initialization_script(CONTENT_BRIDGE_JS);

    #[cfg(windows)]
    {
        builder = builder
            .with_additional_browser_args(&gemini_args)
            .with_scroll_bar_style(ScrollBarStyle::FluentOverlay);
    }

    let p_ipc = proxy.clone();
    let p_load = proxy.clone();
    let p_title = proxy.clone();
    let p_newwin = proxy.clone();
    let strip_trackers = cfg.strip_tracking_params;

    let wv = builder
        .with_ipc_handler(move |req| {
            let origin = req.uri().to_string();
            let _ = p_ipc.send_event(UserEvent::TabIpc {
                tab_id: GEMINI_TAB_ID,
                origin,
                body: req.body().to_string(),
            });
        })
        .with_navigation_handler(|target_url| {
            let u = target_url.trim();
            if u == "about:blank" {
                return true;
            }
            if is_trusted_home_origin(u) {
                return false;
            }
            u.starts_with("http://") || u.starts_with("https://")
        })
        .with_permission_handler(|kind| match kind {
            PermissionKind::Microphone | PermissionKind::Camera | PermissionKind::Autoplay => {
                PermissionResponse::Default
            }
            _ => PermissionResponse::Deny,
        })
        .with_on_page_load_handler(move |ev, loaded_url| {
            let started = matches!(ev, PageLoadEvent::Started);
            let _ = p_load.send_event(UserEvent::TabPageLoad {
                tab_id: GEMINI_TAB_ID,
                started,
                url: loaded_url,
            });
        })
        .with_document_title_changed_handler(move |title| {
            let _ = p_title.send_event(UserEvent::TabTitleChanged {
                tab_id: GEMINI_TAB_ID,
                title,
            });
        })
        .with_new_window_req_handler(move |new_url, _features| {
            if is_gemini_allowed_host(&new_url) {
                NewWindowResponse::Allow
            } else {
                if is_safe_external_url(&new_url) {
                    let clean = if strip_trackers {
                        strip_tracking_query_params(&new_url)
                    } else {
                        new_url
                    };
                    let _ = p_newwin.send_event(UserEvent::OpenInNewTab {
                        url: clean,
                        activate: true,
                    });
                }
                NewWindowResponse::Deny
            }
        })
        .build_as_child(window)?;

    #[cfg(windows)]
    if cfg.low_memory_mode {
        let _ = wv.set_memory_usage_level(MemoryUsageLevel::Low);
    }

    *ctx_slot.borrow_mut() = Some(ctx);
    Ok(wv)
}

#[allow(clippy::too_many_arguments)]
fn build_tab_webview(
    tab_id: u64,
    url: &str,
    bounds: Rect,
    visible: bool,
    allow_home_nav: Arc<AtomicBool>,
    window: &Window,
    registry: &ModuleRegistry,
    cfg: &AppConfig,
    proxy: &EventLoopProxy<UserEvent>,
    icon_cache: &IconCache,
    web_context: Option<&mut WebContext>,
    browser_args: Option<&str>,
    #[cfg(windows)] env_source: Option<&WebView>,
) -> wry::Result<WebView> {
    let mut builder = if let Some(ctx) = web_context {
        WebViewBuilder::new_with_web_context(ctx)
    } else {
        WebViewBuilder::new()
    };

    allow_home_nav.store(is_trusted_home_origin(url), Ordering::SeqCst);

    let tab_icons = icon_cache.clone();
    builder = builder
        .with_custom_protocol("lemon".into(), move |_webview_id, request| {
            let path = request.uri().path();
            if path == "/icon.png" {
                Response::builder()
                    .header("Content-Type", "image/png")
                    .header("X-Content-Type-Options", "nosniff")
                    .header("X-Frame-Options", "DENY")
                    .body(Cow::Borrowed(ICON_64_PNG))
                    .unwrap()
            } else if let Some(rest) = path.strip_prefix("/app-icon/") {
                let id = rest.trim_end_matches(".png");
                if let Some(png) = tab_icons.get(id) {
                    Response::builder()
                        .header("Content-Type", "image/png")
                        .header("Cache-Control", "no-cache")
                        .header("X-Content-Type-Options", "nosniff")
                        .header("X-Frame-Options", "DENY")
                        .body(Cow::Owned(png))
                        .unwrap()
                } else {
                    Response::builder()
                        .status(404)
                        .header("Content-Type", "text/plain")
                        .header("X-Content-Type-Options", "nosniff")
                        .body(Cow::Borrowed(b"not found" as &[u8]))
                        .unwrap()
                }
            } else {
                Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("X-Frame-Options", "DENY")
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Referrer-Policy", "no-referrer")
                    .header(
                        "Content-Security-Policy",
                        "default-src 'self' http://lemon.localhost data:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' http://lemon.localhost data:; connect-src 'none'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'",
                    )
                    .body(Cow::Borrowed(HOME_HTML.as_bytes()))
                    .unwrap()
            }
        })
        .with_url(url)
        .with_bounds(bounds)
        .with_visible(visible)
        .with_initialization_script(CONTENT_BRIDGE_JS);

    for script in registry.build_content_init_scripts(cfg) {
        builder = builder.with_initialization_script(script);
    }

    #[cfg(windows)]
    {
        if let Some(src) = env_source {
            builder = builder.with_environment(src.environment());
        } else if let Some(args) = browser_args {
            builder = builder
                .with_additional_browser_args(args)
                .with_scroll_bar_style(ScrollBarStyle::FluentOverlay);
        }
    }

    let p_ipc = proxy.clone();
    let p_load = proxy.clone();
    let p_title = proxy.clone();
    let p_newwin = proxy.clone();
    let nav_allow_home = Arc::clone(&allow_home_nav);
    let strip_trackers = cfg.strip_tracking_params;

    let wv = builder
        .with_ipc_handler(move |req| {
            let origin = req.uri().to_string();
            let _ = p_ipc.send_event(UserEvent::TabIpc {
                tab_id,
                origin,
                body: req.body().to_string(),
            });
        })
        .with_navigation_handler(move |target_url| {
            let u = target_url.trim();
            if u == "about:blank" {
                return true;
            }
            if is_trusted_home_origin(u) {
                return nav_allow_home.load(Ordering::SeqCst);
            }
            u.starts_with("http://") || u.starts_with("https://")
        })
        .with_permission_handler(|kind| match kind {
            PermissionKind::Microphone | PermissionKind::Camera | PermissionKind::Autoplay => {
                PermissionResponse::Default
            }
            _ => PermissionResponse::Deny,
        })
        .with_on_page_load_handler(move |ev, loaded_url| {
            let started = matches!(ev, PageLoadEvent::Started);
            let _ = p_load.send_event(UserEvent::TabPageLoad {
                tab_id,
                started,
                url: loaded_url,
            });
        })
        .with_document_title_changed_handler(move |title| {
            let _ = p_title.send_event(UserEvent::TabTitleChanged { tab_id, title });
        })
        .with_new_window_req_handler(move |new_url, _features| {
            if is_safe_external_url(&new_url) {
                let clean = if strip_trackers {
                    strip_tracking_query_params(&new_url)
                } else {
                    new_url
                };
                let _ = p_newwin.send_event(UserEvent::OpenInNewTab {
                    url: clean,
                    activate: true,
                });
            }
            NewWindowResponse::Deny
        })
        .build_as_child(window)?;

    #[cfg(windows)]
    if !visible || cfg.low_memory_mode {
        let _ = wv.set_memory_usage_level(MemoryUsageLevel::Low);
    }

    Ok(wv)
}

fn main() -> wry::Result<()> {
    let cli = parse_cli();
    let mut cfg = AppConfig::load();
    if let Some(p) = cli.proxy_override {
        cfg.proxy_mode = p;
    }
    if let Some(lr) = cli.low_ram_override {
        cfg.low_memory_mode = lr;
    }

    // Start local Smart PAC server if Smart routing is active (kept alive for process lifetime).
    let _pac_server = if cfg.proxy_mode == ProxyMode::Smart {
        PacServer::start(&cfg.proxy_domains, &cfg.socks5_proxy, &cfg.http_proxy)
    } else {
        None
    };
    let pac_url = _pac_server.as_ref().map(|s| s.url.as_str());

    // Determine initial tab list
    let (initial_urls, initial_active_idx) = if let Some(cli_u) = cli.url {
        (vec![cli_u], 0usize)
    } else if cli.restore_session && !cfg.restore_tabs.is_empty() {
        let urls = cfg.restore_tabs.clone();
        let idx = cfg.restore_active_tab.min(urls.len().saturating_sub(1));
        cfg.restore_tabs.clear();
        cfg.restore_active_tab = 0;
        let _ = cfg.save();
        (urls, idx)
    } else {
        (vec![LEMON_HOME_URL.to_string()], 0usize)
    };

    let registry = ModuleRegistry::with_defaults();
    let icon_cache = IconCache::new();
    icon_cache.ensure_all(&cfg.system_apps);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_icon = Icon::from_rgba(ICON_48_RGBA.to_vec(), 48, 48).ok();

    let window = WindowBuilder::new()
        .with_title("Lemon Browser — Workstation")
        .with_window_icon(window_icon)
        .with_inner_size(LogicalSize::new(cfg.window_width, cfg.window_height))
        .build(&event_loop)
        .expect("Failed to create main window");

    let scale_factor = window.scale_factor();
    let inner_size = window.inner_size();
    let (toolbar_rect, content_rect) = calc_rects(inner_size, scale_factor, cfg.dock_pinned);

    // 1. Create the first tab to initialize the shared WebView2 environment.
    let profile_dir = AppConfig::ensure_profile_dir();
    let mut web_context = WebContext::new(Some(profile_dir));
    let browser_args = cfg.browser_args(pac_url);

    let mut next_tab_id: u64 = 1;
    let first_id = next_tab_id;
    next_tab_id += 1;
    let first_url = initial_urls[0].clone();
    let first_visible = initial_active_idx == 0;
    let first_allow_home = Arc::new(AtomicBool::new(is_trusted_home_origin(&first_url)));

    let first_wv = build_tab_webview(
        first_id,
        &first_url,
        content_rect,
        first_visible,
        Arc::clone(&first_allow_home),
        &window,
        &registry,
        &cfg,
        &proxy,
        &icon_cache,
        Some(&mut web_context),
        Some(&browser_args),
        #[cfg(windows)]
        None,
    )?;

    let mut tabs_vec = vec![Tab {
        id: first_id,
        url: first_url.clone(),
        title: if is_home_url(&first_url) {
            "Станция".into()
        } else {
            String::new()
        },
        loading: false,
        pinned: false,
        isolated_proxy: None,
        allow_home_nav: first_allow_home,
        webview: Some(first_wv),
    }];

    let mut active_id = first_id;

    // Create any remaining restored tabs sharing the SAME WebView2 environment.
    for (idx, u) in initial_urls.iter().enumerate().skip(1) {
        let tid = next_tab_id;
        next_tab_id += 1;
        let vis = idx == initial_active_idx;
        let tab_allow_home = Arc::new(AtomicBool::new(is_trusted_home_origin(u)));
        if let Ok(wv) = build_tab_webview(
            tid,
            u,
            content_rect,
            vis,
            Arc::clone(&tab_allow_home),
            &window,
            &registry,
            &cfg,
            &proxy,
            &icon_cache,
            None,
            None,
            #[cfg(windows)]
            tabs_vec[0].webview.as_ref(),
        ) {
            if vis {
                active_id = tid;
            }
            tabs_vec.push(Tab {
                id: tid,
                url: u.clone(),
                title: if is_home_url(u) {
                    "Станция".into()
                } else {
                    String::new()
                },
                loading: false,
                pinned: false,
                isolated_proxy: None,
                allow_home_nav: tab_allow_home,
                webview: Some(wv),
            });
        }
    }

    // 2. Build Shell Chrome WebView sharing the SAME WebView2 environment.
    let p_shell = proxy.clone();
    let shell_icons = icon_cache.clone();
    let mut shell_builder = WebViewBuilder::new()
        .with_custom_protocol("lemon".into(), move |_webview_id, request| {
            let path = request.uri().path();
            if let Some(rest) = path.strip_prefix("/app-icon/") {
                let id = rest.trim_end_matches(".png");
                if let Some(png) = shell_icons.get(id) {
                    return Response::builder()
                        .header("Content-Type", "image/png")
                        .header("Cache-Control", "no-cache")
                        .header("X-Content-Type-Options", "nosniff")
                        .header("X-Frame-Options", "DENY")
                        .body(Cow::Owned(png))
                        .unwrap();
                }
            }
            Response::builder()
                .header("Content-Type", "image/png")
                .header("X-Content-Type-Options", "nosniff")
                .header("X-Frame-Options", "DENY")
                .body(Cow::Borrowed(ICON_64_PNG))
                .unwrap()
        })
        .with_html(SHELL_HTML)
        .with_bounds(toolbar_rect)
        .with_navigation_handler(|url| url == "about:blank" || url.starts_with("data:"))
        .with_permission_handler(|_| PermissionResponse::Deny)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |req| {
            let _ = p_shell.send_event(UserEvent::ShellIpc(req.body().to_string()));
        });

    #[cfg(windows)]
    {
        if let Some(ref base_wv) = tabs_vec[0].webview {
            shell_builder = shell_builder
                .with_environment(base_wv.environment())
                .with_default_context_menus(false);
        }
    }

    let shell_webview = shell_builder.build_as_child(&window)?;

    // Insert the pinned isolated Gemini tab at the far left (lazy-loaded on first activation).
    tabs_vec.insert(
        0,
        Tab {
            id: GEMINI_TAB_ID,
            url: GEMINI_HOME_URL.to_string(),
            title: "Gemini".into(),
            loading: false,
            pinned: true,
            isolated_proxy: Some(cfg.gemini_proxy.clone()),
            allow_home_nav: Arc::new(AtomicBool::new(false)),
            webview: None,
        },
    );

    // 3. Background RAM/process telemetry thread.
    let p_metrics = proxy.clone();
    std::thread::spawn(move || loop {
        let snap = metrics::measure_process_tree();
        if p_metrics.send_event(UserEvent::MetricsUpdated(snap)).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    });

    // 4. Background local xray proxy TCP health monitor.
    let shared_proxy_addrs = Arc::new(Mutex::new((
        cfg.socks5_proxy.clone(),
        cfg.http_proxy.clone(),
        cfg.gemini_proxy.clone(),
    )));
    let probe_addrs = Arc::clone(&shared_proxy_addrs);
    let p_health = proxy.clone();
    std::thread::spawn(move || loop {
        let (s5, ht, gm) = {
            let guard = probe_addrs.lock().unwrap();
            (guard.0.clone(), guard.1.clone(), guard.2.clone())
        };
        let health = proxy_check::probe_proxies(&s5, &ht, &gm);
        if p_health.send_event(UserEvent::ProxyHealthUpdated(health)).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_secs(6));
    });

    // 5. Background Happ + desktop apps & scripts live process/port monitor.
    let shared_sys_apps = Arc::new(Mutex::new(cfg.system_apps.clone()));
    let initial_sys_status = launcher::probe_system(&cfg.system_apps, &icon_cache);
    {
        let probe_apps = Arc::clone(&shared_sys_apps);
        let probe_icons = icon_cache.clone();
        let p_sys = proxy.clone();
        std::thread::spawn(move || loop {
            let apps_copy = {
                let guard = probe_apps.lock().unwrap();
                guard.clone()
            };
            let snap = launcher::probe_system(&apps_copy, &probe_icons);
            if p_sys.send_event(UserEvent::SystemStatusUpdated(snap)).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        });
    }

    // Optional automated benchmark hook (`--dump-metrics <path> <secs>`).
    if let Some(dump_path) = cli.dump_metrics_path {
        let p_dump = proxy.clone();
        let delay = cli.dump_metrics_delay_secs;
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(delay));
            let _ = p_dump.send_event(UserEvent::DumpMetricsAndExit(dump_path));
        });
    }

    let initial_health = ProxyHealth {
        socks5_online: false,
        http_online: false,
        gemini_online: false,
        socks5_addr: cfg.socks5_proxy.clone(),
        http_addr: cfg.http_proxy.clone(),
        gemini_addr: cfg.gemini_proxy.clone(),
    };

    let state_cfg = Rc::new(RefCell::new(cfg));
    let tabs = Rc::new(RefCell::new(tabs_vec));
    let active_tab_id = Rc::new(RefCell::new(active_id));
    let last_non_gemini_tab_id = Rc::new(RefCell::new(Some(active_id)));
    let gemini_web_context: Rc<RefCell<Option<WebContext>>> = Rc::new(RefCell::new(None));
    let next_id_cell = Rc::new(RefCell::new(next_tab_id));
    let latest_health = Rc::new(RefCell::new(initial_health));
    let latest_sys_status = Rc::new(RefCell::new(initial_sys_status));
    let last_content_new_tab = Rc::new(RefCell::new(Instant::now() - Duration::from_secs(5)));

    fn make_tab_dtos(tabs_ref: &[Tab], cfg_ref: &AppConfig) -> Vec<TabDto> {
        tabs_ref
            .iter()
            .map(|t| TabDto {
                id: t.id,
                url: t.url.clone(),
                title: t.title.clone(),
                loading: t.loading,
                proxied: t.isolated_proxy.is_some() || cfg_ref.is_url_proxied(&t.url),
                pinned: t.pinned,
                isolated_proxy: t.isolated_proxy.clone(),
                loaded: t.webview.is_some(),
            })
            .collect()
    }

    fn sync_shell_tabs(tabs_ref: &[Tab], act_id: u64, cfg_ref: &AppConfig, shell_wv: &WebView) {
        let act = tabs_ref.iter().find(|t| t.id == act_id);
        let active_url = act.map(|t| t.url.as_str()).unwrap_or("");
        let active_isolated_proxy = act.and_then(|t| t.isolated_proxy.as_deref());
        let active_pinned = act.map(|t| t.pinned).unwrap_or(false);
        let active_proxied = active_isolated_proxy.is_some() || cfg_ref.is_url_proxied(active_url);
        let payload = serde_json::json!({
            "tabs": make_tab_dtos(tabs_ref, cfg_ref),
            "active_tab_id": act_id,
            "active_url": active_url,
            "active_proxied": active_proxied,
            "active_pinned": active_pinned,
            "active_isolated_proxy": active_isolated_proxy,
        });
        if let Ok(json) = serde_json::to_string(&payload) {
            eval_shell_call(shell_wv, "updateTabs", &json);
        }
        if let Some(t) = act {
            eval_shell_call(
                shell_wv,
                "setLoading",
                if t.loading { "true" } else { "false" },
            );
        }
    }

    fn sync_shell_dock(cfg_ref: &AppConfig, shell_wv: &WebView) {
        let data = serde_json::json!({
            "proxy_mode": cfg_ref.proxy_mode.as_str(),
            "gemini_proxy": cfg_ref.gemini_proxy,
            "dock_pinned": cfg_ref.dock_pinned,
            "dock_apps": cfg_ref.dock_apps,
            "quick_links": cfg_ref.quick_links,
            "history": cfg_ref.history,
            "system_apps": cfg_ref.system_apps,
            "launch_macros": cfg_ref.launch_macros,
        });
        if let Ok(json) = serde_json::to_string(&data) {
            eval_shell_call(shell_wv, "updateDock", &json);
        }
    }

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        let push_home_state_to_tab = |tab: &Tab,
                                      cfg_ref: &AppConfig,
                                      health_ref: &ProxyHealth,
                                      reg: &ModuleRegistry| {
            if !is_home_url(&tab.url) {
                return;
            }
            let Some(ref wv) = tab.webview else {
                return;
            };
            let sys_ref = latest_sys_status.borrow();
            let payload = HomeStatePayload {
                proxy_mode: cfg_ref.proxy_mode.as_str(),
                socks5_proxy: &cfg_ref.socks5_proxy,
                http_proxy: &cfg_ref.http_proxy,
                gemini_proxy: &cfg_ref.gemini_proxy,
                proxy_bypass: &cfg_ref.proxy_bypass,
                proxy_domains: &cfg_ref.proxy_domains,
                search_engine: &cfg_ref.search_engine,
                dock_pinned: cfg_ref.dock_pinned,
                webrtc_protect: cfg_ref.webrtc_protect,
                smartscreen_enabled: cfg_ref.smartscreen_enabled,
                https_upgrades: cfg_ref.https_upgrades,
                strip_tracking_params: cfg_ref.strip_tracking_params,
                yt_clean: cfg_ref.is_module_enabled("youtube_clean", true),
                theme_name: modules::theme::normalize_theme_name(&cfg_ref.theme).to_string(),
                theme_css: reg.shell_theme_css(cfg_ref),
                dock_apps: &cfg_ref.dock_apps,
                quick_links: &cfg_ref.quick_links,
                history: &cfg_ref.history,
                proxy_health: health_ref,
                system_apps: &cfg_ref.system_apps,
                launch_macros: &cfg_ref.launch_macros,
                system_status: &sys_ref,
            };
            if let Ok(json) = serde_json::to_string(&payload) {
                eval_home_call(wv, "setState", &json);
            }
        };

        let push_home_state_all = |tabs_ref: &[Tab],
                                   cfg_ref: &AppConfig,
                                   health_ref: &ProxyHealth,
                                   reg: &ModuleRegistry| {
            for t in tabs_ref {
                push_home_state_to_tab(t, cfg_ref, health_ref, reg);
            }
        };

        let activate_tab = |target_id: u64,
                            tabs_list: &mut [Tab],
                            act_cell: &RefCell<u64>,
                            cfg_ref: &AppConfig,
                            win: &Window,
                            shell_wv: &WebView| {
            if !tabs_list.iter().any(|t| t.id == target_id) {
                return;
            }
            if target_id != GEMINI_TAB_ID {
                *last_non_gemini_tab_id.borrow_mut() = Some(target_id);
            }
            *act_cell.borrow_mut() = target_id;
            let (_, ct_rect) = calc_rects(win.inner_size(), win.scale_factor(), cfg_ref.dock_pinned);

            // Lazily spin up the isolated Gemini WebView2 (:20808) on first activation.
            if target_id == GEMINI_TAB_ID {
                if let Some(gtab) = tabs_list.iter_mut().find(|t| t.id == GEMINI_TAB_ID) {
                    if gtab.webview.is_none() {
                        let start_url = if gtab.url.trim().is_empty() {
                            GEMINI_HOME_URL.to_string()
                        } else {
                            gtab.url.clone()
                        };
                        if let Ok(wv) = build_isolated_gemini_webview(
                            &start_url,
                            ct_rect,
                            win,
                            cfg_ref,
                            &proxy,
                            &gemini_web_context,
                        ) {
                            gtab.loading = true;
                            gtab.webview = Some(wv);
                        }
                    }
                }
            }

            for t in tabs_list.iter() {
                let is_active = t.id == target_id;
                if is_active {
                    if let Some(ref wv) = t.webview {
                        let _ = wv.set_bounds(ct_rect);
                        let _ = wv.set_visible(true);
                        #[cfg(windows)]
                        {
                            let lvl = if cfg_ref.low_memory_mode {
                                MemoryUsageLevel::Low
                            } else {
                                MemoryUsageLevel::Normal
                            };
                            let _ = wv.set_memory_usage_level(lvl);
                        }
                        let _ = wv.focus();
                    }
                    let title = if t.title.trim().is_empty() {
                        "Lemon Browser".to_string()
                    } else {
                        format!("{} — Lemon Browser", t.title)
                    };
                    win.set_title(&title);
                } else if let Some(ref wv) = t.webview {
                    let _ = wv.set_visible(false);
                    #[cfg(windows)]
                    let _ = wv.set_memory_usage_level(MemoryUsageLevel::Low);
                }
            }
            sync_shell_tabs(tabs_list, target_id, cfg_ref, shell_wv);
        };

        let open_gemini_tab = |target_url: Option<&str>,
                               prompt: Option<&str>,
                               tabs_cell: &RefCell<Vec<Tab>>,
                               act_cell: &RefCell<u64>,
                               cfg_ref: &AppConfig,
                               win: &Window,
                               shell_wv: &WebView| {
            let mut list = tabs_cell.borrow_mut();
            let was_loaded = list
                .iter()
                .find(|t| t.id == GEMINI_TAB_ID)
                .map(|t| t.webview.is_some())
                .unwrap_or(false);

            if let Some(u) = target_url {
                if !was_loaded && is_gemini_url(u) && !u.eq_ignore_ascii_case("lemon://gemini") {
                    if let Some(gtab) = list.iter_mut().find(|t| t.id == GEMINI_TAB_ID) {
                        gtab.url = u.to_string();
                    }
                }
            }

            activate_tab(GEMINI_TAB_ID, &mut list, act_cell, cfg_ref, win, shell_wv);

            if let Some(gtab) = list.iter().find(|t| t.id == GEMINI_TAB_ID) {
                if let Some(ref wv) = gtab.webview {
                    if was_loaded {
                        let cur = wv.url().unwrap_or_else(|_| gtab.url.clone());
                        let is_err = cur.is_empty()
                            || cur == "about:blank"
                            || cur.starts_with("chrome-error://");
                        if is_err {
                            let dest = target_url
                                .filter(|u| is_gemini_url(u) && !u.eq_ignore_ascii_case("lemon://gemini"))
                                .unwrap_or(GEMINI_HOME_URL);
                            let _ = wv.load_url(dest);
                        } else if let Some(u) = target_url {
                            if is_gemini_url(u)
                                && !u.eq_ignore_ascii_case("lemon://gemini")
                                && u != GEMINI_HOME_URL
                                && u != cur
                            {
                                let _ = wv.load_url(u);
                            }
                        }
                    }
                    if let Some(p_text) = prompt {
                        if !p_text.trim().is_empty() {
                            let _ = wv.evaluate_script(&build_gemini_prompt_js(p_text));
                        }
                    }
                }
            }
        };

        let toggle_gemini_tab = |tabs_cell: &RefCell<Vec<Tab>>,
                                 act_cell: &RefCell<u64>,
                                 cfg_ref: &AppConfig,
                                 win: &Window,
                                 shell_wv: &WebView| {
            let cur = *act_cell.borrow();
            if cur == GEMINI_TAB_ID {
                let mut list = tabs_cell.borrow_mut();
                let back_id = last_non_gemini_tab_id
                    .borrow()
                    .filter(|&id| list.iter().any(|t| t.id == id && !t.pinned))
                    .or_else(|| list.iter().find(|t| !t.pinned).map(|t| t.id));
                if let Some(id) = back_id {
                    activate_tab(id, &mut list, act_cell, cfg_ref, win, shell_wv);
                }
            } else {
                open_gemini_tab(None, None, tabs_cell, act_cell, cfg_ref, win, shell_wv);
            }
        };

        let open_new_tab = |url: String,
                            activate: bool,
                            tabs_cell: &RefCell<Vec<Tab>>,
                            act_cell: &RefCell<u64>,
                            next_cell: &RefCell<u64>,
                            cfg_ref: &AppConfig,
                            win: &Window,
                            reg: &ModuleRegistry,
                            prx: &EventLoopProxy<UserEvent>,
                            shell_wv: &WebView| {
            let (clean_url, prompt) = split_gemini_prompt(&url);
            if is_gemini_url(&clean_url) {
                open_gemini_tab(
                    Some(&clean_url),
                    prompt.as_deref(),
                    tabs_cell,
                    act_cell,
                    cfg_ref,
                    win,
                    shell_wv,
                );
                return;
            }
            if tabs_cell.borrow().len() >= MAX_OPEN_TABS {
                return;
            }
            let tid = {
                let mut n = next_cell.borrow_mut();
                let id = *n;
                *n += 1;
                id
            };
            let (_, ct_rect) = calc_rects(win.inner_size(), win.scale_factor(), cfg_ref.dock_pinned);
            let tab_allow_home = Arc::new(AtomicBool::new(is_trusted_home_origin(&url)));
            if let Ok(wv) = build_tab_webview(
                tid,
                &url,
                ct_rect,
                activate,
                Arc::clone(&tab_allow_home),
                win,
                reg,
                cfg_ref,
                prx,
                &icon_cache,
                None,
                None,
                #[cfg(windows)]
                Some(shell_wv),
            ) {
                let mut list = tabs_cell.borrow_mut();
                list.push(Tab {
                    id: tid,
                    url: url.clone(),
                    title: if is_home_url(&url) {
                        "Станция".into()
                    } else {
                        String::new()
                    },
                    loading: !is_home_url(&url),
                    pinned: false,
                    isolated_proxy: None,
                    allow_home_nav: tab_allow_home,
                    webview: Some(wv),
                });
                if activate {
                    activate_tab(tid, &mut list, act_cell, cfg_ref, win, shell_wv);
                } else {
                    let cur = *act_cell.borrow();
                    sync_shell_tabs(&list, cur, cfg_ref, shell_wv);
                }
            }
        };

        let close_tab = |target_id: u64,
                         tabs_cell: &RefCell<Vec<Tab>>,
                         act_cell: &RefCell<u64>,
                         cfg_ref: &AppConfig,
                         win: &Window,
                         shell_wv: &WebView| {
            let mut list = tabs_cell.borrow_mut();
            let Some(pos) = list.iter().position(|t| t.id == target_id) else {
                return;
            };
            // Pinned tabs (e.g. isolated Gemini) cannot be closed; switch back to previous regular tab.
            if list[pos].pinned {
                if *act_cell.borrow() == target_id {
                    let back_id = last_non_gemini_tab_id
                        .borrow()
                        .filter(|&id| list.iter().any(|t| t.id == id && !t.pinned))
                        .or_else(|| list.iter().find(|t| !t.pinned).map(|t| t.id));
                    if let Some(id) = back_id {
                        activate_tab(id, &mut list, act_cell, cfg_ref, win, shell_wv);
                    }
                }
                return;
            }
            let regular_count = list.iter().filter(|t| !t.pinned).count();
            if regular_count <= 1 {
                if let Some(only) = list.iter_mut().find(|t| !t.pinned) {
                    only.url = LEMON_HOME_URL.to_string();
                    only.title = "Станция".into();
                    navigate_tab(only, LEMON_HOME_URL);
                }
                let cur = *act_cell.borrow();
                sync_shell_tabs(&list, cur, cfg_ref, shell_wv);
                return;
            }
            let was_active = *act_cell.borrow() == target_id;
            list.remove(pos);
            if was_active {
                let next_id = list
                    .get(pos)
                    .filter(|t| !t.pinned)
                    .or_else(|| list.iter().rev().find(|t| !t.pinned))
                    .map(|t| t.id)
                    .unwrap_or(list[0].id);
                activate_tab(next_id, &mut list, act_cell, cfg_ref, win, shell_wv);
            } else {
                let cur = *act_cell.borrow();
                sync_shell_tabs(&list, cur, cfg_ref, shell_wv);
            }
        };

        let cycle_tab = |reverse: bool,
                         tabs_cell: &RefCell<Vec<Tab>>,
                         act_cell: &RefCell<u64>,
                         cfg_ref: &AppConfig,
                         win: &Window,
                         shell_wv: &WebView| {
            let mut list = tabs_cell.borrow_mut();
            if list.len() <= 1 {
                return;
            }
            let cur = *act_cell.borrow();
            let pos = list.iter().position(|t| t.id == cur).unwrap_or(0);
            let next_pos = if reverse {
                if pos == 0 { list.len() - 1 } else { pos - 1 }
            } else {
                (pos + 1) % list.len()
            };
            let next_id = list[next_pos].id;
            activate_tab(next_id, &mut list, act_cell, cfg_ref, win, shell_wv);
        };

        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    let mut c = state_cfg.borrow_mut();
                    let list = tabs.borrow();
                    if let Some(act) = list.iter().find(|t| t.id == *active_tab_id.borrow()) {
                        c.last_url = Some(act.url.clone());
                    }
                    let _ = c.save();
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::Resized(new_size) => {
                    let sf = window.scale_factor();
                    let pinned = state_cfg.borrow().dock_pinned;
                    let (tb_rect, ct_rect) = calc_rects(new_size, sf, pinned);
                    let _ = shell_webview.set_bounds(tb_rect);
                    let list = tabs.borrow();
                    let act = *active_tab_id.borrow();
                    if let Some(t) = list.iter().find(|t| t.id == act) {
                        if let Some(ref wv) = t.webview {
                            let _ = wv.set_bounds(ct_rect);
                        }
                    }
                }
                WindowEvent::ScaleFactorChanged {
                    scale_factor,
                    new_inner_size,
                } => {
                    let pinned = state_cfg.borrow().dock_pinned;
                    let (tb_rect, ct_rect) = calc_rects(*new_inner_size, scale_factor, pinned);
                    let _ = shell_webview.set_bounds(tb_rect);
                    let list = tabs.borrow();
                    let act = *active_tab_id.borrow();
                    if let Some(t) = list.iter().find(|t| t.id == act) {
                        if let Some(ref wv) = t.webview {
                            let _ = wv.set_bounds(ct_rect);
                        }
                    }
                }
                #[cfg(windows)]
                WindowEvent::Focused(focused) => {
                    let low_forced = state_cfg.borrow().low_memory_mode;
                    let list = tabs.borrow();
                    let act = *active_tab_id.borrow();
                    for t in list.iter() {
                        if let Some(ref wv) = t.webview {
                            let level = if low_forced || !focused || t.id != act {
                                MemoryUsageLevel::Low
                            } else {
                                MemoryUsageLevel::Normal
                            };
                            let _ = wv.set_memory_usage_level(level);
                        }
                    }
                }
                _ => {}
            },

            Event::UserEvent(user_event) => match user_event {
                UserEvent::TabPageLoad { tab_id, started, url } => {
                    let mut list = tabs.borrow_mut();
                    if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                        t.url = url.clone();
                        t.loading = started;
                        if is_home_url(&url) {
                            t.title = "Станция".into();
                        } else if !started {
                            t.allow_home_nav.store(false, Ordering::SeqCst);
                        }
                        if !started {
                            let mut c = state_cfg.borrow_mut();
                            c.record_history(&url, &t.title);
                            let _ = c.save();
                            sync_shell_dock(&c, &shell_webview);
                        }
                    }
                    let act = *active_tab_id.borrow();
                    sync_shell_tabs(&list, act, &state_cfg.borrow(), &shell_webview);
                }

                UserEvent::TabTitleChanged { tab_id, title } => {
                    let mut list = tabs.borrow_mut();
                    let mut should_update_win = false;
                    let mut recorded = false;
                    if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                        t.title = if is_home_url(&t.url) {
                            "Станция".into()
                        } else if t.id == GEMINI_TAB_ID && title.trim().is_empty() {
                            "Gemini".into()
                        } else {
                            title.clone()
                        };
                        if tab_id == *active_tab_id.borrow() {
                            should_update_win = true;
                        }
                        if !is_home_url(&t.url) && !t.pinned && !title.trim().is_empty() {
                            let mut c = state_cfg.borrow_mut();
                            c.record_history(&t.url, &title);
                            let _ = c.save();
                            recorded = true;
                        }
                    }
                    if should_update_win {
                        if title.trim().is_empty() {
                            window.set_title("Lemon Browser");
                        } else {
                            window.set_title(&format!("{} — Lemon Browser", title));
                        }
                    }
                    let act = *active_tab_id.borrow();
                    sync_shell_tabs(&list, act, &state_cfg.borrow(), &shell_webview);
                    if recorded {
                        sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                    }
                }

                UserEvent::OpenInNewTab { url, activate } => {
                    open_new_tab(
                        url,
                        activate,
                        &tabs,
                        &active_tab_id,
                        &next_id_cell,
                        &state_cfg.borrow(),
                        &window,
                        &registry,
                        &proxy,
                        &shell_webview,
                    );
                }

                UserEvent::MetricsUpdated(snap) => {
                    if let Ok(json) = serde_json::to_string(&snap) {
                        eval_shell_call(&shell_webview, "setMetrics", &json);
                    }
                }

                UserEvent::ProxyHealthUpdated(health) => {
                    *latest_health.borrow_mut() = health.clone();
                    if let Ok(json) = serde_json::to_string(&health) {
                        eval_shell_call(&shell_webview, "setProxyHealth", &json);
                        for t in tabs.borrow().iter() {
                            if is_home_url(&t.url) {
                                if let Some(ref wv) = t.webview {
                                    eval_home_call(wv, "setProxyHealth", &json);
                                }
                            }
                        }
                    }
                }

                UserEvent::SystemStatusUpdated(sys_snap) => {
                    *latest_sys_status.borrow_mut() = sys_snap.clone();
                    if let Ok(json) = serde_json::to_string(&sys_snap) {
                        eval_shell_call(&shell_webview, "setSystemStatus", &json);
                        for t in tabs.borrow().iter() {
                            if is_home_url(&t.url) {
                                if let Some(ref wv) = t.webview {
                                    eval_home_call(wv, "setSystemStatus", &json);
                                }
                            }
                        }
                    }
                }

                UserEvent::LaunchNotice { text, ok } => {
                    let payload = serde_json::json!({ "text": text, "ok": ok });
                    if let Ok(json) = serde_json::to_string(&payload) {
                        eval_shell_call(&shell_webview, "showNotice", &json);
                        for t in tabs.borrow().iter() {
                            if is_home_url(&t.url) {
                                if let Some(ref wv) = t.webview {
                                    eval_home_call(wv, "showNotice", &json);
                                }
                            }
                        }
                    }
                }

                UserEvent::DumpMetricsAndExit(path) => {
                    let snap = metrics::measure_process_tree();
                    let list = tabs.borrow();
                    let act = *active_tab_id.borrow();
                    let active_url = list
                        .iter()
                        .find(|t| t.id == act)
                        .map(|t| t.url.clone())
                        .unwrap_or_default();
                    let report = serde_json::json!({
                        "url": active_url,
                        "tab_count": list.len(),
                        "proxy_mode": state_cfg.borrow().proxy_mode.as_str(),
                        "low_memory_mode": state_cfg.borrow().low_memory_mode,
                        "dock_pinned": state_cfg.borrow().dock_pinned,
                        "working_set_mb": snap.working_set_mb,
                        "private_mb": snap.private_mb,
                        "process_count": snap.process_count,
                    });
                    if let Some(parent) = std::path::Path::new(&path).parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(
                        &path,
                        serde_json::to_string_pretty(&report).unwrap_or_default(),
                    );
                    *control_flow = ControlFlow::Exit;
                }

                UserEvent::TabIpc {
                    tab_id,
                    origin,
                    body,
                } => {
                    let Ok(val) = serde_json::from_str::<Value>(&body) else {
                        return;
                    };
                    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");

                    // Privileged Workstation commands are strictly restricted to the trusted
                    // local `lemon.localhost` origin verified by WebView2's `args.Source()`.
                    if msg_type.starts_with("home:") && !is_trusted_home_origin(&origin) {
                        return;
                    }

                    match msg_type {
                        "content:url" => {
                            let mut list = tabs.borrow_mut();
                            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                                // Never trust JS-supplied URLs; read the authoritative URL from WebView2.
                                if let Some(ref wv) = t.webview {
                                    if let Ok(real_url) = wv.url() {
                                        if !real_url.is_empty() {
                                            t.url = real_url;
                                        }
                                    }
                                }
                            }
                            let act = *active_tab_id.borrow();
                            sync_shell_tabs(&list, act, &state_cfg.borrow(), &shell_webview);
                        }

                        "content:toggle_gemini" => {
                            if tab_id != *active_tab_id.borrow() {
                                return;
                            }
                            toggle_gemini_tab(
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        "content:focus_omnibox" => {
                            if tab_id != *active_tab_id.borrow() {
                                return;
                            }
                            let _ = shell_webview.focus();
                            eval_shell_call(&shell_webview, "focusOmnibox", "");
                        }

                        "content:new_tab" => {
                            if tab_id != *active_tab_id.borrow() {
                                return;
                            }
                            let now = Instant::now();
                            if now.duration_since(*last_content_new_tab.borrow())
                                < Duration::from_millis(400)
                            {
                                return;
                            }
                            *last_content_new_tab.borrow_mut() = now;
                            open_new_tab(
                                LEMON_HOME_URL.to_string(),
                                true,
                                &tabs,
                                &active_tab_id,
                                &next_id_cell,
                                &state_cfg.borrow(),
                                &window,
                                &registry,
                                &proxy,
                                &shell_webview,
                            );
                            let _ = shell_webview.focus();
                            eval_shell_call(&shell_webview, "focusOmnibox", "");
                        }

                        "content:close_tab" => {
                            if tab_id != *active_tab_id.borrow() {
                                return;
                            }
                            let cur = *active_tab_id.borrow();
                            close_tab(
                                cur,
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        "content:cycle_tab" => {
                            if tab_id != *active_tab_id.borrow() {
                                return;
                            }
                            let rev = val.get("reverse").and_then(|v| v.as_bool()).unwrap_or(false);
                            cycle_tab(
                                rev,
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        // Workstation / Start Desktop IPC
                        "home:ready" => {
                            let list = tabs.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == tab_id) {
                                push_home_state_to_tab(
                                    t,
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        "home:go" => {
                            if let Some(input) = val.get("input").and_then(|v| v.as_str()) {
                                let target = registry.resolve_omnibox(input, &state_cfg.borrow());
                                let (clean_url, prompt) = split_gemini_prompt(&target);
                                if is_gemini_url(&clean_url) {
                                    open_gemini_tab(
                                        Some(&clean_url),
                                        prompt.as_deref(),
                                        &tabs,
                                        &active_tab_id,
                                        &state_cfg.borrow(),
                                        &window,
                                        &shell_webview,
                                    );
                                } else {
                                    let list = tabs.borrow();
                                    if let Some(t) = list.iter().find(|t| t.id == tab_id) {
                                        navigate_tab(t, &target);
                                    }
                                }
                            }
                        }

                        "home:open_app" => {
                            let app_id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            if app_id == "gemini" {
                                open_gemini_tab(
                                    None,
                                    None,
                                    &tabs,
                                    &active_tab_id,
                                    &state_cfg.borrow(),
                                    &window,
                                    &shell_webview,
                                );
                                return;
                            }
                            if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                                if !u.trim().is_empty() {
                                    let target = registry.resolve_omnibox(u, &state_cfg.borrow());
                                    let (clean_url, prompt) = split_gemini_prompt(&target);
                                    if is_gemini_url(&clean_url) {
                                        open_gemini_tab(
                                            Some(&clean_url),
                                            prompt.as_deref(),
                                            &tabs,
                                            &active_tab_id,
                                            &state_cfg.borrow(),
                                            &window,
                                            &shell_webview,
                                        );
                                        return;
                                    }
                                    let in_new = val
                                        .get("new_tab")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    if in_new {
                                        open_new_tab(
                                            target,
                                            true,
                                            &tabs,
                                            &active_tab_id,
                                            &next_id_cell,
                                            &state_cfg.borrow(),
                                            &window,
                                            &registry,
                                            &proxy,
                                            &shell_webview,
                                        );
                                    } else {
                                        let list = tabs.borrow();
                                        if let Some(t) = list.iter().find(|t| t.id == tab_id) {
                                            navigate_tab(t, &target);
                                        }
                                    }
                                }
                            }
                        }

                        "home:probe_proxy" => {
                            let (s5, ht, gm) = {
                                let c = state_cfg.borrow();
                                (
                                    c.socks5_proxy.clone(),
                                    c.http_proxy.clone(),
                                    c.gemini_proxy.clone(),
                                )
                            };
                            let p = proxy.clone();
                            std::thread::spawn(move || {
                                let health = proxy_check::probe_proxies(&s5, &ht, &gm);
                                let _ = p.send_event(UserEvent::ProxyHealthUpdated(health));
                            });
                        }

                        "home:save_proxy" => {
                            let new_mode = val
                                .get("proxy_mode")
                                .and_then(|v| v.as_str())
                                .map(ProxyMode::from_str)
                                .unwrap_or(ProxyMode::Smart);
                            let new_s5 = val
                                .get("socks5_proxy")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let new_ht = val
                                .get("http_proxy")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let new_gm = val
                                .get("gemini_proxy")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let new_se = val
                                .get("search_engine")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let new_domains: Option<Vec<String>> = val
                                .get("proxy_domains")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                                        .filter(|s| !s.is_empty())
                                        .collect()
                                });

                            let new_webrtc = val.get("webrtc_protect").and_then(|v| v.as_bool());
                            let new_smartscreen =
                                val.get("smartscreen_enabled").and_then(|v| v.as_bool());
                            let new_https_up = val.get("https_upgrades").and_then(|v| v.as_bool());
                            let new_strip_track =
                                val.get("strip_tracking_params").and_then(|v| v.as_bool());

                            let proxy_changed = {
                                let mut c = state_cfg.borrow_mut();
                                let old_mode = c.proxy_mode.clone();
                                let old_s5 = c.socks5_proxy.clone();
                                let old_ht = c.http_proxy.clone();
                                let old_gm = c.gemini_proxy.clone();
                                let old_domains = c.proxy_domains.clone();
                                let old_webrtc = c.webrtc_protect;
                                let old_smartscreen = c.smartscreen_enabled;
                                let old_https_up = c.https_upgrades;

                                c.proxy_mode = new_mode;
                                if !new_s5.is_empty() {
                                    c.socks5_proxy = new_s5;
                                }
                                if !new_ht.is_empty() {
                                    c.http_proxy = new_ht;
                                }
                                if !new_gm.is_empty() {
                                    c.gemini_proxy = new_gm;
                                }
                                if !new_se.is_empty() {
                                    c.search_engine = new_se;
                                }
                                if let Some(d) = new_domains {
                                    c.proxy_domains = d;
                                }
                                if let Some(v) = new_webrtc {
                                    c.webrtc_protect = v;
                                }
                                if let Some(v) = new_smartscreen {
                                    c.smartscreen_enabled = v;
                                }
                                if let Some(v) = new_https_up {
                                    c.https_upgrades = v;
                                }
                                if let Some(v) = new_strip_track {
                                    c.strip_tracking_params = v;
                                }
                                if let Ok(mut guard) = shared_proxy_addrs.lock() {
                                    guard.0 = c.socks5_proxy.clone();
                                    guard.1 = c.http_proxy.clone();
                                    guard.2 = c.gemini_proxy.clone();
                                }
                                let _ = c.save();
                                c.proxy_mode != old_mode
                                    || c.socks5_proxy != old_s5
                                    || c.http_proxy != old_ht
                                    || c.gemini_proxy != old_gm
                                    || c.proxy_domains != old_domains
                                    || c.webrtc_protect != old_webrtc
                                    || c.smartscreen_enabled != old_smartscreen
                                    || c.https_upgrades != old_https_up
                            };

                            if proxy_changed {
                                let list = tabs.borrow();
                                let act = *active_tab_id.borrow();
                                let mut c = state_cfg.borrow_mut();
                                restart_preserving_tabs(&list, act, &mut c);
                                *control_flow = ControlFlow::Exit;
                            } else {
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            }
                        }

                        "home:clear_history" => {
                            {
                                let mut c = state_cfg.borrow_mut();
                                c.history.clear();
                                let _ = c.save();
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &tabs.borrow(),
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "home:toggle_dock_pin" => {
                            let pinned = val
                                .get("pinned")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true);
                            {
                                let mut c = state_cfg.borrow_mut();
                                c.dock_pinned = pinned;
                                let _ = c.save();
                            }
                            let (tb_rect, ct_rect) =
                                calc_rects(window.inner_size(), window.scale_factor(), pinned);
                            let _ = shell_webview.set_bounds(tb_rect);
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                if let Some(ref wv) = t.webview {
                                    let _ = wv.set_bounds(ct_rect);
                                }
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &list,
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "home:save_app" => {
                            let id_raw = val.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                            let name = val
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if name.is_empty() {
                                return;
                            }
                            let icon = val
                                .get("icon")
                                .and_then(|v| v.as_str())
                                .unwrap_or("🍋")
                                .trim()
                                .to_string();
                            let url = val
                                .get("url")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let use_proxy = val
                                .get("use_proxy")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let pinned_dock = val
                                .get("pinned_dock")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true);

                            {
                                let mut c = state_cfg.borrow_mut();
                                if !id_raw.is_empty() {
                                    if let Some(existing) =
                                        c.dock_apps.iter_mut().find(|a| a.id == id_raw)
                                    {
                                        existing.name = name;
                                        existing.icon = icon;
                                        existing.url = url;
                                        existing.use_proxy = use_proxy;
                                        existing.pinned_dock = pinned_dock;
                                    }
                                } else {
                                    c.dock_apps.push(DockApp {
                                        id: gen_id("app"),
                                        name,
                                        icon,
                                        url,
                                        use_proxy,
                                        pinned_dock,
                                        category: if use_proxy {
                                            "media".into()
                                        } else {
                                            "workspace".into()
                                        },
                                        kind: "url".into(),
                                        accent: None,
                                        proxy_profile: None,
                                    });
                                }
                                let _ = c.save();
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &tabs.borrow(),
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "home:delete_app" => {
                            if let Some(id) = val.get("id").and_then(|v| v.as_str()) {
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    c.dock_apps.retain(|a| a.id != id);
                                    let _ = c.save();
                                }
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        "home:add_link" => {
                            let title = val
                                .get("title")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let url = val
                                .get("url")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let icon = val
                                .get("icon")
                                .and_then(|v| v.as_str())
                                .unwrap_or("🔗")
                                .trim()
                                .to_string();
                            if !title.is_empty() && !url.is_empty() {
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    c.quick_links.push(QuickLink {
                                        id: gen_id("link"),
                                        title,
                                        url,
                                        icon,
                                        kind: "link".into(),
                                    });
                                    let _ = c.save();
                                }
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        "home:delete_link" => {
                            if let Some(id) = val.get("id").and_then(|v| v.as_str()) {
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    c.quick_links.retain(|l| l.id != id);
                                    let _ = c.save();
                                }
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        "home:set_theme" => {
                            if let Some(name) = val.get("name").and_then(|v| v.as_str()) {
                                let payload = serde_json::json!({ "name": name });
                                let action = {
                                    let mut c = state_cfg.borrow_mut();
                                    registry.dispatch_command("theme:set", &payload, &mut c)
                                };
                                if let ModuleAction::ApplyThemeCss(css) = action {
                                    let norm = modules::theme::normalize_theme_name(
                                        &state_cfg.borrow().theme,
                                    );
                                    if let (Ok(json_css), Ok(json_name)) =
                                        (serde_json::to_string(&css), serde_json::to_string(norm))
                                    {
                                        eval_shell_call(&shell_webview, "applyTheme", &json_css);
                                        let arg = format!("{}, {}", json_css, json_name);
                                        for t in tabs.borrow().iter() {
                                            if is_home_url(&t.url) {
                                                if let Some(ref wv) = t.webview {
                                                    eval_home_call(wv, "applyTheme", &arg);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        "home:probe_system" => {
                            let apps_copy = state_cfg.borrow().system_apps.clone();
                            let ic = icon_cache.clone();
                            let p = proxy.clone();
                            std::thread::spawn(move || {
                                let snap = launcher::probe_system(&apps_copy, &ic);
                                let _ = p.send_event(UserEvent::SystemStatusUpdated(snap));
                            });
                        }

                        "home:launch_app" => {
                            let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("");
                            let app_opt = state_cfg
                                .borrow()
                                .system_apps
                                .iter()
                                .find(|a| a.id == id)
                                .cloned();
                            if let Some(app) = app_opt {
                                let apps_copy = state_cfg.borrow().system_apps.clone();
                                let ic = icon_cache.clone();
                                let p = proxy.clone();
                                let act_owned = action.to_string();
                                std::thread::spawn(move || {
                                    let extra: Vec<&str> = match act_owned.as_str() {
                                        "restart" => vec!["restart"],
                                        "stop" => vec!["stop"],
                                        _ => vec![],
                                    };
                                    let (text, ok) = match launcher::launch_app(&app, &extra) {
                                        Ok(msg) => {
                                            let label = match act_owned.as_str() {
                                                "restart" => format!("Перезапущено: {}", app.name),
                                                "stop" => format!("Остановлено: {}", app.name),
                                                _ => msg,
                                            };
                                            (label, true)
                                        }
                                        Err(e) => (e, false),
                                    };
                                    let _ = p.send_event(UserEvent::LaunchNotice { text, ok });
                                    std::thread::sleep(Duration::from_millis(700));
                                    let snap = launcher::probe_system(&apps_copy, &ic);
                                    let _ = p.send_event(UserEvent::SystemStatusUpdated(snap));
                                });
                            }
                        }

                        "home:run_macro" => {
                            let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let mac_opt = state_cfg
                                .borrow()
                                .launch_macros
                                .iter()
                                .find(|m| m.id == id)
                                .cloned();
                            if let Some(mac) = mac_opt {
                                let apps_copy = state_cfg.borrow().system_apps.clone();
                                let ic = icon_cache.clone();
                                let p = proxy.clone();
                                std::thread::spawn(move || {
                                    let msg = launcher::run_macro(&mac, &apps_copy, &ic);
                                    let _ = p.send_event(UserEvent::LaunchNotice {
                                        text: msg,
                                        ok: true,
                                    });
                                    std::thread::sleep(Duration::from_millis(800));
                                    let snap = launcher::probe_system(&apps_copy, &ic);
                                    let _ = p.send_event(UserEvent::SystemStatusUpdated(snap));
                                });
                            }
                        }

                        "home:save_sys_app" => {
                            let id_raw = val.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                            let name = val
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let path = val
                                .get("path")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if name.is_empty() || path.is_empty() {
                                return;
                            }
                            let short_label = val
                                .get("short_label")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let kind = val
                                .get("kind")
                                .and_then(|v| v.as_str())
                                .unwrap_or("app")
                                .trim()
                                .to_string();
                            let category = val
                                .get("category")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool")
                                .trim()
                                .to_string();
                            let icon_path = val
                                .get("icon_path")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let fallback_icon = val
                                .get("fallback_icon")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| "⚡".into());
                            let process_name = val
                                .get("process_name")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let process_path_contains = val
                                .get("process_path_contains")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let port = val
                                .get("port")
                                .and_then(|v| v.as_u64())
                                .filter(|&p| p > 0 && p <= 65535)
                                .map(|p| p as u16);
                            let badge = val
                                .get("badge")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let show_in_header = val
                                .get("show_in_header")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true);

                            let saved_app = {
                                let mut c = state_cfg.borrow_mut();
                                let app = if !id_raw.is_empty() {
                                    if let Some(ex) =
                                        c.system_apps.iter_mut().find(|a| a.id == id_raw)
                                    {
                                        ex.name = name;
                                        ex.short_label = short_label;
                                        ex.kind = kind;
                                        ex.path = path;
                                        ex.icon_path = icon_path;
                                        ex.fallback_icon = fallback_icon;
                                        ex.process_name = process_name;
                                        ex.process_path_contains = process_path_contains;
                                        ex.port = port;
                                        ex.show_in_header = show_in_header;
                                        ex.category = category;
                                        ex.badge = badge;
                                        ex.clone()
                                    } else {
                                        let a = SystemApp {
                                            id: id_raw.to_string(),
                                            name,
                                            short_label,
                                            kind,
                                            path,
                                            args: vec![],
                                            working_dir: None,
                                            icon_path,
                                            fallback_icon,
                                            process_name,
                                            process_path_contains,
                                            port,
                                            show_in_header,
                                            category,
                                            badge,
                                        };
                                        c.system_apps.push(a.clone());
                                        a
                                    }
                                } else {
                                    let a = SystemApp {
                                        id: gen_id("sys"),
                                        name,
                                        short_label,
                                        kind,
                                        path,
                                        args: vec![],
                                        working_dir: None,
                                        icon_path,
                                        fallback_icon,
                                        process_name,
                                        process_path_contains,
                                        port,
                                        show_in_header,
                                        category,
                                        badge,
                                    };
                                    c.system_apps.push(a.clone());
                                    a
                                };
                                if let Ok(mut guard) = shared_sys_apps.lock() {
                                    *guard = c.system_apps.clone();
                                }
                                let _ = c.save();
                                app
                            };

                            icon_cache.refresh_one(&saved_app);
                            let apps_copy = state_cfg.borrow().system_apps.clone();
                            let ic = icon_cache.clone();
                            let p = proxy.clone();
                            std::thread::spawn(move || {
                                let snap = launcher::probe_system(&apps_copy, &ic);
                                let _ = p.send_event(UserEvent::SystemStatusUpdated(snap));
                            });
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &tabs.borrow(),
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "home:delete_sys_app" => {
                            if let Some(id) = val.get("id").and_then(|v| v.as_str()) {
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    c.system_apps.retain(|a| a.id != id);
                                    for m in &mut c.launch_macros {
                                        m.app_ids.retain(|x| x != id);
                                    }
                                    if let Ok(mut guard) = shared_sys_apps.lock() {
                                        *guard = c.system_apps.clone();
                                    }
                                    let _ = c.save();
                                }
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        "home:save_macro" => {
                            let id_raw = val.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                            let name = val
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if name.is_empty() {
                                return;
                            }
                            let icon = val
                                .get("icon")
                                .and_then(|v| v.as_str())
                                .unwrap_or("⚡")
                                .trim()
                                .to_string();
                            let description = val
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let app_ids: Vec<String> = val
                                .get("app_ids")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let skip_running = val
                                .get("skip_running")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true);
                            let delay_ms = val
                                .get("delay_ms")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(700);
                            let pinned_header = val
                                .get("pinned_header")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);

                            {
                                let mut c = state_cfg.borrow_mut();
                                if !id_raw.is_empty() {
                                    if let Some(ex) =
                                        c.launch_macros.iter_mut().find(|m| m.id == id_raw)
                                    {
                                        ex.name = name;
                                        ex.icon = icon;
                                        ex.description = description;
                                        ex.app_ids = app_ids;
                                        ex.skip_running = skip_running;
                                        ex.delay_ms = delay_ms;
                                        ex.pinned_header = pinned_header;
                                    }
                                } else {
                                    c.launch_macros.push(LaunchMacro {
                                        id: gen_id("macro"),
                                        name,
                                        icon,
                                        description,
                                        app_ids,
                                        skip_running,
                                        delay_ms,
                                        pinned_header,
                                    });
                                }
                                let _ = c.save();
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &tabs.borrow(),
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "home:delete_macro" => {
                            if let Some(id) = val.get("id").and_then(|v| v.as_str()) {
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    c.launch_macros.retain(|m| m.id != id);
                                    let _ = c.save();
                                }
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        _ => {}
                    }
                }

                UserEvent::ShellIpc(body) => {
                    let Ok(val) = serde_json::from_str::<Value>(&body) else {
                        return;
                    };
                    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");

                    match msg_type {
                        "shell:ready" => {
                            let c = state_cfg.borrow();
                            let h = latest_health.borrow();
                            let sys_s = latest_sys_status.borrow();
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            let act_tab = list.iter().find(|t| t.id == act);
                            let active_url = act_tab
                                .map(|t| t.url.as_str())
                                .unwrap_or(LEMON_HOME_URL);
                            let active_isolated_proxy =
                                act_tab.and_then(|t| t.isolated_proxy.as_deref());
                            let active_pinned = act_tab.map(|t| t.pinned).unwrap_or(false);
                            let payload = ShellInitPayload {
                                active_url,
                                active_tab_id: act,
                                active_proxied: active_isolated_proxy.is_some()
                                    || c.is_url_proxied(active_url),
                                active_pinned,
                                active_isolated_proxy,
                                tabs: make_tab_dtos(&list, &c),
                                proxy_mode: c.proxy_mode.as_str(),
                                socks5_proxy: &c.socks5_proxy,
                                http_proxy: &c.http_proxy,
                                gemini_proxy: &c.gemini_proxy,
                                low_memory_mode: c.low_memory_mode,
                                dock_pinned: c.dock_pinned,
                                theme_css: registry.shell_theme_css(&c),
                                modules: registry.list_states(&c),
                                dock_apps: &c.dock_apps,
                                quick_links: &c.quick_links,
                                history: &c.history,
                                proxy_health: &h,
                                system_apps: &c.system_apps,
                                launch_macros: &c.launch_macros,
                                system_status: &sys_s,
                            };
                            if let Ok(json) = serde_json::to_string(&payload) {
                                eval_shell_call(&shell_webview, "init", &json);
                            }
                            let snap = metrics::measure_process_tree();
                            if let Ok(json) = serde_json::to_string(&snap) {
                                eval_shell_call(&shell_webview, "setMetrics", &json);
                            }
                        }

                        "gemini:toggle" => {
                            toggle_gemini_tab(
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        "gemini:open" => {
                            open_gemini_tab(
                                None,
                                None,
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        "tab:new" => {
                            let target = val
                                .get("url")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| registry.resolve_omnibox(s, &state_cfg.borrow()))
                                .unwrap_or_else(|| LEMON_HOME_URL.to_string());
                            let focus_bar = is_home_url(&target);
                            open_new_tab(
                                target,
                                true,
                                &tabs,
                                &active_tab_id,
                                &next_id_cell,
                                &state_cfg.borrow(),
                                &window,
                                &registry,
                                &proxy,
                                &shell_webview,
                            );
                            if focus_bar {
                                let _ = shell_webview.focus();
                                eval_shell_call(&shell_webview, "focusOmnibox", "");
                            }
                        }

                        "tab:activate" => {
                            if let Some(id) = val.get("id").and_then(|v| v.as_u64()) {
                                let mut list = tabs.borrow_mut();
                                activate_tab(
                                    id,
                                    &mut list,
                                    &active_tab_id,
                                    &state_cfg.borrow(),
                                    &window,
                                    &shell_webview,
                                );
                            }
                        }

                        "tab:close" => {
                            if let Some(id) = val.get("id").and_then(|v| v.as_u64()) {
                                close_tab(
                                    id,
                                    &tabs,
                                    &active_tab_id,
                                    &state_cfg.borrow(),
                                    &window,
                                    &shell_webview,
                                );
                            }
                        }

                        "tab:close_active" => {
                            let cur = *active_tab_id.borrow();
                            close_tab(
                                cur,
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        "tab:cycle" => {
                            let rev = val.get("reverse").and_then(|v| v.as_bool()).unwrap_or(false);
                            cycle_tab(
                                rev,
                                &tabs,
                                &active_tab_id,
                                &state_cfg.borrow(),
                                &window,
                                &shell_webview,
                            );
                        }

                        "mode:workstation" => {
                            // Switch to an existing Workstation tab if present, else navigate current tab
                            let existing_home = {
                                tabs.borrow()
                                    .iter()
                                    .find(|t| is_home_url(&t.url))
                                    .map(|t| t.id)
                            };
                            if let Some(hid) = existing_home {
                                let mut list = tabs.borrow_mut();
                                activate_tab(
                                    hid,
                                    &mut list,
                                    &active_tab_id,
                                    &state_cfg.borrow(),
                                    &window,
                                    &shell_webview,
                                );
                            } else {
                                open_new_tab(
                                    LEMON_HOME_URL.to_string(),
                                    true,
                                    &tabs,
                                    &active_tab_id,
                                    &next_id_cell,
                                    &state_cfg.borrow(),
                                    &window,
                                    &registry,
                                    &proxy,
                                    &shell_webview,
                                );
                            }
                        }

                        "dock:toggle_pin" => {
                            let pinned = val
                                .get("pinned")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true);
                            {
                                let mut c = state_cfg.borrow_mut();
                                c.dock_pinned = pinned;
                                let _ = c.save();
                            }
                            let (tb_rect, ct_rect) =
                                calc_rects(window.inner_size(), window.scale_factor(), pinned);
                            let _ = shell_webview.set_bounds(tb_rect);
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                if let Some(ref wv) = t.webview {
                                    let _ = wv.set_bounds(ct_rect);
                                }
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &list,
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "dock:open_app" => {
                            let app_id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let url = val.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
                            let new_tab = val
                                .get("new_tab")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if app_id == "gemini" {
                                open_gemini_tab(
                                    None,
                                    None,
                                    &tabs,
                                    &active_tab_id,
                                    &state_cfg.borrow(),
                                    &window,
                                    &shell_webview,
                                );
                            } else if url.is_empty() {
                                open_new_tab(
                                    LEMON_HOME_URL.to_string(),
                                    true,
                                    &tabs,
                                    &active_tab_id,
                                    &next_id_cell,
                                    &state_cfg.borrow(),
                                    &window,
                                    &registry,
                                    &proxy,
                                    &shell_webview,
                                );
                            } else {
                                let target = registry.resolve_omnibox(url, &state_cfg.borrow());
                                let (clean_url, prompt) = split_gemini_prompt(&target);
                                if is_gemini_url(&clean_url) {
                                    open_gemini_tab(
                                        Some(&clean_url),
                                        prompt.as_deref(),
                                        &tabs,
                                        &active_tab_id,
                                        &state_cfg.borrow(),
                                        &window,
                                        &shell_webview,
                                    );
                                } else {
                                    let on_pinned = {
                                        let list = tabs.borrow();
                                        let act = *active_tab_id.borrow();
                                        list.iter().any(|t| t.id == act && t.pinned)
                                    };
                                    if new_tab || on_pinned {
                                        open_new_tab(
                                            target,
                                            true,
                                            &tabs,
                                            &active_tab_id,
                                            &next_id_cell,
                                            &state_cfg.borrow(),
                                            &window,
                                            &registry,
                                            &proxy,
                                            &shell_webview,
                                        );
                                    } else {
                                        let list = tabs.borrow();
                                        let act = *active_tab_id.borrow();
                                        if let Some(t) = list.iter().find(|t| t.id == act) {
                                            navigate_tab(t, &target);
                                        }
                                    }
                                }
                            }
                        }

                        "link:pin_current" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            let Some(t) = list.iter().find(|t| t.id == act) else {
                                return;
                            };
                            if is_home_url(&t.url) {
                                return;
                            }
                            let clean_title = if t.title.trim().is_empty() {
                                extract_host(&t.url).unwrap_or_else(|| t.url.clone())
                            } else {
                                let s = t.title.trim();
                                if s.chars().count() > 26 {
                                    format!("{}…", s.chars().take(25).collect::<String>())
                                } else {
                                    s.to_string()
                                }
                            };
                            {
                                let mut c = state_cfg.borrow_mut();
                                if !c.quick_links.iter().any(|l| l.url == t.url) {
                                    c.quick_links.push(QuickLink {
                                        id: gen_id("link"),
                                        title: clean_title,
                                        url: t.url.clone(),
                                        icon: "★".into(),
                                        kind: "link".into(),
                                    });
                                    let _ = c.save();
                                }
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state_all(
                                &list,
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                            );
                        }

                        "proxy:toggle_current_site" => {
                            let current_url = {
                                let list = tabs.borrow();
                                let act = *active_tab_id.borrow();
                                list.iter()
                                    .find(|t| t.id == act)
                                    .map(|t| t.url.clone())
                                    .unwrap_or_default()
                            };
                            let Some(host) = extract_host(&current_url) else {
                                return;
                            };
                            {
                                let mut c = state_cfg.borrow_mut();
                                c.toggle_domain_proxy(&host);
                                let _ = c.save();
                            }
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            let mut c = state_cfg.borrow_mut();
                            restart_preserving_tabs(&list, act, &mut c);
                            *control_flow = ControlFlow::Exit;
                        }

                        "proxy:open_settings" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                if is_home_url(&t.url) {
                                    if let Some(ref wv) = t.webview {
                                        let _ = wv.focus();
                                        eval_home_call(wv, "openProxyModal", "");
                                        return;
                                    }
                                }
                            }
                            drop(list);
                            open_new_tab(
                                LEMON_SETTINGS_URL.to_string(),
                                true,
                                &tabs,
                                &active_tab_id,
                                &next_id_cell,
                                &state_cfg.borrow(),
                                &window,
                                &registry,
                                &proxy,
                                &shell_webview,
                            );
                        }

                        "nav:go" => {
                            if let Some(input) = val.get("input").and_then(|v| v.as_str()) {
                                let target = registry.resolve_omnibox(input, &state_cfg.borrow());
                                let (clean_url, prompt) = split_gemini_prompt(&target);
                                if is_gemini_url(&clean_url) {
                                    open_gemini_tab(
                                        Some(&clean_url),
                                        prompt.as_deref(),
                                        &tabs,
                                        &active_tab_id,
                                        &state_cfg.borrow(),
                                        &window,
                                        &shell_webview,
                                    );
                                    return;
                                }
                                let on_pinned = {
                                    let list = tabs.borrow();
                                    let act = *active_tab_id.borrow();
                                    list.iter().any(|t| t.id == act && t.pinned)
                                };
                                if on_pinned && !is_gemini_allowed_host(&target) {
                                    open_new_tab(
                                        target,
                                        true,
                                        &tabs,
                                        &active_tab_id,
                                        &next_id_cell,
                                        &state_cfg.borrow(),
                                        &window,
                                        &registry,
                                        &proxy,
                                        &shell_webview,
                                    );
                                } else {
                                    let list = tabs.borrow();
                                    let act = *active_tab_id.borrow();
                                    if let Some(t) = list.iter().find(|t| t.id == act) {
                                        navigate_tab(t, &target);
                                        if let Some(ref wv) = t.webview {
                                            let _ = wv.focus();
                                        }
                                    }
                                }
                            }
                        }

                        "nav:open_external" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                let current = t
                                    .webview
                                    .as_ref()
                                    .and_then(|wv| wv.url().ok())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| t.url.clone());
                                if is_safe_external_url(&current) {
                                    let _ = open_url_in_system_browser(&current);
                                }
                            }
                        }

                        "sys:launch_app" => {
                            let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let app_opt = state_cfg
                                .borrow()
                                .system_apps
                                .iter()
                                .find(|a| a.id == id)
                                .cloned();
                            if let Some(app) = app_opt {
                                let apps_copy = state_cfg.borrow().system_apps.clone();
                                let ic = icon_cache.clone();
                                let p = proxy.clone();
                                std::thread::spawn(move || {
                                    let (text, ok) = match launcher::launch_app(&app, &[]) {
                                        Ok(msg) => (msg, true),
                                        Err(e) => (e, false),
                                    };
                                    let _ = p.send_event(UserEvent::LaunchNotice { text, ok });
                                    std::thread::sleep(Duration::from_millis(700));
                                    let snap = launcher::probe_system(&apps_copy, &ic);
                                    let _ = p.send_event(UserEvent::SystemStatusUpdated(snap));
                                });
                            }
                        }

                        "sys:run_macro" => {
                            let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let mac_opt = state_cfg
                                .borrow()
                                .launch_macros
                                .iter()
                                .find(|m| m.id == id)
                                .cloned();
                            if let Some(mac) = mac_opt {
                                let apps_copy = state_cfg.borrow().system_apps.clone();
                                let ic = icon_cache.clone();
                                let p = proxy.clone();
                                std::thread::spawn(move || {
                                    let msg = launcher::run_macro(&mac, &apps_copy, &ic);
                                    let _ = p.send_event(UserEvent::LaunchNotice {
                                        text: msg,
                                        ok: true,
                                    });
                                    std::thread::sleep(Duration::from_millis(800));
                                    let snap = launcher::probe_system(&apps_copy, &ic);
                                    let _ = p.send_event(UserEvent::SystemStatusUpdated(snap));
                                });
                            }
                        }

                        "nav:back" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                if let Some(ref wv) = t.webview {
                                    let _ = wv.evaluate_script("history.back();");
                                }
                            }
                        }
                        "nav:forward" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                if let Some(ref wv) = t.webview {
                                    let _ = wv.evaluate_script("history.forward();");
                                }
                            }
                        }
                        "nav:reload" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                if let Some(ref wv) = t.webview {
                                    if t.id == GEMINI_TAB_ID {
                                        let cur = wv.url().unwrap_or_else(|_| t.url.clone());
                                        if cur.is_empty()
                                            || cur == "about:blank"
                                            || cur.starts_with("chrome-error://")
                                        {
                                            let _ = wv.load_url(GEMINI_HOME_URL);
                                        } else {
                                            let _ = wv.evaluate_script("location.reload();");
                                        }
                                    } else {
                                        let _ = wv.evaluate_script("location.reload();");
                                    }
                                }
                            }
                        }

                        "proxy:set" => {
                            if let Some(mode_str) = val.get("mode").and_then(|v| v.as_str()) {
                                let new_mode = ProxyMode::from_str(mode_str);
                                let changed = {
                                    let mut c = state_cfg.borrow_mut();
                                    if c.proxy_mode == new_mode {
                                        false
                                    } else {
                                        c.proxy_mode = new_mode;
                                        true
                                    }
                                };
                                if changed {
                                    let list = tabs.borrow();
                                    let act = *active_tab_id.borrow();
                                    let mut c = state_cfg.borrow_mut();
                                    restart_preserving_tabs(&list, act, &mut c);
                                    *control_flow = ControlFlow::Exit;
                                }
                            }
                        }

                        "memory:low" => {
                            let enabled = val
                                .get("enabled")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            {
                                let mut c = state_cfg.borrow_mut();
                                c.low_memory_mode = enabled;
                                let _ = c.save();
                            }
                            #[cfg(windows)]
                            {
                                let list = tabs.borrow();
                                let act = *active_tab_id.borrow();
                                for t in list.iter() {
                                    if let Some(ref wv) = t.webview {
                                        let level = if enabled || t.id != act {
                                            MemoryUsageLevel::Low
                                        } else {
                                            MemoryUsageLevel::Normal
                                        };
                                        let _ = wv.set_memory_usage_level(level);
                                    }
                                }
                            }
                        }

                        "module:toggle" => {
                            if let (Some(id), Some(enabled)) = (
                                val.get("id").and_then(|v| v.as_str()),
                                val.get("enabled").and_then(|v| v.as_bool()),
                            ) {
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    c.set_module_enabled(id, enabled);
                                    let _ = c.save();
                                }
                                if let Some(script) = registry.live_toggle_script(id, enabled) {
                                    for t in tabs.borrow().iter() {
                                        if let Some(ref wv) = t.webview {
                                            let _ = wv.evaluate_script(&script);
                                        }
                                    }
                                }
                                push_home_state_all(
                                    &tabs.borrow(),
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                );
                            }
                        }

                        "module:cmd" => {
                            if let Some(cmd) = val.get("cmd").and_then(|v| v.as_str()) {
                                let payload = val.get("payload").cloned().unwrap_or(Value::Null);
                                let action = {
                                    let mut c = state_cfg.borrow_mut();
                                    registry.dispatch_command(cmd, &payload, &mut c)
                                };
                                match action {
                                    ModuleAction::Navigate(url) => {
                                        let list = tabs.borrow();
                                        let act = *active_tab_id.borrow();
                                        if let Some(t) = list.iter().find(|t| t.id == act) {
                                            navigate_tab(t, &url);
                                        }
                                    }
                                    ModuleAction::EvalContent(js) => {
                                        let list = tabs.borrow();
                                        let act = *active_tab_id.borrow();
                                        if let Some(t) = list.iter().find(|t| t.id == act) {
                                            if let Some(ref wv) = t.webview {
                                                let _ = wv.evaluate_script(&js);
                                            }
                                        }
                                    }
                                    ModuleAction::EvalShell(js) => {
                                        let _ = shell_webview.evaluate_script(&js);
                                    }
                                    ModuleAction::ApplyThemeCss(css) => {
                                        let norm = modules::theme::normalize_theme_name(
                                            &state_cfg.borrow().theme,
                                        );
                                        if let (Ok(json_css), Ok(json_name)) = (
                                            serde_json::to_string(&css),
                                            serde_json::to_string(norm),
                                        ) {
                                            eval_shell_call(&shell_webview, "applyTheme", &json_css);
                                            let args = format!("{}, {}", json_css, json_name);
                                            for t in tabs.borrow().iter() {
                                                if is_home_url(&t.url) {
                                                    if let Some(ref wv) = t.webview {
                                                        eval_home_call(wv, "applyTheme", &args);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    ModuleAction::Handled
                                    | ModuleAction::StatusNotice(_)
                                    | ModuleAction::Unhandled => {}
                                }
                            }
                        }

                        _ => {}
                    }
                }
            },

            _ => {}
        }
    });
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn trusted_home_origin_rejects_spoofing() {
        assert!(is_trusted_home_origin("http://lemon.localhost/home"));
        assert!(is_trusted_home_origin("http://lemon.localhost/home#proxy"));
        assert!(is_trusted_home_origin("lemon://home"));
        assert!(!is_trusted_home_origin("http://lemon.localhost.evil.com/home"));
        assert!(!is_trusted_home_origin("https://evil.com/?http://lemon.localhost/home"));
        assert!(!is_trusted_home_origin("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_trusted_home_origin("javascript:alert(1)"));
    }

    #[test]
    fn safe_external_url_allows_only_external_http_https() {
        assert!(is_safe_external_url("https://www.youtube.com/watch?v=1"));
        assert!(is_safe_external_url("http://example.com"));
        assert!(!is_safe_external_url("http://lemon.localhost/home"));
        assert!(!is_safe_external_url("lemon://home"));
        assert!(!is_safe_external_url("file:///C:/Windows/win.ini"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("ms-msdt:/id"));
    }

    #[test]
    fn gemini_url_and_prompt_parsing() {
        assert!(is_gemini_url("https://gemini.google.com/app"));
        assert!(is_gemini_url("https://gemini.google.com/app/abc123"));
        assert!(is_gemini_url("lemon://gemini"));
        assert!(!is_gemini_url("https://evilgemini.google.com/app"));
        assert!(!is_gemini_url("https://gemini.google.com.evil.com/app"));
        assert!(is_gemini_allowed_host("https://accounts.google.com/signin"));
        assert!(!is_gemini_allowed_host("https://github.com/"));

        let (base, prompt) =
            split_gemini_prompt("https://gemini.google.com/app#lemon_prompt=hello+%D0%BC%D0%B8%D1%80");
        assert_eq!(base, "https://gemini.google.com/app");
        assert_eq!(prompt.as_deref(), Some("hello мир"));
    }
}
