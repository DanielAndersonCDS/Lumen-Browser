//! Network-level ad and tracker blocking (Windows / WebView2).
//!
//! WebView2 only calls us for requests that match one of the per-domain filters registered below,
//! so normal traffic never leaves the browser process and no JavaScript runs inside pages.
use std::{collections::HashSet, sync::OnceLock};

#[cfg_attr(not(windows), allow(dead_code))]
static HOSTS: &str = include_str!("../assets/hosts.txt");

#[cfg_attr(not(windows), allow(dead_code))]
pub fn blocklist() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| HOSTS.lines().map(|l| l.trim().to_ascii_lowercase()).filter(|l| !l.is_empty()).collect())
}

/// True when the host, or any parent domain of it, is on the list.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn host_blocked(set: &HashSet<String>, host: &str) -> bool {
    let mut h = host;
    loop {
        if set.contains(h) {
            return true;
        }
        match h.find('.') {
            Some(i) => h = &h[i + 1..],
            None => return false,
        }
    }
}

/// Host part of an absolute URL, without credentials or port.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let auth = rest.split(['/', '?', '#']).next()?;
    let host = auth.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(windows)]
pub fn attach(wv: &wry::WebView) {
    use webview2_com::{take_pwstr, Microsoft::Web::WebView2::Win32::*, WebResourceRequestedEventHandler};
    use windows::{
        core::{HSTRING, PWSTR},
        Win32::System::Com::IStream,
    };
    use wry::WebViewExtWindows;

    let core = wv.webview();
    let env = wv.environment();
    let set = blocklist();
    unsafe {
        for d in set {
            for pat in [format!("https://{d}/*"), format!("https://*.{d}/*"), format!("http://{d}/*"), format!("http://*.{d}/*")] {
                let _ = core.AddWebResourceRequestedFilter(&HSTRING::from(pat), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            }
        }
        let mut token = 0i64; // the event token is a plain i64 in WebView2
        let _ = core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let request = args.Request()?;
                let mut uri = PWSTR::null();
                request.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                // The filters use wildcards that can over-match (e.g. in a query string), so re-check the real host.
                if url_host(&uri).map(|h| host_blocked(set, &h)).unwrap_or(false) {
                    let response = env.CreateWebResourceResponse(None::<&IStream>, 403, &HSTRING::from("Blocked by Lumen"), &HSTRING::new())?;
                    args.SetResponse(&response)?;
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

#[cfg(not(windows))]
pub fn attach(_wv: &wry::WebView) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_domains_and_subdomains_only() {
        let s = blocklist();
        assert!(host_blocked(s, "doubleclick.net"));
        assert!(host_blocked(s, "securepubads.g.doubleclick.net"));
        assert!(host_blocked(s, "pagead2.googlesyndication.com"));
        assert!(!host_blocked(s, "notdoubleclick.net"));
        assert!(!host_blocked(s, "example.com"));
        assert!(!host_blocked(s, "accounts.google.com"));
        assert!(!host_blocked(s, "doubleclick.net.evil.org"));
    }

    #[test]
    fn extracts_hosts() {
        assert_eq!(url_host("https://A.b.com:8443/x?y=1").as_deref(), Some("a.b.com"));
        assert_eq!(url_host("https://u:p@evil.com/").as_deref(), Some("evil.com"));
        assert_eq!(url_host("https://x.com?a=doubleclick.net").as_deref(), Some("x.com"));
        assert!(url_host("not a url").is_none());
    }
}
