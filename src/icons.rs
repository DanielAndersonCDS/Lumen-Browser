//! Tab favicons. A page's own script reports its icon URL; Rust fetches it (https only, no cookies, small
//! images only, never a private/loopback address) and hands the UI a data: URI. Nothing is fetched for private tabs.
use std::{io::Read, net::ToSocketAddrs, time::Duration};

const MAX_RAW: u64 = 24 * 1024;

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Image type from the bytes themselves (never from the server's header).
pub fn sniff(d: &[u8]) -> Option<&'static str> {
    if d.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if d.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else if d.starts_with(b"GIF8") {
        Some("image/gif")
    } else if d.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if d.len() > 12 && &d[..4] == b"RIFF" && &d[8..12] == b"WEBP" {
        Some("image/webp")
    } else if String::from_utf8_lossy(&d[..d.len().min(512)]).contains("<svg") {
        Some("image/svg+xml") // shown through <img>, where scripts never run
    } else {
        None
    }
}

fn private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_broadcast(),
        std::net::IpAddr::V6(v) => {
            let s = v.segments();
            v.is_loopback() || v.is_unspecified() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Splits "https://host[:port]/..." into the host, refusing anything else.
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let auth = rest.split(['/', '?', '#']).next()?;
    if auth.contains('@') || auth.is_empty() {
        return None;
    }
    Some(auth.to_string())
}

/// Checks one URL: https only, and the host must resolve to public addresses only.
fn vet(url: &str) -> Result<(), String> {
    if url.len() > 800 {
        return Err("url too long".into());
    }
    let auth = https_host(url).ok_or("not https")?;
    let hostport = if auth.contains(':') && !auth.starts_with('[') { auth.clone() } else { format!("{}:443", auth.trim_matches(|c| c == '[' || c == ']')) };
    let addrs: Vec<_> = hostport.to_socket_addrs().map_err(|e| e.to_string())?.collect();
    if addrs.is_empty() || addrs.iter().any(|a| private_ip(a.ip())) {
        return Err("private address".into());
    }
    Ok(())
}

/// Resolves a redirect target against the URL it came from (absolute, protocol-relative or absolute-path only).
fn redirect_target(base: &str, loc: &str) -> Option<String> {
    if loc.starts_with("https://") {
        return Some(loc.to_string());
    }
    let auth = https_host(base)?;
    if let Some(rest) = loc.strip_prefix("//") {
        return Some(format!("https://{rest}"));
    }
    loc.starts_with('/').then(|| format!("https://{auth}{loc}"))
}

pub fn fetch(url: &str) -> Result<String, String> {
    // Redirects are followed by hand so that every hop is vetted: a public site must not be able to bounce this
    // request to an address on your own network.
    let mut cur = url.to_string();
    let mut hops = 0;
    loop {
        vet(&cur)?;
        match fetch_once(&cur)? {
            Step::Done(d) => return Ok(d),
            Step::Redirect(loc) => {
                hops += 1;
                if hops > 2 {
                    return Err("too many redirects".into());
                }
                cur = redirect_target(&cur, &loc).ok_or("bad redirect")?;
            }
        }
    }
}

enum Step {
    Done(String),
    Redirect(String),
}

fn fetch_once(url: &str) -> Result<Step, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(6)))
        .user_agent("Mozilla/5.0 (compatible; Lumen/0.1; favicon)")
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("redirect without a location")?;
        return Ok(Step::Redirect(loc.to_string()));
    }
    if !(200..300).contains(&status) {
        return Err(format!("http status {status}"));
    }
    let mut buf = Vec::new();
    resp.body_mut().as_reader().take(MAX_RAW + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_RAW {
        return Err("icon too large".into());
    }
    let mime = sniff(&buf).ok_or("not an image")?;
    Ok(Step::Done(format!("data:{mime};base64,{}", b64(&buf))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn sniffing_ignores_headers_and_rejects_html() {
        assert_eq!(sniff(&[0x89, b'P', b'N', b'G', 1, 2]), Some("image/png"));
        assert_eq!(sniff(&[0, 0, 1, 0, 1, 0]), Some("image/x-icon"));
        assert_eq!(sniff(b"<?xml version='1.0'?><svg xmlns='x'/>"), Some("image/svg+xml"));
        assert_eq!(sniff(b"<html><body>hi</body></html>"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn only_public_https_hosts() {
        assert!(https_host("http://example.com/x.ico").is_none());
        assert!(https_host("https://user@example.com/x.ico").is_none());
        assert_eq!(https_host("https://example.com/x.ico").as_deref(), Some("example.com"));
        assert!(private_ip("127.0.0.1".parse().unwrap()));
        assert!(private_ip("192.168.1.5".parse().unwrap()));
        assert!(private_ip("169.254.1.1".parse().unwrap()));
        assert!(private_ip("::1".parse().unwrap()));
        assert!(private_ip("fd00::1".parse().unwrap()));
        assert!(!private_ip("8.8.8.8".parse().unwrap()));
        assert!(fetch("https://localhost/x.ico").is_err());
        assert!(vet("https://127.0.0.1/x.ico").is_err());
    }

    #[test]
    fn redirects_are_resolved_safely() {
        assert_eq!(redirect_target("https://a.example/x", "https://b.example/y").as_deref(), Some("https://b.example/y"));
        assert_eq!(redirect_target("https://a.example/x", "//b.example/y").as_deref(), Some("https://b.example/y"));
        assert_eq!(redirect_target("https://a.example/x", "/icons/f.ico").as_deref(), Some("https://a.example/icons/f.ico"));
        assert!(redirect_target("https://a.example/x", "http://b.example/y").is_none());
        assert!(redirect_target("https://a.example/x", "file:///etc/passwd").is_none());
        assert!(redirect_target("https://a.example/x", "relative.ico").is_none());
    }
}
