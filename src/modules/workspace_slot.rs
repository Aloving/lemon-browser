use crate::config::AppConfig;
use crate::modules::{BrowserModule, ModuleAction, ModuleCategory, ModuleMeta};
use serde_json::Value;

/// Extension point reserved for future workspace modules:
/// - AI Assistant side panel (`ai:toggle`, `ai <prompt>`)
/// - `lemon-boards` desktop/canvas symbiosis (`board:toggle`, floating web cards)
///
/// Keeping this slot wired through the module registry guarantees that adding
/// rich workspace overlays later requires zero changes to the browser core.
pub struct WorkspaceSlotModule;

impl BrowserModule for WorkspaceSlotModule {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "workspace_slot",
            name: "Workspace Extensions",
            short_label: "Workspace",
            description: "Reserved module hook for AI sidebar & lemon-boards symbiosis",
            category: ModuleCategory::Workspace,
            default_enabled: true,
            toolbar_toggle: false,
        }
    }

    fn handle_command(&self, cmd: &str, _payload: &Value, _config: &mut AppConfig) -> ModuleAction {
        match cmd {
            "workspace:ai" => ModuleAction::StatusNotice(
                "AI module slot ready — plug in a panel/provider in src/modules/".to_string(),
            ),
            "workspace:board" => ModuleAction::StatusNotice(
                "lemon-boards slot ready — attach canvas view via shared WebView2 environment"
                    .to_string(),
            ),
            _ => ModuleAction::Unhandled,
        }
    }
}
