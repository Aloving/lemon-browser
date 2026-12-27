# Lemon Browser

Minimal modular Windows browser & workstation built with **Rust** (`tao` + `wry` / **Edge WebView2**).

## Features

- **Tiny footprint**: ~0.69 MB native release `.exe`, shared single `ICoreWebView2Environment` across toolbar and content view, stripped Chromium background features, optional `Low RAM` target level, and live Win32 process-tree memory badge.
- **Two seamless states (`🍋 Станция` ↔ `🌐 Браузер`)**:
  - **Workstation / Start Desktop (`lemon://home`)**: instant local start page served via custom `lemon://` protocol with centered omnibox search (`yt `, `g `, `ddg `).
  - **Informative Proxy Frame**: wraps YouTube and proxied apps with live TCP health status for local `xray` (`SOCKS5 :10808` / `HTTP :10809`) and an in-browser proxy settings modal.
  - **Lemon Dock Widgets & Pinnable Quick Dock (`📌`)**: editable project launcher tiles + compact quick-access dock strip in Browser mode + 1-click page pinning (`★`).
- **Modular architecture** (`src/modules/`): pluggable `BrowserModule` trait (`YouTubeCleanModule` for live Shorts/clutter removal, `SearchModule`, `ThemeModule`, and `WorkspaceSlotModule` reserved for AI panels, macros, and `lemon-boards` integration). See [ARCHITECTURE.md](ARCHITECTURE.md).

## Build & Run

Requires Rust toolchain (`x86_64-pc-windows-msvc`) and Microsoft Edge WebView2 Runtime (preinstalled on Windows 10/11).

```powershell
cargo build --release
.\target\release\lemon-browser.exe
```

Configuration (`lemon-browser.json`) and isolated WebView2 profile (`profile/`) are created automatically next to the executable.
