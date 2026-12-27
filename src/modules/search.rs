use crate::config::AppConfig;
use crate::modules::{BrowserModule, ModuleCategory, ModuleMeta};

/// Smart Omnibox & Search module.
/// Resolves URLs, quick prefixes (`yt <query>`, `g <query>`, `ddg <query>`),
/// and falls back to the configured search engine.
pub struct SearchModule;

fn encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn looks_like_url(input: &str) -> bool {
    if input.contains(' ') {
        return false;
    }
    if input.starts_with("http://")
        || input.starts_with("https://")
        || input.starts_with("about:")
        || input.starts_with("file://")
    {
        return true;
    }
    if input.starts_with("localhost") || input.starts_with("127.0.0.1") {
        return true;
    }
    // Simple domain heuristic: has a dot and no leading/trailing dot
    if let Some((host, _)) = input.split_once('/').or(Some((input, ""))) {
        if host.contains('.') && !host.starts_with('.') && !host.ends_with('.') {
            return true;
        }
    }
    false
}

impl BrowserModule for SearchModule {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "search",
            name: "Omnibox Search",
            short_label: "Search",
            description: "Resolves URLs, yt/g/ddg shortcuts, and search queries from the address bar",
            category: ModuleCategory::Shell,
            default_enabled: true,
            toolbar_toggle: false,
        }
    }

    fn resolve_omnibox(&self, input: &str, config: &AppConfig) -> Option<String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Some(crate::config::LEMON_HOME_URL.to_string());
        }

        // Internal Lemon Desktop / Workstation URLs
        match trimmed.to_ascii_lowercase().as_str() {
            "lemon://home" | "lemon://workstation" | "lemon://start" | "home" => {
                return Some(crate::config::LEMON_HOME_URL.to_string());
            }
            "lemon://proxy" | "lemon://settings" => {
                return Some(crate::config::LEMON_SETTINGS_URL.to_string());
            }
            _ => {}
        }

        // Quick command prefixes (easy to extend with `ai ` or `board ` in future modules!)
        if let Some(rest) = trimmed.strip_prefix("yt ") {
            return Some(format!(
                "https://www.youtube.com/results?search_query={}",
                encode_query(rest.trim())
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("g ") {
            return Some(format!(
                "https://www.google.com/search?q={}",
                encode_query(rest.trim())
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("ya ") {
            return Some(format!(
                "https://yandex.ru/search/?text={}",
                encode_query(rest.trim())
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("ddg ") {
            return Some(format!(
                "https://duckduckgo.com/?q={}",
                encode_query(rest.trim())
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("p ") {
            return Some(format!(
                "https://www.perplexity.ai/search?q={}",
                encode_query(rest.trim())
            ));
        }

        if looks_like_url(trimmed) {
            if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("about:")
                || trimmed.starts_with("file://")
            {
                return Some(trimmed.to_string());
            }
            if trimmed.starts_with("localhost") || trimmed.starts_with("127.0.0.1") {
                return Some(format!("http://{}", trimmed));
            }
            return Some(format!("https://{}", trimmed));
        }

        let encoded = encode_query(trimmed);
        Some(config.search_engine.replace("{query}", &encoded))
    }
}
