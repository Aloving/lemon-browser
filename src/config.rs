use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LEMON_HOME_URL: &str = "http://lemon.localhost/home";
pub const LEMON_SETTINGS_URL: &str = "http://lemon.localhost/home#proxy";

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
        },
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
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub proxy_mode: ProxyMode,
    pub socks5_proxy: String,
    pub http_proxy: String,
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
    pub window_width: u32,
    pub window_height: u32,
    pub modules: HashMap<String, bool>,
    pub dock_apps: Vec<DockApp>,
    pub quick_links: Vec<QuickLink>,
    pub history: Vec<HistoryEntry>,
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
            proxy_bypass: "localhost;127.0.0.1;lemon.localhost;*.localhost".to_string(),
            proxy_domains: default_proxy_domains(),
            home_url: LEMON_HOME_URL.to_string(),
            last_url: None,
            restore_tabs: vec![],
            restore_active_tab: 0,
            search_engine: "https://www.google.com/search?q={query}".to_string(),
            theme: "lemon-dark".to_string(),
            low_memory_mode: false,
            dock_pinned: true,
            window_width: 1320,
            window_height: 840,
            modules,
            dock_apps: default_dock_apps(),
            quick_links: vec![],
            history: vec![],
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

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                if cfg.dock_apps.is_empty() {
                    cfg.dock_apps = default_dock_apps();
                }
                if cfg.proxy_domains.is_empty() {
                    cfg.proxy_domains = default_proxy_domains();
                }
                if !cfg.proxy_bypass.contains("lemon.localhost") {
                    if !cfg.proxy_bypass.is_empty() {
                        cfg.proxy_bypass.push(';');
                    }
                    cfg.proxy_bypass.push_str("lemon.localhost;*.localhost");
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
        let mut args = vec![
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter".to_string(),
            "--disable-background-networking".to_string(),
            "--disable-sync".to_string(),
            "--disable-component-update".to_string(),
            "--no-first-run".to_string(),
            "--autoplay-policy=no-user-gesture-required".to_string(),
        ];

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

    pub fn ensure_profile_dir() -> PathBuf {
        let dir = Self::profile_dir();
        let _ = fs::create_dir_all(&dir);
        dir
    }
}
