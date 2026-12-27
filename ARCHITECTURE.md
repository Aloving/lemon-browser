# Lemon Browser — Modular Browser & Workstation Architecture

Minimal Rust + WebView2 browser combined with a Chrome/Brave-style Start Desktop and a `lemon-dock`-inspired Workstation launcher.

## Two Seamless States (Zero Extra Chromium Processes)

```
Main Window (tao)
├── Shell WebView (46px compact toolbar — expands to 86px when Lemon Quick Dock 📌 is pinned)
│   ├── Row 1: [🍋 Станция | 🌐 Браузер] · Nav · Omnibox + ★ Pin · YT Clean · Low RAM · Proxy + ⚙ · 📌 · Theme · RAM
│   └── Row 2 (when pinned): Compact Lemon Quick Dock (proxied YouTube + pinned projects + quick links)
└── Content WebView (shares the SAME ICoreWebView2Environment!)
    ├── Workstation Desktop (`lemon://home` via custom protocol `http://lemon.localhost/home`)
    │   ├── Centered Search / Command Bar
    │   ├── Informative Proxy Frame (YouTube & proxied services + live xray 10808/10809 TCP probe)
    │   ├── Lemon Dock App Grid (editable tiles: icon, URL, proxy flag, quick-dock pin)
    │   ├── Pinned Quick Links & Macros Strip (data model ready for `kind: "macro"`)
    │   └── In-browser Proxy Settings Modal (SOCKS5 / HTTP / Direct / bypass / port probe)
    └── Web Browser View (YouTube with YT Clean, local/remote web apps, docs)
```

## Module System (`src/modules/`)

Every feature implements `BrowserModule` (`src/modules/mod.rs`) and registers in `ModuleRegistry::with_defaults()`:

| Hook | Purpose |
|---|---|
| `meta()` | ID, label, category (`Content` / `Shell` / `Workspace` / `System`), automatic toolbar toggle pill |
| `init_content_script(enabled)` | Injected into pages at document start (e.g. `YouTubeCleanModule` hides Shorts & promo clutter) |
| `live_toggle_script(enabled)` | Evaluated live on the current page when toggled in the toolbar without reload |
| `resolve_omnibox(input, cfg)` | Custom address-bar prefixes (`lemon://home`, `yt ...`, `g ...`, `ddg ...`, future `ai ...`, `macro ...`) |
| `shell_theme_css(cfg)` | CSS variable theme pack synced across both the Shell toolbar and `lemon://home` Workstation |
| `handle_command(cmd, payload, cfg)` | Typed IPC command dispatcher (`theme:cycle`, future `ai:ask`, `board:toggle`, `macro:run`) |

## Future Roadmap: Workstation, Macros & `lemon-boards`

1. **Macros & Quick Records**: `DockApp.kind` and `QuickLink.kind` already reserve `"macro"` alongside `"url"`/`"link"` — future macros can open a project URL + trigger a quick-create form/API call or post a record straight into `Tasks`/`Boards`/`Feed App` with one click.
2. **AI Assistant Module**: Add `src/modules/ai.rs` implementing `resolve_omnibox` (`ai <prompt>`) + a collapsible side child WebView sharing `content_webview.environment()`.
3. **`lemon-boards` Symbiosis**: Mount `lemon-boards` directly inside Workstation Mode or as a dedicated third state (`🍋 Станция | ⏳ Доски | 🌐 Браузер`) sharing the same single WebView2 runtime.
