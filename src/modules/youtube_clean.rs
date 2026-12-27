use crate::modules::{BrowserModule, ModuleCategory, ModuleMeta};

/// Strips YouTube Shorts, promo popups, ad slots, and distracting clutter
/// via pure lightweight CSS + tiny SPA observer (zero external extensions).
pub struct YouTubeCleanModule;

const YT_CLEAN_CSS: &str = r#"
/* Hide Shorts shelves on Home, Search, and Channel feeds */
ytd-reel-shelf-renderer,
ytd-rich-shelf-renderer[is-shorts],
ytd-rich-section-renderer:has(ytd-rich-shelf-renderer[is-shorts]),
grid-shelf-view-model:has(ytm-shorts-lockup-view-model),
ytm-shorts-lockup-view-model,
ytm-shorts-lockup-view-model-v2,
/* Hide Shorts buttons in left sidebar & mini guide */
ytd-guide-entry-renderer:has(a[title="Shorts"]),
ytd-guide-entry-renderer:has(a[href="/shorts"]),
ytd-mini-guide-entry-renderer[aria-label="Shorts"],
ytd-mini-guide-entry-renderer:has(a[title="Shorts"]),
/* Hide Shorts tab on channels */
yt-tab-shape[tab-title="Shorts"],
/* Hide promotional & upsell banners / ad slot containers / merch */
ytd-ad-slot-renderer,
ytd-banner-promo-renderer,
ytd-statement-banner-renderer,
ytd-mealbar-promo-renderer,
yt-mealbar-promo-renderer,
ytd-merch-shelf-renderer,
#masthead-ad,
#player-ads,
.ytp-ad-overlay-container {
    display: none !important;
}
"#;

impl BrowserModule for YouTubeCleanModule {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "youtube_clean",
            name: "YouTube Clean",
            short_label: "YT Clean",
            description: "Hides YouTube Shorts, promo banners, ad containers & redirects /shorts to normal player",
            category: ModuleCategory::Content,
            default_enabled: true,
            toolbar_toggle: true,
        }
    }

    fn init_content_script(&self, enabled: bool) -> Option<String> {
        let css_json = serde_json::to_string(YT_CLEAN_CSS).unwrap_or_else(|_| "\"\"".to_string());
        Some(format!(
            r#"
(function() {{
    const STYLE_ID = '__lemon_yt_clean_style';
    const CSS_TEXT = {css_json};
    window.__LEMON_YT_CLEAN = {enabled};

    function isYouTube() {{
        const h = location.hostname;
        return h === 'www.youtube.com' || h === 'youtube.com' || h === 'm.youtube.com';
    }}

    function redirectShortsIfNeeded() {{
        if (!window.__LEMON_YT_CLEAN || !isYouTube()) return;
        const m = location.pathname.match(/^\/shorts\/([a-zA-Z0-9_-]+)/);
        if (m && m[1]) {{
            location.replace('https://www.youtube.com/watch?v=' + m[1]);
        }}
    }}

    function applyState() {{
        if (!isYouTube()) return;
        const existing = document.getElementById(STYLE_ID);
        if (window.__LEMON_YT_CLEAN) {{
            if (!existing) {{
                const style = document.createElement('style');
                style.id = STYLE_ID;
                style.textContent = CSS_TEXT;
                (document.head || document.documentElement).appendChild(style);
            }}
            redirectShortsIfNeeded();
        }} else if (existing) {{
            existing.remove();
        }}
    }}

    window.__lemonSetYtClean = function(flag) {{
        window.__LEMON_YT_CLEAN = !!flag;
        applyState();
    }};

    if (document.readyState === 'loading') {{
        document.addEventListener('DOMContentLoaded', applyState, {{ once: true }});
    }} else {{
        applyState();
    }}

    window.addEventListener('yt-navigate-finish', applyState);
    window.addEventListener('popstate', applyState);
}})();
"#,
            css_json = css_json,
            enabled = if enabled { "true" } else { "false" }
        ))
    }

    fn live_toggle_script(&self, enabled: bool) -> Option<String> {
        Some(format!(
            "if (window.__lemonSetYtClean) window.__lemonSetYtClean({});",
            if enabled { "true" } else { "false" }
        ))
    }
}
