//! New Rust rule/preview implementation; contains no mutation operation.
use fm_contracts::*;
use std::collections::HashMap;
pub fn validate_rule(rule: &RenameRule) -> Result<(), String> {
    let bytes = serde_json::to_vec(rule).map_err(|e| e.to_string())?.len();
    if bytes > 16 * 1024
        || rule.number_width > 10
        || rule.number_start.is_some_and(|n| n > 1_000_000_000)
    {
        return Err("重命名规则超过16KiB或编号范围".into());
    }
    Ok(())
}
fn expression(rule: &RenameRule) -> Result<Option<regex::Regex>, String> {
    let pattern = rule
        .regex
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_owned())
        .or_else(|| (!rule.find.is_empty()).then(|| regex::escape(&rule.find)));
    pattern
        .map(|pattern| {
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(rule.regex.is_none() && !rule.case_sensitive)
                .size_limit(256 * 1024)
                .dfa_size_limit(1024 * 1024)
                .build()
                .map_err(|e| format!("正则规则无效或超限：{e}"))
        })
        .transpose()
}
pub fn names(files: &[(LocatedFile, bool)], rule: &RenameRule) -> Result<Vec<String>, String> {
    validate_rule(rule)?;
    if files.is_empty() || files.len() > DIRECTORY_OPERATION_LIMIT {
        return Err("批量重命名需要1至1024个捕获对象".into());
    }
    let regex = expression(rule)?;
    let mut names = Vec::with_capacity(files.len());
    for (index, (file, directory)) in files.iter().enumerate() {
        let original = file
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("当前批量规则需要Unicode文件名；不更改原对象")?;
        // Windows-style last-dot extension, including leading-dot files.
        let (stem, extension) = if *directory {
            (original, "")
        } else if let Some(dot) = original.rfind('.') {
            (&original[..dot], &original[dot..])
        } else {
            (original, "")
        };
        let mut name = rule.base_name.clone().unwrap_or_else(|| {
            if rule.include_extension {
                original.to_owned()
            } else {
                stem.to_owned()
            }
        });
        if let Some(regex) = &regex {
            if rule.regex.as_ref().is_some_and(|s| !s.is_empty()) {
                name = regex
                    .replace_all(&name, rule.regex_replacement.as_str())
                    .into_owned()
            } else {
                name = regex
                    .replace_all(&name, regex::NoExpand(&rule.replace))
                    .into_owned()
            }
        }
        name = format!("{}{}{}", rule.prefix, name, rule.suffix);
        if let Some(start) = rule.number_start {
            let n = start.checked_add(index as u64).ok_or("编号溢出")?;
            let number = format!("{n:0width$}", width = rule.number_width as usize);
            match rule.number_position {
                RenameNumberPosition::Prefix => {
                    name = format!("{number}{}{name}", rule.number_separator);
                }
                RenameNumberPosition::Suffix => {
                    name.push_str(&rule.number_separator);
                    name.push_str(&number);
                }
            }
        }
        name = match rule.case {
            RenameCase::Preserve => name,
            RenameCase::Upper => name.to_uppercase(),
            RenameCase::Lower => name.to_lowercase(),
        };
        if !rule.include_extension {
            name.push_str(extension)
        }
        names.push(name);
    }
    Ok(names)
}
pub fn preview(
    files: &[LocatedFile],
    rule: RenameRule,
    cancel: &Cancel,
) -> Result<RenamePlan, String> {
    validate_rule(&rule)?;
    if files.is_empty() || files.len() > DIRECTORY_OPERATION_LIMIT {
        return Err("批量源数量必须为1至1024".into());
    }
    let mut inspected = Vec::with_capacity(files.len());
    let mut parents = Vec::with_capacity(files.len());
    for file in files {
        if cancel.is_cancelled() {
            return Err("批量预览已取消".into());
        }
        let path = file.path.parent().ok_or("捕获源父目录不存在")?;
        let lease = file_reads().enter(path, true, cancel)?;
        fm_platform_windows::verify(file).map_err(|e| e.to_string())?;
        let entry = fm_platform_windows::inspect(&file.path).map_err(|e| e.to_string())?;
        if entry.is_link {
            return Err("批量重命名不接受链接对象".into());
        }
        parents.push(fm_platform_windows::locate(path).map_err(|e| e.to_string())?);
        inspected.push((file.clone(), entry.is_dir));
        if lease.cancel.is_cancelled() {
            return Err("预览为已捕获文件操作暂停".into());
        }
    }
    let proposed = names(&inspected, &rule)?;
    let mut targets = Vec::with_capacity(files.len());
    let sources = files
        .iter()
        .map(|f| (path_key(&f.path), f.id))
        .collect::<HashMap<_, _>>();
    let mut grouped = HashMap::<String, Vec<usize>>::new();
    for (index, ((source, parent), name)) in files.iter().zip(parents).zip(proposed).enumerate() {
        let destination = parent.path.join(&name);
        let mut error = crate::coordinator::validate_name(&name)
            .err()
            .map(|e| e.to_string());
        if error.is_none() {
            let _lease = file_reads().enter(&parent.path, false, cancel)?;
            fm_platform_windows::verify(&parent).map_err(|e| e.to_string())?;
            match std::fs::symlink_metadata(&destination) {
                Ok(_) => {
                    if !sources.contains_key(&path_key(&destination)) {
                        error = Some("目标已被未选中的对象占用；不覆盖".into())
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => error = Some(format!("目标状态无法确认：{e}")),
            }
        }
        grouped
            .entry(path_key(&destination))
            .or_default()
            .push(index);
        let unchanged = source.path.file_name() == Some(std::ffi::OsStr::new(&name));
        targets.push(RenameTarget {
            source: source.clone(),
            parent,
            name,
            unchanged,
            error,
        });
    }
    for indices in grouped.values().filter(|v| v.len() > 1) {
        for &i in indices {
            targets[i].error = Some("多个选中对象得到相同目标名".into())
        }
    }
    for (i, a) in files.iter().enumerate() {
        for b in &files[i + 1..] {
            if a.id == b.id || a.path.starts_with(&b.path) || b.path.starts_with(&a.path) {
                for t in &mut targets {
                    t.error = Some("重复或祖先/子孙来源不能作为同一批次".into())
                }
            }
        }
    }
    let plan = RenamePlan {
        schema: 1,
        rule,
        targets,
    };
    if serde_json::to_vec(&plan).map_err(|e| e.to_string())?.len() > MAX_FRAME_BYTES {
        return Err("批量预览超过1MiB，未截断".into());
    }
    Ok(plan)
}
