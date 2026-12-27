use crate::config::AppConfig;
use crate::modules::{BrowserModule, ModuleAction, ModuleCategory, ModuleMeta};
use serde_json::Value;

/// Theme module providing CSS variable packs for the Shell UI
/// (and future AI / lemon-boards panels).
pub struct ThemeModule;

const THEMES: [&str; 3] = ["lemon-dark", "minimal-dark", "light"];

pub fn theme_css_for(name: &str) -> String {
    match name {
        "minimal-dark" => r#"
            --bg: #141416;
            --surface: #1e1e22;
            --surface-hover: #2a2a30;
            --border: #2f2f36;
            --text: #ededf0;
            --muted: #8b8b96;
            --accent: #6ea8fe;
            --accent-text: #0f172a;
            --ok: #4ade80;
            --warn: #fbbf24;
        "#
        .to_string(),
        "light" => r#"
            --bg: #f5f5f3;
            --surface: #ffffff;
            --surface-hover: #ecece8;
            --border: #dcdcd6;
            --text: #1c1c1e;
            --muted: #686870;
            --accent: #eab308;
            --accent-text: #18181b;
            --ok: #16a34a;
            --warn: #d97706;
        "#
        .to_string(),
        // Default: "lemon-dark"
        _ => r#"
            --bg: #131311;
            --surface: #1d1d19;
            --surface-hover: #292922;
            --border: #323228;
            --text: #f3f3ea;
            --muted: #9b9b88;
            --accent: #f5d547;
            --accent-text: #161610;
            --ok: #7ce38b;
            --warn: #f5b947;
        "#
        .to_string(),
    }
}

impl BrowserModule for ThemeModule {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "theme",
            name: "Themes",
            short_label: "Theme",
            description: "Switchable visual themes (Lemon Dark / Minimal Dark / Light)",
            category: ModuleCategory::Shell,
            default_enabled: true,
            toolbar_toggle: false,
        }
    }

    fn shell_theme_css(&self, config: &AppConfig) -> Option<String> {
        Some(theme_css_for(&config.theme))
    }

    fn handle_command(&self, cmd: &str, _payload: &Value, config: &mut AppConfig) -> ModuleAction {
        if cmd == "theme:cycle" {
            let idx = THEMES
                .iter()
                .position(|&t| t == config.theme)
                .unwrap_or(0);
            let next = THEMES[(idx + 1) % THEMES.len()];
            config.theme = next.to_string();
            let _ = config.save();
            return ModuleAction::ApplyThemeCss(theme_css_for(next));
        }
        ModuleAction::Unhandled
    }
}
