//! Use the active Windows user's manual proxy when the caller supplied no proxy.
use std::{ffi::c_void, process::Command};

#[repr(C)]
#[derive(Default)]
struct ProxyConfig {
    auto_detect: i32,
    pac: *mut u16,
    server: *mut u16,
    bypass: *mut u16,
}

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpGetIEProxyConfigForCurrentUser(config: *mut ProxyConfig) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalFree(memory: *mut c_void) -> *mut c_void;
}

impl Drop for ProxyConfig {
    fn drop(&mut self) {
        for value in [self.pac, self.server, self.bypass] {
            if !value.is_null() { unsafe { GlobalFree(value.cast()); } }
        }
    }
}

fn wide(value: *mut u16) -> String {
    if value.is_null() { return String::new(); }
    // The strings are NUL-terminated allocations owned by ProxyConfig.
    unsafe { windows::core::PCWSTR(value).to_string().unwrap_or_default() }
}

fn proxy_for_https(configured: &str) -> Option<&str> {
    let mut generic = None;
    for setting in configured.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        match setting.split_once('=') {
            Some((protocol, address)) if protocol.eq_ignore_ascii_case("https") => {
                return (!address.trim().is_empty()).then(|| address.trim());
            }
            None => { generic.get_or_insert(setting); }
            _ => {}
        }
    }
    generic
}

pub(super) fn apply(command: &mut Command) {
    if ["HTTPS_PROXY", "ALL_PROXY"].iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
    {
        return;
    }
    let mut config = ProxyConfig::default();
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } == 0 { return; }
    let configured = wide(config.server);
    let Some(proxy) = proxy_for_https(&configured) else { return; };
    command.env("HTTPS_PROXY", proxy);
    if std::env::var_os("NO_PROXY").is_none() {
        let bypass = wide(config.bypass);
        let bypass: Vec<_> = bypass.split(|c: char| c == ';' || c.is_whitespace())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("<local>"))
            .map(|s| s.strip_prefix('*').filter(|suffix| suffix.starts_with('.')).unwrap_or(s))
            .collect();
        if !bypass.is_empty() { command.env("NO_PROXY", bypass.join(",")); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn windows_manual_proxy_uses_https_or_a_shared_address() {
        assert_eq!(proxy_for_https("http=proxy:80;HTTPS=127.0.0.1:7897"), Some("127.0.0.1:7897"));
        assert_eq!(proxy_for_https("127.0.0.1:7897"), Some("127.0.0.1:7897"));
        assert_eq!(proxy_for_https("http=proxy:80"), None);
    }
}
