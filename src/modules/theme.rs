use crate::config::AppConfig;
use crate::modules::{BrowserModule, ModuleAction, ModuleCategory, ModuleMeta};
use serde_json::Value;

/// Theme module providing 4 curated tactile CSS variable palettes synced across
/// the Shell chrome, Quick Dock, and Workstation Start Desktop:
/// - `lemon-paper`: Antigravity-inspired porcelain light with tactile machined edges & soft graphite ink
/// - `lemon-quick`: Sleek dark-slate glass inspired by lemon-dock / lemon-quick
/// - `citrus-velvet`: Warm espresso-obsidian + honey-lemon + sage leaf
/// - `nordic-yuzu`: Calm midnight blue-slate + pastel yuzu + ice-mint
pub struct ThemeModule;

pub const THEMES: [&str; 4] = [
    "lemon-paper",
    "lemon-quick",
    "citrus-velvet",
    "nordic-yuzu",
];

pub fn normalize_theme_name(name: &str) -> &'static str {
    match name {
        "lemon-paper" | "light" | "antigravity" => "lemon-paper",
        "citrus-velvet" | "lemon-dark" => "citrus-velvet",
        "nordic-yuzu" | "minimal-dark" => "nordic-yuzu",
        _ => "lemon-quick",
    }
}

pub fn theme_css_for(name: &str) -> String {
    match normalize_theme_name(name) {
        // Star Showcase: Antigravity-inspired porcelain light + tactile ceramic keycap edges
        "lemon-paper" => r#"
            --bg: #f6f7f9;
            --bg-elevated: #eef0f4;
            --tab-bar: #eceef2;
            --surface: #ffffff;
            --surface-soft: #f2f4f7;
            --surface-glass: rgba(255, 255, 255, 0.92);
            --surface-hover: #fbfcfd;
            --border: rgba(20, 24, 34, 0.11);
            --border-bottom: rgba(20, 24, 34, 0.21);
            --border-hover: rgba(20, 24, 34, 0.24);
            --border-strong: rgba(202, 138, 4, 0.48);
            --inset-highlight: rgba(255, 255, 255, 0.96);
            --tactile-ledge: 0 2px 0 rgba(20, 24, 34, 0.08), 0 6px 16px -6px rgba(20, 24, 34, 0.10);
            --tactile-ledge-hover: 0 3px 0 rgba(20, 24, 34, 0.11), 0 10px 22px -8px rgba(20, 24, 34, 0.14);
            --tactile-pressed: inset 0 1px 2px rgba(20, 24, 34, 0.12), 0 0 0 rgba(0, 0, 0, 0);
            --card-shadow: 0 2px 0 rgba(20, 24, 34, 0.06), 0 10px 28px -12px rgba(20, 24, 34, 0.11);
            --text: #17191f;
            --text-secondary: #434854;
            --muted: #767d8c;
            --accent: #ca8a04;
            --accent-soft: rgba(234, 179, 8, 0.14);
            --accent-2: #16a34a;
            --accent-text: #ffffff;
            --ok: #15803d;
            --ok-soft: rgba(22, 163, 74, 0.10);
            --warn: #b45309;
            --warn-soft: rgba(217, 119, 6, 0.10);
            --danger: #be123c;
            --danger-soft: rgba(225, 29, 72, 0.09);
            --glow-1: rgba(234, 179, 8, 0.09);
            --glow-2: rgba(22, 163, 74, 0.05);
            --dot-grid: rgba(20, 24, 34, 0.055);
            --select-bg: #ffffff;
            --select-fg: #17191f;
        "#
        .to_string(),

        "citrus-velvet" => r#"
            --bg: #12110e;
            --bg-elevated: #181612;
            --tab-bar: #0c0b09;
            --surface: #1d1a15;
            --surface-soft: #171410;
            --surface-glass: rgba(29, 26, 21, 0.88);
            --surface-hover: #26221b;
            --border: rgba(245, 204, 66, 0.13);
            --border-bottom: rgba(0, 0, 0, 0.55);
            --border-hover: rgba(245, 204, 66, 0.30);
            --border-strong: rgba(245, 204, 66, 0.42);
            --inset-highlight: rgba(255, 250, 230, 0.07);
            --tactile-ledge: 0 2px 0 rgba(0, 0, 0, 0.45), 0 6px 16px -6px rgba(0, 0, 0, 0.42);
            --tactile-ledge-hover: 0 3px 0 rgba(0, 0, 0, 0.55), 0 10px 22px -6px rgba(0, 0, 0, 0.52);
            --tactile-pressed: inset 0 2px 4px rgba(0, 0, 0, 0.45), 0 0 0 rgba(0, 0, 0, 0);
            --card-shadow: 0 2px 0 rgba(0, 0, 0, 0.42), 0 14px 34px -12px rgba(0, 0, 0, 0.48);
            --text: #f5f2e8;
            --text-secondary: #c9c1ae;
            --muted: #8f8775;
            --accent: #f5cc42;
            --accent-soft: rgba(245, 204, 66, 0.14);
            --accent-2: #6ee7a0;
            --accent-text: #17140d;
            --ok: #6ee7a0;
            --ok-soft: rgba(110, 231, 160, 0.12);
            --warn: #f5b947;
            --warn-soft: rgba(245, 185, 71, 0.12);
            --danger: #fb7185;
            --danger-soft: rgba(251, 113, 133, 0.12);
            --glow-1: rgba(245, 204, 66, 0.11);
            --glow-2: rgba(110, 231, 160, 0.06);
            --dot-grid: rgba(246, 244, 235, 0.04);
            --select-bg: #1d1a15;
            --select-fg: #f5f2e8;
        "#
        .to_string(),

        "nordic-yuzu" => r#"
            --bg: #0e131c;
            --bg-elevated: #131a26;
            --tab-bar: #090d14;
            --surface: #182130;
            --surface-soft: #131b28;
            --surface-glass: rgba(24, 33, 48, 0.86);
            --surface-hover: #202c3f;
            --border: rgba(148, 179, 224, 0.15);
            --border-bottom: rgba(3, 6, 12, 0.58);
            --border-hover: rgba(148, 179, 224, 0.30);
            --border-strong: rgba(253, 224, 104, 0.40);
            --inset-highlight: rgba(237, 242, 249, 0.07);
            --tactile-ledge: 0 2px 0 rgba(3, 6, 12, 0.48), 0 6px 16px -6px rgba(3, 6, 12, 0.45);
            --tactile-ledge-hover: 0 3px 0 rgba(3, 6, 12, 0.58), 0 10px 22px -6px rgba(3, 6, 12, 0.55);
            --tactile-pressed: inset 0 2px 4px rgba(3, 6, 12, 0.45), 0 0 0 rgba(0, 0, 0, 0);
            --card-shadow: 0 2px 0 rgba(3, 6, 12, 0.45), 0 14px 34px -12px rgba(3, 6, 12, 0.52);
            --text: #edf2f9;
            --text-secondary: #bcc8dc;
            --muted: #8293ae;
            --accent: #fde068;
            --accent-soft: rgba(253, 224, 104, 0.14);
            --accent-2: #5eead4;
            --accent-text: #0f1623;
            --ok: #5eead4;
            --ok-soft: rgba(94, 234, 212, 0.12);
            --warn: #fbbf24;
            --warn-soft: rgba(251, 191, 36, 0.12);
            --danger: #fb7185;
            --danger-soft: rgba(251, 113, 133, 0.12);
            --glow-1: rgba(94, 234, 212, 0.09);
            --glow-2: rgba(253, 224, 104, 0.08);
            --dot-grid: rgba(237, 242, 249, 0.04);
            --select-bg: #182130;
            --select-fg: #edf2f9;
        "#
        .to_string(),

        // "lemon-quick"
        _ => r#"
            --bg: #0f1218;
            --bg-elevated: #141820;
            --tab-bar: #0a0c10;
            --surface: #1a1f28;
            --surface-soft: #141921;
            --surface-glass: rgba(26, 31, 40, 0.86);
            --surface-hover: #232a36;
            --border: rgba(255, 255, 255, 0.095);
            --border-bottom: rgba(0, 0, 0, 0.55);
            --border-hover: rgba(255, 255, 255, 0.20);
            --border-strong: rgba(247, 212, 76, 0.40);
            --inset-highlight: rgba(255, 255, 255, 0.07);
            --tactile-ledge: 0 2px 0 rgba(0, 0, 0, 0.48), 0 6px 16px -6px rgba(0, 0, 0, 0.44);
            --tactile-ledge-hover: 0 3px 0 rgba(0, 0, 0, 0.58), 0 10px 22px -6px rgba(0, 0, 0, 0.54);
            --tactile-pressed: inset 0 2px 4px rgba(0, 0, 0, 0.45), 0 0 0 rgba(0, 0, 0, 0);
            --card-shadow: 0 2px 0 rgba(0, 0, 0, 0.45), 0 14px 36px -12px rgba(0, 0, 0, 0.50);
            --text: #eef2f7;
            --text-secondary: #bcc5d3;
            --muted: #8490a3;
            --accent: #f7d44c;
            --accent-soft: rgba(247, 212, 76, 0.14);
            --accent-2: #4ade80;
            --accent-text: #12151c;
            --ok: #4ade80;
            --ok-soft: rgba(74, 222, 128, 0.12);
            --warn: #fbbf24;
            --warn-soft: rgba(251, 191, 36, 0.12);
            --danger: #fb7185;
            --danger-soft: rgba(251, 113, 133, 0.12);
            --glow-1: rgba(247, 212, 76, 0.10);
            --glow-2: rgba(74, 222, 128, 0.07);
            --dot-grid: rgba(238, 242, 247, 0.038);
            --select-bg: #1a1f28;
            --select-fg: #eef2f7;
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
            description: "Tactile palettes: Antigravity Light (Lemon Paper), Lemon Quick, Citrus Velvet, Nordic Yuzu",
            category: ModuleCategory::Shell,
            default_enabled: true,
            toolbar_toggle: false,
        }
    }

    fn shell_theme_css(&self, config: &AppConfig) -> Option<String> {
        Some(theme_css_for(&config.theme))
    }

    fn handle_command(&self, cmd: &str, payload: &Value, config: &mut AppConfig) -> ModuleAction {
        match cmd {
            "theme:cycle" => {
                let current = normalize_theme_name(&config.theme);
                let idx = THEMES.iter().position(|&t| t == current).unwrap_or(0);
                let next = THEMES[(idx + 1) % THEMES.len()];
                config.theme = next.to_string();
                let _ = config.save();
                ModuleAction::ApplyThemeCss(theme_css_for(next))
            }
            "theme:set" => {
                if let Some(requested) = payload.get("name").and_then(|v| v.as_str()) {
                    let norm = normalize_theme_name(requested);
                    config.theme = norm.to_string();
                    let _ = config.save();
                    return ModuleAction::ApplyThemeCss(theme_css_for(norm));
                }
                ModuleAction::Unhandled
            }
            _ => ModuleAction::Unhandled,
        }
    }
}
