use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LEMON_HOME_URL: &str = "http://lemon.localhost/home";
pub const LEMON_SETTINGS_URL: &str = "http://lemon.localhost/home#proxy";
pub const GEMINI_HOME_URL: &str = "https://gemini.google.com/app";
pub const DEFAULT_GEMINI_PROXY: &str = "127.0.0.1:20808";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    Smart,
    Socks5,
    Http,
    Direct,
}

impl ProxyMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProxyMode::Smart => "smart",
            ProxyMode::Socks5 => "socks5",
            ProxyMode::Http => "http",
            ProxyMode::Direct => "direct",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "socks5" | "socks" => ProxyMode::Socks5,
            "http" | "https" => ProxyMode::Http,
            "direct" | "none" | "off" => ProxyMode::Direct,
            _ => ProxyMode::Smart,
        }
    }
}

/// A quick-access app widget / dock tile (inspired by lemon-dock).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockApp {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub url: String,
    #[serde(default)]
    pub use_proxy: bool,
    #[serde(default)]
    pub pinned_dock: bool,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default = "default_kind")]
    pub kind: String, // "url" | "macro" (future)
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub proxy_profile: Option<String>, // None = default proxy, Some("gemini") = isolated :20808
}

fn default_category() -> String {
    "workspace".to_string()
}

fn default_kind() -> String {
    "url".to_string()
}

/// Fast pinned cross-project link or future macro entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickLink {
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(default = "default_link_icon")]
    pub icon: String,
    #[serde(default = "default_link_kind")]
    pub kind: String, // "link" | "macro"
}

fn default_link_icon() -> String {
    "🔗".to_string()
}

fn default_link_kind() -> String {
    "link".to_string()
}

/// Lightweight history item for instant omnibox autocomplete (no SQLite overhead).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visited_at: u64,
}

/// Local desktop application, proxy service, or custom script (.exe / .bat / .cmd).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemApp {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub short_label: String,
    #[serde(default = "default_sys_kind")]
    pub kind: String, // "app" | "proxy" | "script"
    pub path: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default)]
    pub icon_path: Option<String>,
    #[serde(default = "default_sys_icon")]
    pub fallback_icon: String,
    #[serde(default)]
    pub process_name: Option<String>,
    #[serde(default)]
    pub process_path_contains: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default = "default_true")]
    pub show_in_header: bool,
    #[serde(default = "default_sys_category")]
    pub category: String, // "proxy" | "agy" | "tool"
    #[serde(default)]
    pub badge: Option<String>,
}

fn default_sys_kind() -> String {
    "app".to_string()
}

fn default_sys_icon() -> String {
    "⚡".to_string()
}

fn default_sys_category() -> String {
    "tool".to_string()
}

fn default_true() -> bool {
    true
}

/// Quick-launch macro running multiple SystemApps/scripts in order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchMacro {
    pub id: String,
    pub name: String,
    #[serde(default = "default_macro_icon")]
    pub icon: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub app_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub skip_running: bool,
    #[serde(default = "default_macro_delay")]
    pub delay_ms: u64,
    #[serde(default)]
    pub pinned_header: bool,
}

fn default_macro_icon() -> String {
    "⚡".to_string()
}

fn default_macro_delay() -> u64 {
    700
}

pub fn default_system_apps() -> Vec<SystemApp> {
    let xray_dir = r"C:\Users\Ilege\OneDrive\Рабочий стол\xray";
    let agy_exe = r"C:\Users\Ilege\AppData\Local\Programs\antigravity\Antigravity.exe";
    vec![
        SystemApp {
            id: "happ".into(),
            name: "Happ".into(),
            short_label: "Happ".into(),
            kind: "proxy".into(),
            path: r"C:\Program Files\FlyFrogLLC\Happ\Happ.exe".into(),
            args: vec![],
            working_dir: Some(r"C:\Program Files\FlyFrogLLC\Happ".into()),
            icon_path: Some(r"C:\Program Files\FlyFrogLLC\Happ\Happ.exe".into()),
            fallback_icon: "🛡️".into(),
            process_name: Some("Happ.exe".into()),
            process_path_contains: None,
            port: Some(10808),
            show_in_header: true,
            category: "proxy".into(),
            badge: None,
        },
        SystemApp {
            id: "proxy302".into(),
            name: "Proxy302".into(),
            short_label: "302".into(),
            kind: "proxy".into(),
            path: r"C:\Users\Ilege\AppData\Local\Programs\Proxy302Client\Proxy302Client.exe".into(),
            args: vec![],
            working_dir: Some(r"C:\Users\Ilege\AppData\Local\Programs\Proxy302Client".into()),
            icon_path: Some(
                r"C:\Users\Ilege\AppData\Local\Programs\Proxy302Client\Proxy302Client.ico".into(),
            ),
            fallback_icon: "🌐".into(),
            process_name: Some("Proxy302Client.exe".into()),
            process_path_contains: None,
            port: None,
            show_in_header: true,
            category: "proxy".into(),
            badge: None,
        },
        SystemApp {
            id: "xray-20808".into(),
            name: "Xray :20808".into(),
            short_label: "20808".into(),
            kind: "proxy".into(),
            path: format!(r"{}\start_proxy_20808.bat", xray_dir),
            args: vec![],
            working_dir: Some(xray_dir.into()),
            icon_path: Some(format!(r"{}\xray.exe", xray_dir)),
            fallback_icon: "📡".into(),
            process_name: Some("xray.exe".into()),
            process_path_contains: Some(r"рабочий стол\xray".into()),
            port: Some(20808),
            show_in_header: true,
            category: "proxy".into(),
            badge: Some("20808".into()),
        },
        SystemApp {
            id: "agy-20808".into(),
            name: "AGY (:20808)".into(),
            short_label: "AGY".into(),
            kind: "script".into(),
            path: format!(r"{}\agy.bat", xray_dir),
            args: vec![],
            working_dir: Some(xray_dir.into()),
            icon_path: Some(agy_exe.into()),
            fallback_icon: "🚀".into(),
            process_name: Some("Antigravity.exe".into()),
            process_path_contains: None,
            port: None,
            show_in_header: true,
            category: "agy".into(),
            badge: Some("20808".into()),
        },
        SystemApp {
            id: "agy-happ".into(),
            name: "AGY (Happ)".into(),
            short_label: "AGY·H".into(),
            kind: "script".into(),
            path: format!(r"{}\agy_happ.bat", xray_dir),
            args: vec![],
            working_dir: Some(xray_dir.into()),
            icon_path: Some(agy_exe.into()),
            fallback_icon: "🚀".into(),
            process_name: Some("Antigravity.exe".into()),
            process_path_contains: None,
            port: None,
            show_in_header: true,
            category: "agy".into(),
            badge: Some("H".into()),
        },
        SystemApp {
            id: "agy-socks5".into(),
            name: "AGY (SOCKS5)".into(),
            short_label: "AGY·S5".into(),
            kind: "script".into(),
            path: format!(r"{}\agy_socks5.bat", xray_dir),
            args: vec![],
            working_dir: Some(xray_dir.into()),
            icon_path: Some(agy_exe.into()),
            fallback_icon: "🚀".into(),
            process_name: Some("Antigravity.exe".into()),
            process_path_contains: None,
            port: None,
            show_in_header: true,
            category: "agy".into(),
            badge: Some("S5".into()),
        },
    ]
}

pub fn default_launch_macros() -> Vec<LaunchMacro> {
    vec![
        LaunchMacro {
            id: "quick-start".into(),
            name: "Быстрый запуск".into(),
            icon: "⚡".into(),
            description: "Запускает Happ, Xray :20808 и AGY (:20808), пропуская уже активные".into(),
            app_ids: vec!["happ".into(), "xray-20808".into(), "agy-20808".into()],
            skip_running: true,
            delay_ms: 800,
            pinned_header: true,
        },
        LaunchMacro {
            id: "proxies-all".into(),
            name: "Все прокси".into(),
            icon: "🛡".into(),
            description: "Поднимает Happ, Xray :20808 и Proxy302".into(),
            app_ids: vec!["happ".into(), "xray-20808".into(), "proxy302".into()],
            skip_running: true,
            delay_ms: 400,
            pinned_header: false,
        },
        LaunchMacro {
            id: "happ-agy".into(),
            name: "Happ + AGY".into(),
            icon: "🚀".into(),
            description: "Запускает Happ и AGY через шлюз Happ (:10808/10809)".into(),
            app_ids: vec!["happ".into(), "agy-happ".into()],
            skip_running: true,
            delay_ms: 800,
            pinned_header: false,
        },
    ]
}

pub fn default_proxy_domains() -> Vec<String> {
    [
        "youtube.com",
        "youtu.be",
        "googlevideo.com",
        "ytimg.com",
        "ggpht.com",
        "youtubei.googleapis.com",
        "discord.com",
        "discord.gg",
        "discordapp.com",
        "discordapp.net",
        "instagram.com",
        "cdninstagram.com",
        "x.com",
        "twitter.com",
        "twimg.com",
        "chatgpt.com",
        "openai.com",
        "claude.ai",
        "gemini.google.com",
        "medium.com",
        "rutracker.org",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub fn default_gemini_dock_app() -> DockApp {
    DockApp {
        id: "gemini".into(),
        name: "Gemini".into(),
        icon: "✦".into(),
        url: GEMINI_HOME_URL.into(),
        use_proxy: true,
        pinned_dock: true,
        category: "ai".into(),
        kind: "url".into(),
        accent: Some("#6366f1".into()),
        proxy_profile: Some("gemini".into()),
    }
}

pub fn default_dock_apps() -> Vec<DockApp> {
    vec![
        DockApp {
            id: "youtube".into(),
            name: "YouTube".into(),
            icon: "▶".into(),
            url: "https://www.youtube.com".into(),
            use_proxy: true,
            pinned_dock: true,
            category: "media".into(),
            kind: "url".into(),
            accent: Some("#ff4757".into()),
            proxy_profile: None,
        },
        default_gemini_dock_app(),
        DockApp {
            id: "actions".into(),
            name: "Actions".into(),
            icon: "⚡".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: true,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#f59e0b".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "projectarium".into(),
            name: "Projectarium".into(),
            icon: "📊".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: true,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#38bdf8".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "feed-app".into(),
            name: "Feed App".into(),
            icon: "📰".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: true,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#94a3b8".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "tasks".into(),
            name: "Tasks".into(),
            icon: "✅".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: true,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#4ade80".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "admin-cms".into(),
            name: "Admin CMS".into(),
            icon: "🍋".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: true,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#f5d547".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "boards".into(),
            name: "Boards".into(),
            icon: "⏳".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: true,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#60a5fa".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "dna-ansi".into(),
            name: "Dna Ansi".into(),
            icon: "🧬".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: false,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#f472b6".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "heroes".into(),
            name: "Heroes".into(),
            icon: "🚀".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: false,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#fb7185".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "letyashiy".into(),
            name: "Летящий".into(),
            icon: "📒".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: false,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#facc15".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "sharing-board".into(),
            name: "Sharing Board".into(),
            icon: "📒".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: false,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#fde047".into()),
            proxy_profile: None,
        },
        DockApp {
            id: "media-hub".into(),
            name: "Media Hub".into(),
            icon: "🎞️".into(),
            url: "".into(),
            use_proxy: false,
            pinned_dock: false,
            category: "workspace".into(),
            kind: "url".into(),
            accent: Some("#818cf8".into()),
            proxy_profile: None,
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub proxy_mode: ProxyMode,
    pub socks5_proxy: String,
    pub http_proxy: String,
    pub gemini_proxy: String,
    pub proxy_bypass: String,
    pub proxy_domains: Vec<String>,
    pub home_url: String,
    pub last_url: Option<String>,
    pub restore_tabs: Vec<String>,
    pub restore_active_tab: usize,
    pub search_engine: String,
    pub theme: String,
    pub low_memory_mode: bool,
    pub dock_pinned: bool,
    #[serde(default = "default_true")]
    pub webrtc_protect: bool,
    #[serde(default = "default_true")]
    pub smartscreen_enabled: bool,
    #[serde(default = "default_true")]
    pub https_upgrades: bool,
    #[serde(default = "default_true")]
    pub strip_tracking_params: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub modules: HashMap<String, bool>,
    pub dock_apps: Vec<DockApp>,
    pub quick_links: Vec<QuickLink>,
    pub history: Vec<HistoryEntry>,
    pub system_apps: Vec<SystemApp>,
    pub launch_macros: Vec<LaunchMacro>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut modules = HashMap::new();
        modules.insert("youtube_clean".to_string(), true);
        modules.insert("search".to_string(), true);
        modules.insert("theme".to_string(), true);

        Self {
            proxy_mode: ProxyMode::Smart,
            socks5_proxy: "127.0.0.1:10808".to_string(),
            http_proxy: "127.0.0.1:10809".to_string(),
            gemini_proxy: DEFAULT_GEMINI_PROXY.to_string(),
            proxy_bypass: "localhost;127.0.0.1;lemon.localhost;*.localhost".to_string(),
            proxy_domains: default_proxy_domains(),
            home_url: LEMON_HOME_URL.to_string(),
            last_url: None,
            restore_tabs: vec![],
            restore_active_tab: 0,
            search_engine: "https://www.google.com/search?q={query}".to_string(),
            theme: "lemon-paper".to_string(),
            low_memory_mode: false,
            dock_pinned: true,
            webrtc_protect: true,
            smartscreen_enabled: true,
            https_upgrades: true,
            strip_tracking_params: true,
            window_width: 1320,
            window_height: 840,
            modules,
            dock_apps: default_dock_apps(),
            quick_links: vec![],
            history: vec![],
            system_apps: default_system_apps(),
            launch_macros: default_launch_macros(),
        }
    }
}

/// Extracts hostname from a URL string (e.g. `https://www.youtube.com/watch?v=1` -> `www.youtube.com`).
pub fn extract_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = host_port.split(':').next()?.trim().to_ascii_lowercase();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

/// Converts a host into a clean matching rule domain (`www.youtube.com` -> `youtube.com`).
pub fn normalize_domain_rule(host: &str) -> String {
    let h = host.trim().trim_start_matches('.').to_ascii_lowercase();
    h.strip_prefix("www.").unwrap_or(&h).to_string()
}

/// Strips common cross-site tracking query parameters (`utm_*`, `fbclid`, `gclid`, `yclid`, etc.)
/// from external HTTP(S) URLs while preserving fragments and all legitimate query parameters.
pub fn strip_tracking_query_params(url: &str) -> String {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return url.to_string();
    }
    if let Some(host) = extract_host(url) {
        if host == "localhost"
            || host == "127.0.0.1"
            || host == "lemon.localhost"
            || host.ends_with(".localhost")
        {
            return url.to_string();
        }
    }
    let Some((before_q, rest)) = url.split_once('?') else {
        return url.to_string();
    };
    let (query, frag) = match rest.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (rest, None),
    };

    let mut kept: Vec<&str> = Vec::new();
    let mut removed_any = false;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let key_lower = pair
            .split_once('=')
            .map(|(k, _)| k)
            .unwrap_or(pair)
            .to_ascii_lowercase();
        let is_tracker = key_lower.starts_with("utm_")
            || matches!(
                key_lower.as_str(),
                "fbclid"
                    | "gclid"
                    | "dclid"
                    | "gbraid"
                    | "wbraid"
                    | "yclid"
                    | "ysclid"
                    | "_openstat"
                    | "mc_cid"
                    | "mc_eid"
                    | "igshid"
                    | "msclkid"
                    | "ref_src"
                    | "ref_url"
            );
        if is_tracker {
            removed_any = true;
        } else {
            kept.push(pair);
        }
    }

    if !removed_any {
        return url.to_string();
    }

    let mut out = before_q.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

impl AppConfig {
    pub fn base_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn config_path() -> PathBuf {
        Self::base_dir().join("lemon-browser.json")
    }

    pub fn profile_dir() -> PathBuf {
        Self::base_dir().join("profile")
    }

    pub fn gemini_profile_dir() -> PathBuf {
        Self::base_dir().join("profile-gemini")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                let mut migrated = false;
                if cfg.dock_apps.is_empty() {
                    cfg.dock_apps = default_dock_apps();
                    migrated = true;
                } else if !cfg.dock_apps.iter().any(|a| {
                    a.id == "gemini"
                        || a.proxy_profile.as_deref() == Some("gemini")
                        || a.url.to_ascii_lowercase().contains("gemini.google.com")
                }) {
                    let insert_pos = cfg
                        .dock_apps
                        .iter()
                        .position(|a| a.id == "youtube")
                        .map(|i| i + 1)
                        .unwrap_or(0);
                    cfg.dock_apps.insert(insert_pos, default_gemini_dock_app());
                    migrated = true;
                }
                if cfg.gemini_proxy.trim().is_empty() {
                    cfg.gemini_proxy = DEFAULT_GEMINI_PROXY.to_string();
                    migrated = true;
                }
                if cfg.proxy_domains.is_empty() {
                    cfg.proxy_domains = default_proxy_domains();
                    migrated = true;
                }
                if cfg.system_apps.is_empty() {
                    cfg.system_apps = default_system_apps();
                    migrated = true;
                }
                if cfg.launch_macros.is_empty() {
                    cfg.launch_macros = default_launch_macros();
                    migrated = true;
                }
                if !cfg.proxy_bypass.contains("lemon.localhost") {
                    if !cfg.proxy_bypass.is_empty() {
                        cfg.proxy_bypass.push(';');
                    }
                    cfg.proxy_bypass.push_str("lemon.localhost;*.localhost");
                    migrated = true;
                }
                if migrated {
                    let _ = cfg.save();
                }
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())
    }

    pub fn is_module_enabled(&self, id: &str, default_val: bool) -> bool {
        self.modules.get(id).copied().unwrap_or(default_val)
    }

    pub fn set_module_enabled(&mut self, id: &str, enabled: bool) {
        self.modules.insert(id.to_string(), enabled);
    }

    pub fn matches_proxy_domain(&self, host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        self.proxy_domains.iter().any(|d| {
            let d = d.trim().trim_start_matches('.').to_ascii_lowercase();
            !d.is_empty() && (h == d || h.ends_with(&format!(".{}", d)))
        })
    }

    pub fn is_url_proxied(&self, url: &str) -> bool {
        let Some(host) = extract_host(url) else {
            return false;
        };
        if host == "localhost"
            || host == "127.0.0.1"
            || host == "lemon.localhost"
            || host.ends_with(".localhost")
        {
            return false;
        }
        match self.proxy_mode {
            ProxyMode::Smart => self.matches_proxy_domain(&host),
            ProxyMode::Socks5 | ProxyMode::Http => true,
            ProxyMode::Direct => false,
        }
    }

    /// Toggles a host's rule in `proxy_domains`. Returns `(domain, now_proxied)`.
    pub fn toggle_domain_proxy(&mut self, host: &str) -> (String, bool) {
        let h = host.to_ascii_lowercase();
        if self.matches_proxy_domain(&h) {
            self.proxy_domains.retain(|d| {
                let d = d.trim().trim_start_matches('.').to_ascii_lowercase();
                !(h == d || h.ends_with(&format!(".{}", d)))
            });
            (normalize_domain_rule(&h), false)
        } else {
            let rule = normalize_domain_rule(&h);
            if !rule.is_empty() {
                self.proxy_domains.push(rule.clone());
            }
            (rule, true)
        }
    }

    pub fn record_history(&mut self, url: &str, title: &str) {
        if url.starts_with("http://lemon.localhost")
            || url.starts_with("lemon://")
            || url == "about:blank"
            || (!url.starts_with("http://") && !url.starts_with("https://"))
        {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let clean_title = if title.trim().is_empty() {
            extract_host(url).unwrap_or_else(|| url.to_string())
        } else {
            title.trim().to_string()
        };
        self.history.retain(|h| h.url != url);
        self.history.insert(
            0,
            HistoryEntry {
                url: url.to_string(),
                title: clean_title,
                visited_at: now,
            },
        );
        if self.history.len() > 120 {
            self.history.truncate(120);
        }
    }

    pub fn browser_args(&self, pac_url: Option<&str>) -> String {
        let mut disabled_features = vec![
            "msWebOOUI",
            "msPdfOOUI",
            "Translate",
            "OptimizationHints",
            "MediaRouter",
            "PrivacySandboxSettings4",
            "Topics",
            "Fledge",
            "AttributionReporting",
            "InterestFeedContentSuggestions",
            "AutofillServerCommunication",
        ];
        if !self.smartscreen_enabled {
            disabled_features.push("msSmartScreenProtection");
        }

        let mut args = vec![
            format!("--disable-features={}", disabled_features.join(",")),
            "--disable-background-networking".to_string(),
            "--disable-sync".to_string(),
            "--disable-component-update".to_string(),
            "--disable-domain-reliability".to_string(),
            "--disable-pings".to_string(),
            "--dns-prefetch-disable".to_string(),
            "--no-first-run".to_string(),
            "--autoplay-policy=no-user-gesture-required".to_string(),
        ];

        if self.https_upgrades {
            args.push("--enable-features=HttpsUpgrades".to_string());
        }

        if self.webrtc_protect {
            args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
        }

        match self.proxy_mode {
            ProxyMode::Smart => {
                if let Some(pac) = pac_url {
                    args.push(format!("--proxy-pac-url={}", pac));
                }
            }
            ProxyMode::Socks5 => {
                args.push(format!("--proxy-server=socks5://{}", self.socks5_proxy));
                if !self.proxy_bypass.is_empty() {
                    args.push(format!("--proxy-bypass-list={}", self.proxy_bypass));
                }
            }
            ProxyMode::Http => {
                args.push(format!("--proxy-server=http://{}", self.http_proxy));
                if !self.proxy_bypass.is_empty() {
                    args.push(format!("--proxy-bypass-list={}", self.proxy_bypass));
                }
            }
            ProxyMode::Direct => {
                args.push("--no-proxy-server".to_string());
            }
        }

        args.join(" ")
    }

    pub fn gemini_browser_args(&self) -> String {
        let mut disabled_features = vec![
            "msWebOOUI",
            "msPdfOOUI",
            "Translate",
            "OptimizationHints",
            "MediaRouter",
            "PrivacySandboxSettings4",
            "Topics",
            "Fledge",
            "AttributionReporting",
            "InterestFeedContentSuggestions",
            "AutofillServerCommunication",
        ];
        if !self.smartscreen_enabled {
            disabled_features.push("msSmartScreenProtection");
        }

        let mut args = vec![
            format!("--disable-features={}", disabled_features.join(",")),
            "--disable-background-networking".to_string(),
            "--disable-sync".to_string(),
            "--disable-component-update".to_string(),
            "--disable-domain-reliability".to_string(),
            "--disable-pings".to_string(),
            "--dns-prefetch-disable".to_string(),
            "--no-first-run".to_string(),
        ];

        if self.https_upgrades {
            args.push("--enable-features=HttpsUpgrades".to_string());
        }

        if self.webrtc_protect {
            args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
        }

        let raw = self.gemini_proxy.trim();
        let proxy_val = if raw.is_empty() {
            format!("http://{}", DEFAULT_GEMINI_PROXY)
        } else if raw.contains("://") {
            raw.to_string()
        } else {
            format!("http://{}", raw)
        };
        args.push(format!("--proxy-server={}", proxy_val));
        if !self.proxy_bypass.is_empty() {
            args.push(format!("--proxy-bypass-list={}", self.proxy_bypass));
        }

        args.join(" ")
    }

    pub fn ensure_profile_dir() -> PathBuf {
        let dir = Self::profile_dir();
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub fn ensure_gemini_profile_dir() -> PathBuf {
        let dir = Self::gemini_profile_dir();
        let _ = fs::create_dir_all(&dir);
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tracking_params_but_preserves_legitimate_and_localhost() {
        assert_eq!(
            strip_tracking_query_params(
                "https://example.com/page?id=42&utm_source=tg&fbclid=abc&tab=1#sec"
            ),
            "https://example.com/page?id=42&tab=1#sec"
        );
        assert_eq!(
            strip_tracking_query_params("https://example.com/page?utm_campaign=x&gclid=1"),
            "https://example.com/page"
        );
        assert_eq!(
            strip_tracking_query_params("http://127.0.0.1:3000/test?utm_source=keep"),
            "http://127.0.0.1:3000/test?utm_source=keep"
        );
    }

    #[test]
    fn browser_args_respect_security_flags() {
        let mut cfg = AppConfig::default();
        let args = cfg.browser_args(None);
        assert!(args.contains("--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
        assert!(args.contains("--enable-features=HttpsUpgrades"));
        assert!(args.contains("--disable-pings"));
        assert!(args.contains("--dns-prefetch-disable"));
        assert!(!args.contains("msSmartScreenProtection"));

        cfg.webrtc_protect = false;
        cfg.smartscreen_enabled = false;
        cfg.https_upgrades = false;
        let args2 = cfg.browser_args(None);
        assert!(!args2.contains("force-webrtc-ip-handling-policy"));
        assert!(!args2.contains("HttpsUpgrades"));
        assert!(args2.contains("msSmartScreenProtection"));
    }
}
