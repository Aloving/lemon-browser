pub mod search;
pub mod theme;
pub mod workspace_slot;
pub mod youtube_clean;

use crate::config::AppConfig;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)]
pub enum ModuleCategory {
    Content,
    Shell,
    Workspace,
    System,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub short_label: &'static str,
    pub description: &'static str,
    pub category: ModuleCategory,
    pub default_enabled: bool,
    pub toolbar_toggle: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleStateDto {
    pub id: &'static str,
    pub name: &'static str,
    pub short_label: &'static str,
    pub description: &'static str,
    pub category: ModuleCategory,
    pub enabled: bool,
    pub toolbar_toggle: bool,
}

#[derive(Debug)]
#[allow(dead_code)]
pub enum ModuleAction {
    Handled,
    Navigate(String),
    EvalContent(String),
    EvalShell(String),
    ApplyThemeCss(String),
    StatusNotice(String),
    Unhandled,
}

/// Core extension trait for Lemon Browser.
///
/// Future capabilities (AI assistant sidebar, search command palette, custom themes,
/// or a `lemon-boards` desktop canvas workspace) plug in by implementing this trait
/// and registering inside `ModuleRegistry::with_defaults()`.
pub trait BrowserModule: Send + Sync {
    fn meta(&self) -> ModuleMeta;

    /// Script registered once via WebView2 `with_initialization_script` for the Content WebView.
    fn init_content_script(&self, _enabled: bool) -> Option<String> {
        None
    }

    /// Script evaluated live on the active page when the user toggles the module ON/OFF.
    fn live_toggle_script(&self, _enabled: bool) -> Option<String> {
        None
    }

    /// Hook for resolving address bar / omnibox input (e.g. `yt ...`, future `ai ...`, `board ...`).
    fn resolve_omnibox(&self, _input: &str, _config: &AppConfig) -> Option<String> {
        None
    }

    /// CSS custom properties injected into the Shell toolbar (and future panels).
    fn shell_theme_css(&self, _config: &AppConfig) -> Option<String> {
        None
    }

    /// Custom IPC command handler for module-specific actions (`module_cmd`).
    fn handle_command(&self, _cmd: &str, _payload: &Value, _config: &mut AppConfig) -> ModuleAction {
        ModuleAction::Unhandled
    }
}

pub struct ModuleRegistry {
    modules: Vec<Box<dyn BrowserModule>>,
}

impl ModuleRegistry {
    pub fn with_defaults() -> Self {
        Self {
            modules: vec![
                Box::new(youtube_clean::YouTubeCleanModule),
                Box::new(search::SearchModule),
                Box::new(theme::ThemeModule),
                Box::new(workspace_slot::WorkspaceSlotModule),
            ],
        }
    }

    pub fn list_states(&self, config: &AppConfig) -> Vec<ModuleStateDto> {
        self.modules
            .iter()
            .map(|m| {
                let meta = m.meta();
                let enabled = config.is_module_enabled(meta.id, meta.default_enabled);
                ModuleStateDto {
                    id: meta.id,
                    name: meta.name,
                    short_label: meta.short_label,
                    description: meta.description,
                    category: meta.category,
                    enabled,
                    toolbar_toggle: meta.toolbar_toggle,
                }
            })
            .collect()
    }

    pub fn build_content_init_scripts(&self, config: &AppConfig) -> Vec<String> {
        self.modules
            .iter()
            .filter_map(|m| {
                let meta = m.meta();
                let enabled = config.is_module_enabled(meta.id, meta.default_enabled);
                m.init_content_script(enabled)
            })
            .collect()
    }

    pub fn live_toggle_script(&self, module_id: &str, enabled: bool) -> Option<String> {
        self.modules
            .iter()
            .find(|m| m.meta().id == module_id)
            .and_then(|m| m.live_toggle_script(enabled))
    }

    pub fn resolve_omnibox(&self, raw_input: &str, config: &AppConfig) -> String {
        let trimmed = raw_input.trim();
        for m in &self.modules {
            let meta = m.meta();
            if config.is_module_enabled(meta.id, meta.default_enabled) {
                if let Some(url) = m.resolve_omnibox(trimmed, config) {
                    return url;
                }
            }
        }
        // Fallback if search module is disabled
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("https://{}", trimmed)
        }
    }

    pub fn shell_theme_css(&self, config: &AppConfig) -> String {
        for m in &self.modules {
            if let Some(css) = m.shell_theme_css(config) {
                return css;
            }
        }
        String::new()
    }

    pub fn dispatch_command(
        &self,
        cmd: &str,
        payload: &Value,
        config: &mut AppConfig,
    ) -> ModuleAction {
        for m in &self.modules {
            match m.handle_command(cmd, payload, config) {
                ModuleAction::Unhandled => continue,
                action => return action,
            }
        }
        ModuleAction::Unhandled
    }
}
