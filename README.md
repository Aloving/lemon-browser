# Lemon Browser

Minimal modular Windows browser & workstation built with **Rust** (`tao` + `wry` / **Edge WebView2**).

## Features

- **Full-Internet Ready with Smart Split-Tunnel Proxy (PAC)**:
  - Built-in local `proxy.pac` server (`src/pac.rs`) routes YouTube and your chosen domains (`proxy_domains`) through local `xray` (`SOCKS5 :10808` / `HTTP :10809`), while the rest of the internet, banking, and local LAN/localhost connect **DIRECT** at full speed.
  - **1-click per-site proxy toggle** (`🛡 PROXY` / `🌐 DIRECT`) right inside the address bar — adds or removes the active site's domain and restores all open tabs seamlessly.
  - 4 proxy modes: `Smart (PAC)`, `SOCKS5 (all)`, `HTTP (all)`, `Direct`.
- **Lightweight Multi-Tab Browsing**:
  - Compact tab strip (`Ctrl+T` new tab, `Ctrl+W` close, `Ctrl+Tab` switch, middle-click close, `target="_blank"` → new tab).
  - All tabs + toolbar share **one single `ICoreWebView2Environment`**; background tabs automatically switch to `MemoryUsageLevel::Low`.
- **Omnibox Autocomplete, Search Engines & History**:
  - Configurable default search engine (Google, Yandex, DuckDuckGo, Perplexity) + quick prefixes (`yt `, `g `, `ya `, `ddg `, `p `), lightweight local history (no SQLite bloat), and 1-click page pinning (`★`).
- **Lemon Workstation (`lemon://home`) & Pinnable Quick Dock (`📌`)**:
  - Instant local start desktop with live `xray` health probing, proxy-framed YouTube card, editable `lemon-dock` app launcher tiles, recent sites, and pinned quick links/macros slot.
- **Modular Core (`src/modules/`)**:
  - `BrowserModule` trait (`YouTubeCleanModule`, `SearchModule`, `ThemeModule`, `WorkspaceSlotModule`) ready for AI sidebars, macros, and `lemon-boards` integration. See [ARCHITECTURE.md](ARCHITECTURE.md).

## Build & Run

Requires Rust (`x86_64-pc-windows-msvc`) and Microsoft Edge WebView2 Runtime (preinstalled on Windows 10/11).

```powershell
cargo build --release
.\target\release\lemon-browser.exe
```
