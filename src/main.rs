#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod metrics;
mod modules;
mod pac;
mod proxy_check;

use std::borrow::Cow;
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use config::{
    AppConfig, DockApp, HistoryEntry, LEMON_HOME_URL, LEMON_SETTINGS_URL, ProxyMode, QuickLink,
    extract_host,
};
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
    MemoryUsageLevel, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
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
        const mod = e.ctrlKey || e.metaKey;
        const key = (e.key || '').toLowerCase();
        if (mod && key === 'l') {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:focus_omnibox' })); } catch (_) {}
        } else if (mod && key === 't') {
            e.preventDefault();
            try { window.ipc.postMessage(JSON.stringify({ type: 'content:new_tab' })); } catch (_) {}
        } else if (mod && key === 'w') {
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
    TabIpc { tab_id: u64, body: String },
    TabPageLoad { tab_id: u64, started: bool, url: String },
    TabTitleChanged { tab_id: u64, title: String },
    OpenInNewTab { url: String, activate: bool },
    MetricsUpdated(MemorySnapshot),
    ProxyHealthUpdated(ProxyHealth),
    DumpMetricsAndExit(String),
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    loading: bool,
    webview: WebView,
}

#[derive(Serialize)]
struct TabDto {
    id: u64,
    url: String,
    title: String,
    loading: bool,
    proxied: bool,
}

#[derive(Serialize)]
struct ShellInitPayload<'a> {
    active_url: &'a str,
    active_tab_id: u64,
    active_proxied: bool,
    tabs: Vec<TabDto>,
    proxy_mode: &'a str,
    socks5_proxy: &'a str,
    http_proxy: &'a str,
    low_memory_mode: bool,
    dock_pinned: bool,
    theme_css: String,
    modules: Vec<modules::ModuleStateDto>,
    dock_apps: &'a [DockApp],
    quick_links: &'a [QuickLink],
    history: &'a [HistoryEntry],
    proxy_health: &'a ProxyHealth,
}

#[derive(Serialize)]
struct HomeStatePayload<'a> {
    proxy_mode: &'a str,
    socks5_proxy: &'a str,
    http_proxy: &'a str,
    proxy_bypass: &'a str,
    proxy_domains: &'a [String],
    search_engine: &'a str,
    dock_pinned: bool,
    yt_clean: bool,
    theme_css: String,
    dock_apps: &'a [DockApp],
    quick_links: &'a [QuickLink],
    history: &'a [HistoryEntry],
    proxy_health: &'a ProxyHealth,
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

fn is_home_url(url: &str) -> bool {
    url.starts_with("http://lemon.localhost/") || url.starts_with("lemon://")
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
    let urls: Vec<String> = tabs.iter().map(|t| t.url.clone()).collect();
    let active_idx = tabs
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

#[allow(clippy::too_many_arguments)]
fn build_tab_webview(
    tab_id: u64,
    url: &str,
    bounds: Rect,
    visible: bool,
    window: &Window,
    registry: &ModuleRegistry,
    cfg: &AppConfig,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: Option<&mut WebContext>,
    browser_args: Option<&str>,
    #[cfg(windows)] env_source: Option<&WebView>,
) -> wry::Result<WebView> {
    let mut builder = if let Some(ctx) = web_context {
        WebViewBuilder::new_with_web_context(ctx)
    } else {
        WebViewBuilder::new()
    };

    builder = builder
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

    let wv = builder
        .with_ipc_handler(move |req| {
            let _ = p_ipc.send_event(UserEvent::TabIpc {
                tab_id,
                body: req.body().to_string(),
            });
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
            let _ = p_newwin.send_event(UserEvent::OpenInNewTab {
                url: new_url,
                activate: true,
            });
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

    let first_wv = build_tab_webview(
        first_id,
        &first_url,
        content_rect,
        first_visible,
        &window,
        &registry,
        &cfg,
        &proxy,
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
        webview: first_wv,
    }];

    let mut active_id = first_id;

    // Create any remaining restored tabs sharing the SAME WebView2 environment.
    for (idx, u) in initial_urls.iter().enumerate().skip(1) {
        let tid = next_tab_id;
        next_tab_id += 1;
        let vis = idx == initial_active_idx;
        if let Ok(wv) = build_tab_webview(
            tid,
            u,
            content_rect,
            vis,
            &window,
            &registry,
            &cfg,
            &proxy,
            None,
            None,
            #[cfg(windows)]
            Some(&tabs_vec[0].webview),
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
                webview: wv,
            });
        }
    }

    // 2. Build Shell Chrome WebView sharing the SAME WebView2 environment.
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
            .with_environment(tabs_vec[0].webview.environment())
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
    let tabs = Rc::new(RefCell::new(tabs_vec));
    let active_tab_id = Rc::new(RefCell::new(active_id));
    let next_id_cell = Rc::new(RefCell::new(next_tab_id));
    let latest_health = Rc::new(RefCell::new(initial_health));

    fn make_tab_dtos(tabs_ref: &[Tab], cfg_ref: &AppConfig) -> Vec<TabDto> {
        tabs_ref
            .iter()
            .map(|t| TabDto {
                id: t.id,
                url: t.url.clone(),
                title: t.title.clone(),
                loading: t.loading,
                proxied: cfg_ref.is_url_proxied(&t.url),
            })
            .collect()
    }

    fn sync_shell_tabs(tabs_ref: &[Tab], act_id: u64, cfg_ref: &AppConfig, shell_wv: &WebView) {
        let act = tabs_ref.iter().find(|t| t.id == act_id);
        let active_url = act.map(|t| t.url.as_str()).unwrap_or("");
        let active_proxied = cfg_ref.is_url_proxied(active_url);
        let payload = serde_json::json!({
            "tabs": make_tab_dtos(tabs_ref, cfg_ref),
            "active_tab_id": act_id,
            "active_url": active_url,
            "active_proxied": active_proxied,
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
            "dock_pinned": cfg_ref.dock_pinned,
            "dock_apps": cfg_ref.dock_apps,
            "quick_links": cfg_ref.quick_links,
            "history": cfg_ref.history,
        });
        if let Ok(json) = serde_json::to_string(&data) {
            eval_shell_call(shell_wv, "updateDock", &json);
        }
    }

    fn push_home_state_to_tab(
        tab: &Tab,
        cfg_ref: &AppConfig,
        health_ref: &ProxyHealth,
        reg: &ModuleRegistry,
    ) {
        if !is_home_url(&tab.url) {
            return;
        }
        let payload = HomeStatePayload {
            proxy_mode: cfg_ref.proxy_mode.as_str(),
            socks5_proxy: &cfg_ref.socks5_proxy,
            http_proxy: &cfg_ref.http_proxy,
            proxy_bypass: &cfg_ref.proxy_bypass,
            proxy_domains: &cfg_ref.proxy_domains,
            search_engine: &cfg_ref.search_engine,
            dock_pinned: cfg_ref.dock_pinned,
            yt_clean: cfg_ref.is_module_enabled("youtube_clean", true),
            theme_css: reg.shell_theme_css(cfg_ref),
            dock_apps: &cfg_ref.dock_apps,
            quick_links: &cfg_ref.quick_links,
            history: &cfg_ref.history,
            proxy_health: health_ref,
        };
        if let Ok(json) = serde_json::to_string(&payload) {
            eval_home_call(&tab.webview, "setState", &json);
        }
    }

    fn push_home_state_all(
        tabs_ref: &[Tab],
        cfg_ref: &AppConfig,
        health_ref: &ProxyHealth,
        reg: &ModuleRegistry,
    ) {
        for t in tabs_ref {
            push_home_state_to_tab(t, cfg_ref, health_ref, reg);
        }
    }

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        let activate_tab = |target_id: u64,
                            tabs_list: &mut [Tab],
                            act_cell: &RefCell<u64>,
                            cfg_ref: &AppConfig,
                            win: &Window,
                            shell_wv: &WebView| {
            if !tabs_list.iter().any(|t| t.id == target_id) {
                return;
            }
            *act_cell.borrow_mut() = target_id;
            let (_, ct_rect) = calc_rects(win.inner_size(), win.scale_factor(), cfg_ref.dock_pinned);
            for t in tabs_list.iter() {
                let is_active = t.id == target_id;
                if is_active {
                    let _ = t.webview.set_bounds(ct_rect);
                    let _ = t.webview.set_visible(true);
                    #[cfg(windows)]
                    {
                        let lvl = if cfg_ref.low_memory_mode {
                            MemoryUsageLevel::Low
                        } else {
                            MemoryUsageLevel::Normal
                        };
                        let _ = t.webview.set_memory_usage_level(lvl);
                    }
                    let _ = t.webview.focus();
                    let title = if t.title.trim().is_empty() {
                        "Lemon Browser".to_string()
                    } else {
                        format!("{} — Lemon Browser", t.title)
                    };
                    win.set_title(&title);
                } else {
                    let _ = t.webview.set_visible(false);
                    #[cfg(windows)]
                    let _ = t.webview.set_memory_usage_level(MemoryUsageLevel::Low);
                }
            }
            sync_shell_tabs(tabs_list, target_id, cfg_ref, shell_wv);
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
            let tid = {
                let mut n = next_cell.borrow_mut();
                let id = *n;
                *n += 1;
                id
            };
            let (_, ct_rect) = calc_rects(win.inner_size(), win.scale_factor(), cfg_ref.dock_pinned);
            if let Ok(wv) = build_tab_webview(
                tid,
                &url,
                ct_rect,
                activate,
                win,
                reg,
                cfg_ref,
                prx,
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
                    webview: wv,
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
            if list.len() <= 1 {
                if let Some(only) = list.first_mut() {
                    only.url = LEMON_HOME_URL.to_string();
                    only.title = "Станция".into();
                    let _ = only.webview.load_url(LEMON_HOME_URL);
                }
                let cur = *act_cell.borrow();
                sync_shell_tabs(&list, cur, cfg_ref, shell_wv);
                return;
            }
            let Some(pos) = list.iter().position(|t| t.id == target_id) else {
                return;
            };
            let was_active = *act_cell.borrow() == target_id;
            list.remove(pos);
            if was_active {
                let next_pos = pos.min(list.len().saturating_sub(1));
                let next_id = list[next_pos].id;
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
                        let _ = t.webview.set_bounds(ct_rect);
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
                        let _ = t.webview.set_bounds(ct_rect);
                    }
                }
                #[cfg(windows)]
                WindowEvent::Focused(focused) => {
                    let low_forced = state_cfg.borrow().low_memory_mode;
                    let list = tabs.borrow();
                    let act = *active_tab_id.borrow();
                    for t in list.iter() {
                        let level = if low_forced || !focused || t.id != act {
                            MemoryUsageLevel::Low
                        } else {
                            MemoryUsageLevel::Normal
                        };
                        let _ = t.webview.set_memory_usage_level(level);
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
                        } else {
                            title.clone()
                        };
                        if tab_id == *active_tab_id.borrow() {
                            should_update_win = true;
                        }
                        if !is_home_url(&t.url) && !title.trim().is_empty() {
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
                                eval_home_call(&t.webview, "setProxyHealth", &json);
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

                UserEvent::TabIpc { tab_id, body } => {
                    let Ok(val) = serde_json::from_str::<Value>(&body) else {
                        return;
                    };
                    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    match msg_type {
                        "content:url" => {
                            if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                                let mut list = tabs.borrow_mut();
                                if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                                    t.url = u.to_string();
                                }
                                let act = *active_tab_id.borrow();
                                sync_shell_tabs(&list, act, &state_cfg.borrow(), &shell_webview);
                            }
                        }

                        "content:focus_omnibox" => {
                            let _ = shell_webview.focus();
                            eval_shell_call(&shell_webview, "focusOmnibox", "");
                        }

                        "content:new_tab" => {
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
                                let list = tabs.borrow();
                                if let Some(t) = list.iter().find(|t| t.id == tab_id) {
                                    let _ = t.webview.load_url(&target);
                                }
                            }
                        }

                        "home:open_app" => {
                            if let Some(u) = val.get("url").and_then(|v| v.as_str()) {
                                if !u.trim().is_empty() {
                                    let target = registry.resolve_omnibox(u, &state_cfg.borrow());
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
                                            let _ = t.webview.load_url(&target);
                                        }
                                    }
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

                            let proxy_changed = {
                                let mut c = state_cfg.borrow_mut();
                                let old_mode = c.proxy_mode.clone();
                                let old_s5 = c.socks5_proxy.clone();
                                let old_ht = c.http_proxy.clone();
                                let old_domains = c.proxy_domains.clone();

                                c.proxy_mode = new_mode;
                                if !new_s5.is_empty() {
                                    c.socks5_proxy = new_s5;
                                }
                                if !new_ht.is_empty() {
                                    c.http_proxy = new_ht;
                                }
                                if !new_se.is_empty() {
                                    c.search_engine = new_se;
                                }
                                if let Some(d) = new_domains {
                                    c.proxy_domains = d;
                                }
                                if let Ok(mut guard) = shared_proxy_addrs.lock() {
                                    guard.0 = c.socks5_proxy.clone();
                                    guard.1 = c.http_proxy.clone();
                                }
                                let _ = c.save();
                                c.proxy_mode != old_mode
                                    || c.socks5_proxy != old_s5
                                    || c.http_proxy != old_ht
                                    || c.proxy_domains != old_domains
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
                                let _ = t.webview.set_bounds(ct_rect);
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
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            let active_url = list
                                .iter()
                                .find(|t| t.id == act)
                                .map(|t| t.url.as_str())
                                .unwrap_or(LEMON_HOME_URL);
                            let payload = ShellInitPayload {
                                active_url,
                                active_tab_id: act,
                                active_proxied: c.is_url_proxied(active_url),
                                tabs: make_tab_dtos(&list, &c),
                                proxy_mode: c.proxy_mode.as_str(),
                                socks5_proxy: &c.socks5_proxy,
                                http_proxy: &c.http_proxy,
                                low_memory_mode: c.low_memory_mode,
                                dock_pinned: c.dock_pinned,
                                theme_css: registry.shell_theme_css(&c),
                                modules: registry.list_states(&c),
                                dock_apps: &c.dock_apps,
                                quick_links: &c.quick_links,
                                history: &c.history,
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
                                let _ = t.webview.set_bounds(ct_rect);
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
                            let url = val.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
                            let new_tab = val
                                .get("new_tab")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if url.is_empty() {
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
                                if new_tab {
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
                                        let _ = t.webview.load_url(&target);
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
                                    eval_home_call(&t.webview, "openProxyModal", "");
                                    return;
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
                                let list = tabs.borrow();
                                let act = *active_tab_id.borrow();
                                if let Some(t) = list.iter().find(|t| t.id == act) {
                                    let _ = t.webview.load_url(&target);
                                    let _ = t.webview.focus();
                                }
                            }
                        }

                        "nav:back" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                let _ = t.webview.evaluate_script("history.back();");
                            }
                        }
                        "nav:forward" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                let _ = t.webview.evaluate_script("history.forward();");
                            }
                        }
                        "nav:reload" => {
                            let list = tabs.borrow();
                            let act = *active_tab_id.borrow();
                            if let Some(t) = list.iter().find(|t| t.id == act) {
                                let _ = t.webview.evaluate_script("location.reload();");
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
                                    let level = if enabled || t.id != act {
                                        MemoryUsageLevel::Low
                                    } else {
                                        MemoryUsageLevel::Normal
                                    };
                                    let _ = t.webview.set_memory_usage_level(level);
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
                                        let _ = t.webview.evaluate_script(&script);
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
                                            let _ = t.webview.load_url(&url);
                                        }
                                    }
                                    ModuleAction::EvalContent(js) => {
                                        let list = tabs.borrow();
                                        let act = *active_tab_id.borrow();
                                        if let Some(t) = list.iter().find(|t| t.id == act) {
                                            let _ = t.webview.evaluate_script(&js);
                                        }
                                    }
                                    ModuleAction::EvalShell(js) => {
                                        let _ = shell_webview.evaluate_script(&js);
                                    }
                                    ModuleAction::ApplyThemeCss(css) => {
                                        if let Ok(json_css) = serde_json::to_string(&css) {
                                            eval_shell_call(&shell_webview, "applyTheme", &json_css);
                                            for t in tabs.borrow().iter() {
                                                if is_home_url(&t.url) {
                                                    eval_home_call(
                                                        &t.webview,
                                                        "applyTheme",
                                                        &json_css,
                                                    );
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
