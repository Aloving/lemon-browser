use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, RwLock};
use std::thread;

/// Lightweight local HTTP server serving a dynamically generated PAC script
/// (`http://127.0.0.1:<port>/proxy.pac`) for Chromium/WebView2 `--proxy-pac-url`.
///
/// Enables true split-tunneling with zero browser extensions:
/// - Listed `proxy_domains` (YouTube, AI, blocked sites, etc.) -> local xray SOCKS5/HTTP
/// - Everything else (regular internet, banking, LAN, localhost) -> DIRECT
pub struct PacServer {
    pub url: String,
    script: Arc<RwLock<String>>,
}

pub fn build_pac_script(domains: &[String], socks5: &str, http: &str) -> String {
    let cleaned: Vec<String> = domains
        .iter()
        .map(|d| d.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|d| !d.is_empty())
        .collect();
    let domains_json = serde_json::to_string(&cleaned).unwrap_or_else(|_| "[]".to_string());

    let mut proxy_chain = Vec::new();
    if !socks5.trim().is_empty() {
        proxy_chain.push(format!("SOCKS5 {}", socks5.trim()));
    }
    if !http.trim().is_empty() {
        proxy_chain.push(format!("PROXY {}", http.trim()));
    }
    proxy_chain.push("DIRECT".to_string());
    let chain = proxy_chain.join("; ");

    format!(
        r#"function FindProxyForURL(url, host) {{
  var h = (host || "").toLowerCase();
  if (!h || isPlainHostName(h) || h === "localhost" || h === "127.0.0.1" ||
      h === "lemon.localhost" || shExpMatch(h, "*.localhost") ||
      shExpMatch(h, "192.168.*") || shExpMatch(h, "10.*") || shExpMatch(h, "127.*")) {{
    return "DIRECT";
  }}
  var domains = {domains_json};
  for (var i = 0; i < domains.length; i++) {{
    var d = domains[i];
    if (h === d || (h.length > d.length && h.slice(-(d.length + 1)) === "." + d)) {{
      return "{chain}";
    }}
  }}
  return "DIRECT";
}}
"#,
        domains_json = domains_json,
        chain = chain
    )
}

impl PacServer {
    pub fn start(domains: &[String], socks5: &str, http: &str) -> Option<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        let script = Arc::new(RwLock::new(build_pac_script(domains, socks5, http)));
        let script_clone = Arc::clone(&script);

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = script_clone
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| "function FindProxyForURL(u,h){return 'DIRECT';}".into());
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig; charset=utf-8\r\nCache-Control: no-store, max-age=0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        Some(Self {
            url: format!("http://127.0.0.1:{}/proxy.pac", port),
            script,
        })
    }

    #[allow(dead_code)]
    pub fn update(&self, domains: &[String], socks5: &str, http: &str) {
        if let Ok(mut guard) = self.script.write() {
            *guard = build_pac_script(domains, socks5, http);
        }
    }
}
