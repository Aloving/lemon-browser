use serde::Serialize;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
pub struct ProxyHealth {
    pub socks5_online: bool,
    pub http_online: bool,
    pub gemini_online: bool,
    pub socks5_addr: String,
    pub http_addr: String,
    pub gemini_addr: String,
}

fn check_tcp(addr: &str) -> bool {
    let trimmed = addr.trim();
    if trimmed.is_empty() {
        return false;
    }
    let host_port = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    let timeout = Duration::from_millis(180);
    if let Ok(sock) = host_port.parse::<SocketAddr>() {
        return TcpStream::connect_timeout(&sock, timeout).is_ok();
    }
    if let Ok(mut addrs) = host_port.to_socket_addrs() {
        if let Some(sock) = addrs.next() {
            return TcpStream::connect_timeout(&sock, timeout).is_ok();
        }
    }
    false
}

pub fn probe_proxies(socks5_addr: &str, http_addr: &str, gemini_addr: &str) -> ProxyHealth {
    ProxyHealth {
        socks5_online: check_tcp(socks5_addr),
        http_online: check_tcp(http_addr),
        gemini_online: check_tcp(gemini_addr),
        socks5_addr: socks5_addr.to_string(),
        http_addr: http_addr.to_string(),
        gemini_addr: gemini_addr.to_string(),
    }
}
