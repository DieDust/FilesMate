//! Only called on a background thread from the integrations page. Never walk a disk.
use super::*;

fn value(key: &Key, name: &str) -> Option<String> {
    let field: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
    let mut data = [0u16; 2048];
    let mut bytes = std::mem::size_of_val(&data) as u32;
    let mut kind = 0;
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            field.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 || !matches!(kind, 1 | 2) || bytes % 2 != 0 {
        return None;
    }
    let text = String::from_utf16(data.get(..bytes as usize / 2)?.strip_suffix(&[0])?).ok()?;
    if text.contains('\0') {
        return None;
    }
    if kind == 2 {
        expand(&text).ok()
    } else {
        Some(text)
    }
}

pub fn tool_paths(known: &[&str]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut add = |path: PathBuf| {
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| known.iter().any(|k| k.eq_ignore_ascii_case(n)))
            && native::local_path(&path)
            && !found.contains(&path)
            && path.is_file()
        {
            found.push(path)
        }
    };
    for hive in [-2147483647isize, -2147483646isize] {
        for view in [0x100, 0x200] {
            for name in known {
                if let Ok(key) = open(
                    hive as HKey,
                    &format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{name}"),
                    view,
                ) && let Ok((Target::Path(path), _)) = target(&key)
                {
                    add(path.into())
                }
            }
            let Ok(parent) = open(
                hive as HKey,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
                view,
            ) else {
                continue;
            };
            for index in 0..4096 {
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                let status = unsafe {
                    RegEnumKeyExW(
                        parent.0,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                };
                if status != 0 {
                    break;
                }
                let Ok(subkey) = String::from_utf16(&name[..len as usize]) else {
                    continue;
                };
                let Ok(key) = open(parent.0, &subkey, view) else {
                    continue;
                };
                if let Some(icon) = value(&key, "DisplayIcon") {
                    let icon = icon
                        .rsplit_once(',')
                        .filter(|(_, n)| n.trim().parse::<i32>().is_ok())
                        .map_or(icon.as_str(), |(p, _)| p);
                    add(PathBuf::from(icon.trim().trim_matches('"')));
                }
                if let Some(dir) = value(&key, "InstallLocation") {
                    let dir = PathBuf::from(dir.trim().trim_matches('"'));
                    let Some(folder) = dir.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    for exe in known {
                        if folder.eq_ignore_ascii_case(exe.trim_end_matches(".exe")) {
                            add(dir.join(exe))
                        }
                    }
                }
            }
        }
    }
    found
}
