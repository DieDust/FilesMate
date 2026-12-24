use crate::types::{RemoteRoot, RemoteRootKind, ShareAccessMode, TransferConfig};
use std::{
    fs,
    io,
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::{Component, Path, PathBuf},
};

const RESERVED_WINDOWS_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate a single file or folder segment (no slashes, traversal, control chars, or Windows reserved names).
pub fn validate_single_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("Invalid empty or traversal filename".into());
    }
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("Windows filename cannot end with a dot or space".into());
    }
    if trimmed.len() > 240 {
        return Err("Filename exceeds maximum safe length".into());
    }
    for ch in trimmed.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        {
            return Err(format!("Filename contains forbidden character '{ch}'"));
        }
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed).to_ascii_uppercase();
    if RESERVED_WINDOWS_NAMES.contains(&stem.as_str()) {
        return Err(format!("Filename uses reserved Windows device name '{stem}'"));
    }
    Ok(trimmed.to_owned())
}

/// Sanitize a LocalSend / FM-Link relative slash path (e.g. "Photos/2026/img.jpg").
/// Strictly rejects `..`, absolute roots, drive letters, UNC paths, and reserved names.
pub fn sanitize_relative_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("Empty relative path".into());
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains(':') {
        return Err("Absolute or drive-prefixed path rejected".into());
    }
    let normalized = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() {
            return Err("Empty path segment rejected".into());
        }
        let clean = validate_single_name(segment)?;
        out.push(clean);
    }
    if out.as_os_str().is_empty() {
        return Err("Empty sanitized path".into());
    }
    for comp in out.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err("Non-normal path component rejected".into());
        }
    }
    Ok(out)
}

/// Sanitize an optional directory relative path (empty string = root of shared folder).
pub fn sanitize_optional_rel_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_matches('/').trim_matches('\\');
    if trimmed.is_empty() {
        return Ok(PathBuf::new());
    }
    sanitize_relative_path(trimmed)
}

/// Normalize a path for case-insensitive prefix comparisons on Windows.
pub fn normalize_compare_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = resolved.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = s.strip_prefix(r"\\?\UNC\") {
        s = format!(r"\\{stripped}");
    } else if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_owned();
    }
    let lower = s.to_ascii_lowercase();
    if lower.len() > 3 && lower.ends_with('\\') {
        lower.trim_end_matches('\\').to_owned()
    } else if lower.len() == 2 && lower.ends_with(':') {
        format!("{lower}\\")
    } else {
        lower
    }
}

pub fn path_is_within(candidate: &Path, root: &Path) -> bool {
    let cand = normalize_compare_key(candidate);
    let root_key = normalize_compare_key(root);
    if cand == root_key {
        return true;
    }
    if root_key.ends_with('\\') {
        cand.starts_with(&root_key)
    } else {
        cand.starts_with(&format!("{root_key}\\"))
    }
}

/// Generate a collision-free destination file path (e.g. `photo (1).jpg`) inside `base_dir`.
pub fn unique_destination_path(base_dir: &Path, relative: &Path) -> Result<PathBuf, String> {
    let full = base_dir.join(relative);
    if !full.exists() {
        return Ok(full);
    }
    let parent = full.parent().ok_or_else(|| "Missing parent directory".to_owned())?;
    let stem = full
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid file stem".to_owned())?;
    let ext = full.extension().and_then(|e| e.to_str());
    for index in 1..10_000u32 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({index}).{e}"),
            _ => format!("{stem} ({index})"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err("Too many filename collisions in target directory".into())
}

/// Enumerate available local Windows drives (e.g. C:\, D:\, E:\).
pub fn enumerate_local_drives() -> Vec<(String, PathBuf, Option<u64>, Option<u64>)> {
    let mut drives = Vec::new();
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};
        use windows::core::PCWSTR;
        let mask = unsafe { GetLogicalDrives() };
        for bit in 0..26u8 {
            if (mask & (1u32 << bit)) == 0 {
                continue;
            }
            let letter = (b'A' + bit) as char;
            let root_str = format!("{letter}:\\");
            let root = PathBuf::from(&root_str);
            if !root.is_dir() {
                continue;
            }
            let wide: Vec<u16> = root_str.encode_utf16().chain(std::iter::once(0)).collect();
            let mut free_caller = 0u64;
            let mut total = 0u64;
            let mut free = 0u64;
            let (total_opt, free_opt) = unsafe {
                if GetDiskFreeSpaceExW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut free_caller),
                    Some(&mut total),
                    Some(&mut free),
                )
                .is_ok()
                {
                    (Some(total), Some(free_caller))
                } else {
                    (None, None)
                }
            };
            drives.push((format!("{letter}:"), root, total_opt, free_opt));
        }
    }
    #[cfg(not(windows))]
    {
        drives.push(("/".to_owned(), PathBuf::from("/"), None, None));
    }
    drives
}

/// Resolve the visible shared roots under the user's Blacklist (default) or Whitelist policy.
pub fn resolve_visible_roots(config: &TransferConfig) -> Vec<(RemoteRoot, PathBuf)> {
    let mut out = Vec::new();
    // 1. Always expose Default Receive Inbox unless explicitly blacklisted in Blacklist mode.
    let inbox = config.default_receive_dir.clone();
    let inbox_allowed = match config.access_mode {
        ShareAccessMode::Blacklist => !is_blacklisted(config, &inbox),
        ShareAccessMode::Whitelist => true,
    };
    if inbox_allowed {
        out.push((
            RemoteRoot {
                id: "inbox".to_owned(),
                label: "默认接收目录".to_owned(),
                kind: RemoteRootKind::Inbox,
                display_path: None,
                total_bytes: None,
                free_bytes: None,
            },
            inbox,
        ));
    }

    // 2. Optionally expose the active focused folder as a quick target if permitted.
    if config.expose_active_folder_target
        && let Some(active) = config.active_local_dir.as_ref()
        && active.is_dir()
        && is_path_permitted(config, active)
    {
        let label = active
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("当前窗口 · {s}"))
            .unwrap_or_else(|| format!("当前窗口 · {}", active.display()));
        out.push((
            RemoteRoot {
                id: "active".to_owned(),
                label,
                kind: RemoteRootKind::ActiveFolder,
                display_path: None,
                total_bytes: None,
                free_bytes: None,
            },
            active.clone(),
        ));
    }

    match config.access_mode {
        ShareAccessMode::Blacklist => {
            for (letter, root_path, total, free) in enumerate_local_drives() {
                if is_blacklisted(config, &root_path) {
                    continue;
                }
                let id = format!(
                    "drive-{}",
                    letter.trim_end_matches(':').to_ascii_lowercase()
                );
                out.push((
                    RemoteRoot {
                        id,
                        label: format!("本地磁盘 ({letter})"),
                        kind: RemoteRootKind::Drive,
                        display_path: None,
                        total_bytes: total,
                        free_bytes: free,
                    },
                    root_path,
                ));
            }
        }
        ShareAccessMode::Whitelist => {
            for entry in &config.whitelist_roots {
                if !entry.path.is_dir() {
                    continue;
                }
                let kind = if entry.path.parent().is_none() {
                    RemoteRootKind::Drive
                } else {
                    RemoteRootKind::Folder
                };
                out.push((
                    RemoteRoot {
                        id: entry.id.clone(),
                        label: entry.label.clone(),
                        kind,
                        display_path: None,
                        total_bytes: None,
                        free_bytes: None,
                    },
                    entry.path.clone(),
                ));
            }
        }
    }
    out
}

pub fn is_blacklisted(config: &TransferConfig, candidate: &Path) -> bool {
    config
        .blacklist_paths
        .iter()
        .any(|blocked| path_is_within(candidate, blocked))
}

/// Core zero-trust access gate enforcing Blacklist or Whitelist policy on every remote path.
pub fn is_path_permitted(config: &TransferConfig, candidate: &Path) -> bool {
    match config.access_mode {
        ShareAccessMode::Blacklist => !is_blacklisted(config, candidate),
        ShareAccessMode::Whitelist => {
            if path_is_within(candidate, &config.default_receive_dir) {
                return true;
            }
            config
                .whitelist_roots
                .iter()
                .any(|allowed| path_is_within(candidate, &allowed.path))
        }
    }
}

/// Resolve `(root_id, rel_path)` to an authorized local filesystem path, blocking traversal & blacklisted folders.
pub fn resolve_remote_target(
    config: &TransferConfig,
    root_id: &str,
    rel_path: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let roots = resolve_visible_roots(config);
    let (_, base) = roots
        .into_iter()
        .find(|(root, _)| root.id == root_id)
        .ok_or_else(|| format!("Root '{root_id}' is not shared or does not exist"))?;
    if root_id == "inbox" && !base.exists() {
        fs::create_dir_all(&base).map_err(|e| format!("Failed to prepare inbox: {e}"))?;
    }
    let clean_rel = sanitize_optional_rel_dir(rel_path)?;
    let full = if clean_rel.as_os_str().is_empty() {
        base.clone()
    } else {
        base.join(&clean_rel)
    };
    if !path_is_within(&full, &base) {
        return Err("Resolved path escapes shared root".into());
    }
    if !is_path_permitted(config, &full) {
        return Err("Access denied by host share policy (blacklisted or outside whitelist)".into());
    }
    Ok((base, full))
}

/// Returns true if an IPv4 address belongs to a virtual proxy TUN, link-local, or loopback range
/// (e.g., Clash/Mihomo `198.18.0.0/15`, Tailscale/CGNAT `100.64.0.0/10`, APIPA `169.254.0.0/16`).
pub fn is_virtual_or_unroutable_lan_ip(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || (a == 198 && (b == 18 || b == 19)) // RFC 2544 / Clash TUN
        || (a == 100 && (64..=127).contains(&b)) // RFC 6598 CGNAT / Tailscale
}

fn is_rfc1918_lan(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    (a == 192 && b == 168) || a == 10 || (a == 172 && (16..=31).contains(&b))
}

#[cfg(windows)]
fn enumerate_windows_ipv4_candidates() -> Vec<Ipv4Addr> {
    #[repr(C)]
    struct MibIpAddrRow {
        dw_addr: u32,
        dw_index: u32,
        dw_mask: u32,
        dw_bcast_addr: u32,
        dw_reasm_size: u32,
        unused1: u16,
        w_type: u16,
    }
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetIpAddrTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
    }

    let mut size: u32 = 0;
    unsafe { GetIpAddrTable(std::ptr::null_mut(), &mut size, 0) };
    if size < 4 || size > 1024 * 1024 {
        return Vec::new();
    }
    let mut buf = vec![0u8; size as usize];
    let rc = unsafe { GetIpAddrTable(buf.as_mut_ptr(), &mut size, 0) };
    if rc != 0 {
        return Vec::new();
    }
    let count = u32::from_ne_bytes(buf[0..4].try_into().unwrap_or([0; 4])) as usize;
    let row_size = std::mem::size_of::<MibIpAddrRow>();
    let mut out = Vec::new();
    for i in 0..count {
        let off = 4 + i * row_size;
        if off + row_size > buf.len() {
            break;
        }
        let addr_le = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap_or([0; 4]));
        let ip = Ipv4Addr::from(addr_le.to_ne_bytes());
        if !is_virtual_or_unroutable_lan_ip(ip) {
            out.push(ip);
        }
    }
    out
}

/// Detect the primary non-loopback physical LAN IPv4 address for Web Drop QR codes and LAN discovery.
/// Avoids virtual proxy TUN adapters such as Clash/Mihomo `198.18.0.1`.
pub fn detect_lan_ipv4() -> Ipv4Addr {
    // 1. Probe LAN private subnets first (bypasses proxy default routes to 8.8.8.8)
    for probe in [
        "192.168.1.1:80",
        "192.168.0.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
        "224.0.0.167:53317",
    ] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect(probe).is_ok()
            && let Ok(addr) = sock.local_addr()
            && let IpAddr::V4(ip) = addr.ip()
            && is_rfc1918_lan(ip)
            && !is_virtual_or_unroutable_lan_ip(ip)
        {
            return ip;
        }
    }

    // 2. Enumerate active Windows IPv4 adapters and prefer RFC 1918 physical LAN addresses
    #[cfg(windows)]
    {
        let candidates = enumerate_windows_ipv4_candidates();
        if let Some(&ip) = candidates.iter().find(|ip| ip.octets()[0] == 192 && ip.octets()[1] == 168) {
            return ip;
        }
        if let Some(&ip) = candidates.iter().find(|ip| is_rfc1918_lan(**ip)) {
            return ip;
        }
        if let Some(&ip) = candidates.first() {
            return ip;
        }
    }

    // 3. Last-resort fallback via public UDP route
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
        && sock.connect("8.8.8.8:80").is_ok()
        && let Ok(addr) = sock.local_addr()
        && let IpAddr::V4(ip) = addr.ip()
        && !is_virtual_or_unroutable_lan_ip(ip)
    {
        return ip;
    }
    Ipv4Addr::LOCALHOST
}

pub fn ensure_parent_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SharedRootEntry;

    #[test]
    fn sanitize_rejects_traversal_and_reserved_names() {
        assert!(is_virtual_or_unroutable_lan_ip(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(is_virtual_or_unroutable_lan_ip(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(!is_virtual_or_unroutable_lan_ip(Ipv4Addr::new(192, 168, 1, 88)));
        assert!(sanitize_relative_path("../secret.txt").is_err());
        assert!(sanitize_relative_path("a/../../b.txt").is_err());
        assert!(sanitize_relative_path("/etc/passwd").is_err());
        assert!(sanitize_relative_path(r"C:\Windows\win.ini").is_err());
        assert!(sanitize_relative_path("docs/CON.txt").is_err());
        assert!(sanitize_relative_path("docs/NUL").is_err());
        assert!(sanitize_relative_path("foo/bar.").is_err());
        assert_eq!(
            sanitize_relative_path("Album/2026/hello world.flac").unwrap(),
            PathBuf::from("Album").join("2026").join("hello world.flac")
        );
    }

    #[test]
    fn blacklist_and_whitelist_policies_enforce_containment() {
        let base = std::env::temp_dir().join("fm-transfer-policy-test");
        let allowed = base.join("Allowed");
        let blocked = base.join("Blocked");
        let inbox = base.join("Inbox");
        let _ = fs::create_dir_all(&allowed);
        let _ = fs::create_dir_all(&blocked);
        let _ = fs::create_dir_all(&inbox);

        let mut cfg = TransferConfig {
            default_receive_dir: inbox.clone(),
            access_mode: ShareAccessMode::Blacklist,
            blacklist_paths: vec![blocked.clone()],
            whitelist_roots: vec![SharedRootEntry {
                id: "w1".into(),
                label: "Allowed".into(),
                path: allowed.clone(),
            }],
            ..TransferConfig::default()
        };
        assert!(is_path_permitted(&cfg, &allowed.join("a.txt")));
        assert!(!is_path_permitted(&cfg, &blocked.join("secret.txt")));

        cfg.access_mode = ShareAccessMode::Whitelist;
        assert!(is_path_permitted(&cfg, &allowed.join("a.txt")));
        assert!(is_path_permitted(&cfg, &inbox.join("recv.txt")));
        assert!(!is_path_permitted(&cfg, &blocked.join("other.txt")));
        let _ = fs::remove_dir_all(&base);
    }
}
