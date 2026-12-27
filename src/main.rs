#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod metrics;
mod modules;
mod proxy_check;

use std::borrow::Cow;
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use config::{AppConfig, DockApp, LEMON_HOME_URL, LEMON_SETTINGS_URL, ProxyMode, QuickLink};
use metrics::MemorySnapshot;
use modules::{ModuleAction, ModuleRegistry};
use proxy_check::ProxyHealth;
use serde::Serialize;
use serde_json::Value;
use tao::{
    dpi::{LogicalSize, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Icon, WindowBuilder},
};
use wry::{
    MemoryUsageLevel, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebViewBuilder,
    dpi::{PhysicalPosition as WryPos, PhysicalSize as WrySize},
    http::Response,
};

#[cfg(windows)]
use wry::{ScrollBarStyle, WebViewBuilderExtWindows, WebViewExtWindows};

const SHELL_HTML: &str = include_str!("ui/shell.html");
const HOME_HTML: &str = include_str!("ui/home.html");
const ICON_64_PNG: &[u8] = include_bytes!("../assets/icon-64.png");
const ICON_48_RGBA: &[u8] = include_bytes!("../assets/icon-48.rgba");
const TOOLBAR_BASE_HEIGHT: f64 = 46.0;
const DOCK_STRIP_HEIGHT: f64 = 40.0;

/// Lightweight bridge injected into content pages so SPA navigation (like YouTube)
/// keeps the address bar in sync and Ctrl+L focuses the toolbar omnibox.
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
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'l') {
            e.preventDefault();
            try {
                window.ipc.postMessage(JSON.stringify({ type: 'content:focus_omnibox' }));
            } catch (_) {}
        }
    }, true);
})();
"#;

#[derive(Debug)]
enum UserEvent {
    ShellIpc(String),
    ContentIpc(String),
    PageLoad { started: bool, url: String },
    TitleChanged(String),
    OpenUrlInCurrent(String),
    MetricsUpdated(MemorySnapshot),
    ProxyHealthUpdated(ProxyHealth),
    DumpMetricsAndExit(String),
}

#[derive(Serialize)]
struct ShellInitPayload<'a> {
    url: &'a str,
    proxy_mode: &'a str,
    socks5_proxy: &'a str,
    http_proxy: &'a str,
    low_memory_mode: bool,
    dock_pinned: bool,
    theme_css: String,
    modules: Vec<modules::ModuleStateDto>,
    dock_apps: &'a [DockApp],
    quick_links: &'a [QuickLink],
    proxy_health: &'a ProxyHealth,
}

#[derive(Serialize)]
struct HomeStatePayload<'a> {
    proxy_mode: &'a str,
    socks5_proxy: &'a str,
    http_proxy: &'a str,
    proxy_bypass: &'a str,
    dock_pinned: bool,
    yt_clean: bool,
    theme_css: String,
    dock_apps: &'a [DockApp],
    quick_links: &'a [QuickLink],
    proxy_health: &'a ProxyHealth,
}

struct CliArgs {
    url: Option<String>,
    proxy_override: Option<ProxyMode>,
    low_ram_override: Option<bool>,
    dump_metrics_path: Option<String>,
    dump_metrics_delay_secs: u64,
}

fn parse_cli() -> CliArgs {
    let mut args = std::env::args().skip(1);
    let mut url = None;
    let mut proxy_override = None;
    let mut low_ram_override = None;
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
        dump_metrics_path,
        dump_metrics_delay_secs,
    }
}

fn is_home_url(url: &str) -> bool {
    url.starts_with("http://lemon.localhost/") || url.starts_with("lemon://")
}

fn calc_rects(size: PhysicalSize<u32>, scale_factor: f64, dock_pinned: bool) -> (Rect, Rect) {
    let logical_h = if dock_pinned {
        TOOLBAR_BASE_HEIGHT + DOCK_STRIP_HEIGHT
    } else {
        TOOLBAR_BASE_HEIGHT
    };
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

fn eval_shell_call(webview: &wry::WebView, fn_name: &str, arg_json: &str) {
    let script = format!("if (window.__shell) window.__shell.{}({});", fn_name, arg_json);
    let _ = webview.evaluate_script(&script);
}

fn eval_home_call(webview: &wry::WebView, fn_name: &str, arg_json: &str) {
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

fn restart_with_url(url: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("--url").arg(url).spawn();
    }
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

    let start_url = cfg.startup_url(cli.url);
    let registry = ModuleRegistry::with_defaults();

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

    // 1. Build Content WebView with stripped args + direct xray proxy + `lemon://` protocol.
    let profile_dir = AppConfig::ensure_profile_dir();
    let mut web_context = WebContext::new(Some(profile_dir));
    let browser_args = cfg.browser_args();

    let mut content_builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_custom_protocol("lemon".into(), |_webview_id, request| {
            let path = request.uri().path();
            if path == "/icon.png" {
                Response::builder()
                    .header("Content-Type", "image/png")
                    .body(Cow::Borrowed(ICON_64_PNG))
                    .unwrap()
            } else {
                Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .body(Cow::Borrowed(HOME_HTML.as_bytes()))
                    .unwrap()
            }
        })
        .with_url(&start_url)
        .with_bounds(content_rect)
        .with_initialization_script(CONTENT_BRIDGE_JS);

    for script in registry.build_content_init_scripts(&cfg) {
        content_builder = content_builder.with_initialization_script(script);
    }

    #[cfg(windows)]
    {
        content_builder = content_builder
            .with_additional_browser_args(&browser_args)
            .with_scroll_bar_style(ScrollBarStyle::FluentOverlay);
    }

    let p_ipc = proxy.clone();
    let p_load = proxy.clone();
    let p_title = proxy.clone();
    let p_newwin = proxy.clone();

    let content_webview = content_builder
        .with_ipc_handler(move |req| {
            let _ = p_ipc.send_event(UserEvent::ContentIpc(req.body().to_string()));
        })
        .with_on_page_load_handler(move |ev, url| {
            let started = matches!(ev, PageLoadEvent::Started);
            let _ = p_load.send_event(UserEvent::PageLoad { started, url });
        })
        .with_document_title_changed_handler(move |title| {
            let _ = p_title.send_event(UserEvent::TitleChanged(title));
        })
        .with_new_window_req_handler(move |url, _features| {
            let _ = p_newwin.send_event(UserEvent::OpenUrlInCurrent(url));
            NewWindowResponse::Deny
        })
        .build_as_child(&window)?;

    #[cfg(windows)]
    if cfg.low_memory_mode {
        let _ = content_webview.set_memory_usage_level(MemoryUsageLevel::Low);
    }

    // 2. Build Shell Toolbar + Quick Dock WebView sharing the SAME WebView2 environment.
    let p_shell = proxy.clone();
    let mut shell_builder = WebViewBuilder::new()
        .with_custom_protocol("lemon".into(), |_webview_id, _request| {
            Response::builder()
                .header("Content-Type", "image/png")
                .body(Cow::Borrowed(ICON_64_PNG))
                .unwrap()
        })
        .with_html(SHELL_HTML)
        .with_bounds(toolbar_rect)
        .with_ipc_handler(move |req| {
            let _ = p_shell.send_event(UserEvent::ShellIpc(req.body().to_string()));
        });

    #[cfg(windows)]
    {
        shell_builder = shell_builder
            .with_environment(content_webview.environment())
            .with_default_context_menus(false);
    }

    let shell_webview = shell_builder.build_as_child(&window)?;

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
    )));
    let probe_addrs = Arc::clone(&shared_proxy_addrs);
    let p_health = proxy.clone();
    std::thread::spawn(move || loop {
        let (s5, ht) = {
            let guard = probe_addrs.lock().unwrap();
            (guard.0.clone(), guard.1.clone())
        };
        let health = proxy_check::probe_proxies(&s5, &ht);
        if p_health.send_event(UserEvent::ProxyHealthUpdated(health)).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_secs(8));
    });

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
        socks5_addr: cfg.socks5_proxy.clone(),
        http_addr: cfg.http_proxy.clone(),
    };

    let state_cfg = Rc::new(RefCell::new(cfg));
    let current_url = Rc::new(RefCell::new(start_url.clone()));
    let last_browser_url = Rc::new(RefCell::new(if is_home_url(&start_url) {
        "https://www.youtube.com".to_string()
    } else {
        start_url
    }));
    let current_title = Rc::new(RefCell::new(String::new()));
    let latest_health = Rc::new(RefCell::new(initial_health));

    let push_home_state = |cfg_ref: &AppConfig, health_ref: &ProxyHealth, reg: &ModuleRegistry, content_wv: &wry::WebView| {
        let payload = HomeStatePayload {
            proxy_mode: cfg_ref.proxy_mode.as_str(),
            socks5_proxy: &cfg_ref.socks5_proxy,
            http_proxy: &cfg_ref.http_proxy,
            proxy_bypass: &cfg_ref.proxy_bypass,
            dock_pinned: cfg_ref.dock_pinned,
            yt_clean: cfg_ref.is_module_enabled("youtube_clean", true),
            theme_css: reg.shell_theme_css(cfg_ref),
            dock_apps: &cfg_ref.dock_apps,
            quick_links: &cfg_ref.quick_links,
            proxy_health: health_ref,
        };
        if let Ok(json) = serde_json::to_string(&payload) {
            eval_home_call(content_wv, "setState", &json);
        }
    };

    let sync_shell_dock = |cfg_ref: &AppConfig, shell_wv: &wry::WebView| {
        let data = serde_json::json!({
            "proxy_mode": cfg_ref.proxy_mode.as_str(),
            "dock_pinned": cfg_ref.dock_pinned,
            "dock_apps": cfg_ref.dock_apps,
            "quick_links": cfg_ref.quick_links,
        });
        if let Ok(json) = serde_json::to_string(&data) {
            eval_shell_call(shell_wv, "updateDock", &json);
        }
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    let mut c = state_cfg.borrow_mut();
                    c.last_url = Some(current_url.borrow().clone());
                    let _ = c.save();
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::Resized(new_size) => {
                    let sf = window.scale_factor();
                    let pinned = state_cfg.borrow().dock_pinned;
                    let (tb_rect, ct_rect) = calc_rects(new_size, sf, pinned);
                    let _ = shell_webview.set_bounds(tb_rect);
                    let _ = content_webview.set_bounds(ct_rect);
                }
                WindowEvent::ScaleFactorChanged {
                    scale_factor,
                    new_inner_size,
                } => {
                    let pinned = state_cfg.borrow().dock_pinned;
                    let (tb_rect, ct_rect) = calc_rects(*new_inner_size, scale_factor, pinned);
                    let _ = shell_webview.set_bounds(tb_rect);
                    let _ = content_webview.set_bounds(ct_rect);
                }
                #[cfg(windows)]
                WindowEvent::Focused(focused) => {
                    let low_forced = state_cfg.borrow().low_memory_mode;
                    let level = if low_forced || !focused {
                        MemoryUsageLevel::Low
                    } else {
                        MemoryUsageLevel::Normal
                    };
                    let _ = content_webview.set_memory_usage_level(level);
                }
                _ => {}
            },

            Event::UserEvent(user_event) => match user_event {
                UserEvent::PageLoad { started, url } => {
                    *current_url.borrow_mut() = url.clone();
                    if !is_home_url(&url) {
                        *last_browser_url.borrow_mut() = url.clone();
                    }
                    if let Ok(json_url) = serde_json::to_string(&url) {
                        eval_shell_call(&shell_webview, "setUrl", &json_url);
                    }
                    eval_shell_call(
                        &shell_webview,
                        "setLoading",
                        if started { "true" } else { "false" },
                    );
                }

                UserEvent::TitleChanged(title) => {
                    *current_title.borrow_mut() = title.clone();
                    if title.trim().is_empty() {
                        window.set_title("Lemon Browser");
                    } else {
                        window.set_title(&format!("{} — Lemon Browser", title));
                    }
                }

                UserEvent::OpenUrlInCurrent(url) => {
                    let _ = content_webview.load_url(&url);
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
                        if is_home_url(&current_url.borrow()) {
                            eval_home_call(&content_webview, "setProxyHealth", &json);
                        }
                    }
                }

                UserEvent::DumpMetricsAndExit(path) => {
                    let snap = metrics::measure_process_tree();
                    let report = serde_json::json!({
                        "url": current_url.borrow().clone(),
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
                    let _ = std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap_or_default());
                    *control_flow = ControlFlow::Exit;
                }

                UserEvent::ContentIpc(body) => {
                    let Ok(val) = serde_json::from_str::<Value>(&body) else {
                        return;
                    };
                    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    match msg_type {
                        "content:url" => {
                            if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                                *current_url.borrow_mut() = u.to_string();
                                if !is_home_url(u) {
                                    *last_browser_url.borrow_mut() = u.to_string();
                                }
                                if let Ok(json_url) = serde_json::to_string(u) {
                                    eval_shell_call(&shell_webview, "setUrl", &json_url);
                                }
                            }
                        }

                        "content:focus_omnibox" => {
                            let _ = shell_webview.focus();
                            eval_shell_call(&shell_webview, "focusOmnibox", "");
                        }

                        // Workstation / Start Desktop IPC
                        "home:ready" => {
                            push_home_state(
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                                &content_webview,
                            );
                        }

                        "home:go" => {
                            if let Some(input) = val.get("input").and_then(|v| v.as_str()) {
                                let target = registry.resolve_omnibox(input, &state_cfg.borrow());
                                let _ = content_webview.load_url(&target);
                            }
                        }

                        "home:open_app" => {
                            if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                                if !u.trim().is_empty() {
                                    let target = registry.resolve_omnibox(u, &state_cfg.borrow());
                                    let _ = content_webview.load_url(&target);
                                }
                            }
                        }

                        "home:probe_proxy" => {
                            let (s5, ht) = {
                                let c = state_cfg.borrow();
                                (c.socks5_proxy.clone(), c.http_proxy.clone())
                            };
                            let p = proxy.clone();
                            std::thread::spawn(move || {
                                let health = proxy_check::probe_proxies(&s5, &ht);
                                let _ = p.send_event(UserEvent::ProxyHealthUpdated(health));
                            });
                        }

                        "home:save_proxy" => {
                            let new_mode = val
                                .get("proxy_mode")
                                .and_then(|v| v.as_str())
                                .map(ProxyMode::from_str)
                                .unwrap_or(ProxyMode::Socks5);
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
                            let new_bypass = val
                                .get("proxy_bypass")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();

                            let (changed, url_now) = {
                                let mut c = state_cfg.borrow_mut();
                                let old_args = c.browser_args();
                                c.proxy_mode = new_mode;
                                if !new_s5.is_empty() {
                                    c.socks5_proxy = new_s5.clone();
                                }
                                if !new_ht.is_empty() {
                                    c.http_proxy = new_ht.clone();
                                }
                                if !new_bypass.is_empty() {
                                    c.proxy_bypass = new_bypass;
                                }
                                if !c.proxy_bypass.contains("lemon.localhost") {
                                    if !c.proxy_bypass.is_empty() {
                                        c.proxy_bypass.push(';');
                                    }
                                    c.proxy_bypass.push_str("lemon.localhost;*.localhost");
                                }
                                if let Ok(mut guard) = shared_proxy_addrs.lock() {
                                    guard.0 = c.socks5_proxy.clone();
                                    guard.1 = c.http_proxy.clone();
                                }
                                let url_now = current_url.borrow().clone();
                                c.last_url = Some(url_now.clone());
                                let _ = c.save();
                                (c.browser_args() != old_args, url_now)
                            };

                            if changed {
                                restart_with_url(&url_now);
                                *control_flow = ControlFlow::Exit;
                            } else {
                                push_home_state(
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                    &content_webview,
                                );
                                sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            }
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
                            let _ = content_webview.set_bounds(ct_rect);
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state(
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                                &content_webview,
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
                                    });
                                }
                                let _ = c.save();
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            push_home_state(
                                &state_cfg.borrow(),
                                &latest_health.borrow(),
                                &registry,
                                &content_webview,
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
                                push_home_state(
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                    &content_webview,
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
                                push_home_state(
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                    &content_webview,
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
                                push_home_state(
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                    &content_webview,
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
                            let url_now = current_url.borrow().clone();
                            let payload = ShellInitPayload {
                                url: &url_now,
                                proxy_mode: c.proxy_mode.as_str(),
                                socks5_proxy: &c.socks5_proxy,
                                http_proxy: &c.http_proxy,
                                low_memory_mode: c.low_memory_mode,
                                dock_pinned: c.dock_pinned,
                                theme_css: registry.shell_theme_css(&c),
                                modules: registry.list_states(&c),
                                dock_apps: &c.dock_apps,
                                quick_links: &c.quick_links,
                                proxy_health: &h,
                            };
                            if let Ok(json) = serde_json::to_string(&payload) {
                                eval_shell_call(&shell_webview, "init", &json);
                            }
                            let snap = metrics::measure_process_tree();
                            if let Ok(json) = serde_json::to_string(&snap) {
                                eval_shell_call(&shell_webview, "setMetrics", &json);
                            }
                        }

                        "mode:workstation" => {
                            let _ = content_webview.load_url(LEMON_HOME_URL);
                        }

                        "mode:browser" => {
                            let target = last_browser_url.borrow().clone();
                            let _ = content_webview.load_url(&target);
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
                            let _ = content_webview.set_bounds(ct_rect);
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                            if is_home_url(&current_url.borrow()) {
                                push_home_state(
                                    &state_cfg.borrow(),
                                    &latest_health.borrow(),
                                    &registry,
                                    &content_webview,
                                );
                            }
                        }

                        "dock:open_app" => {
                            let url = val.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
                            if url.is_empty() {
                                let _ = content_webview.load_url(LEMON_HOME_URL);
                            } else {
                                let target = registry.resolve_omnibox(url, &state_cfg.borrow());
                                let _ = content_webview.load_url(&target);
                            }
                        }

                        "link:pin_current" => {
                            let url = current_url.borrow().clone();
                            if is_home_url(&url) {
                                return;
                            }
                            let raw_title = current_title.borrow().clone();
                            let clean_title = if raw_title.trim().is_empty() {
                                url.clone()
                            } else {
                                let t = raw_title.trim();
                                if t.chars().count() > 26 {
                                    format!("{}…", t.chars().take(25).collect::<String>())
                                } else {
                                    t.to_string()
                                }
                            };
                            {
                                let mut c = state_cfg.borrow_mut();
                                if !c.quick_links.iter().any(|l| l.url == url) {
                                    c.quick_links.push(QuickLink {
                                        id: gen_id("link"),
                                        title: clean_title,
                                        url,
                                        icon: "★".into(),
                                        kind: "link".into(),
                                    });
                                    let _ = c.save();
                                }
                            }
                            sync_shell_dock(&state_cfg.borrow(), &shell_webview);
                        }

                        "proxy:open_settings" => {
                            if is_home_url(&current_url.borrow()) {
                                eval_home_call(&content_webview, "openProxyModal", "");
                            } else {
                                let _ = content_webview.load_url(LEMON_SETTINGS_URL);
                            }
                        }

                        "nav:go" => {
                            if let Some(input) = val.get("input").and_then(|v| v.as_str()) {
                                let target = registry.resolve_omnibox(input, &state_cfg.borrow());
                                let _ = content_webview.load_url(&target);
                                let _ = content_webview.focus();
                            }
                        }

                        "nav:back" => {
                            let _ = content_webview.evaluate_script("history.back();");
                        }
                        "nav:forward" => {
                            let _ = content_webview.evaluate_script("history.forward();");
                        }
                        "nav:reload" => {
                            let _ = content_webview.evaluate_script("location.reload();");
                        }

                        "proxy:set" => {
                            if let Some(mode_str) = val.get("mode").and_then(|v| v.as_str()) {
                                let new_mode = ProxyMode::from_str(mode_str);
                                let url_now = current_url.borrow().clone();
                                {
                                    let mut c = state_cfg.borrow_mut();
                                    if c.proxy_mode == new_mode {
                                        return;
                                    }
                                    c.proxy_mode = new_mode;
                                    c.last_url = Some(url_now.clone());
                                    let _ = c.save();
                                }
                                restart_with_url(&url_now);
                                *control_flow = ControlFlow::Exit;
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
                                let level = if enabled {
                                    MemoryUsageLevel::Low
                                } else {
                                    MemoryUsageLevel::Normal
                                };
                                let _ = content_webview.set_memory_usage_level(level);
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
                                    let _ = content_webview.evaluate_script(&script);
                                }
                                if is_home_url(&current_url.borrow()) {
                                    push_home_state(
                                        &state_cfg.borrow(),
                                        &latest_health.borrow(),
                                        &registry,
                                        &content_webview,
                                    );
                                }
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
                                        let _ = content_webview.load_url(&url);
                                    }
                                    ModuleAction::EvalContent(js) => {
                                        let _ = content_webview.evaluate_script(&js);
                                    }
                                    ModuleAction::EvalShell(js) => {
                                        let _ = shell_webview.evaluate_script(&js);
                                    }
                                    ModuleAction::ApplyThemeCss(css) => {
                                        if let Ok(json_css) = serde_json::to_string(&css) {
                                            eval_shell_call(&shell_webview, "applyTheme", &json_css);
                                            if is_home_url(&current_url.borrow()) {
                                                eval_home_call(&content_webview, "applyTheme", &json_css);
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
