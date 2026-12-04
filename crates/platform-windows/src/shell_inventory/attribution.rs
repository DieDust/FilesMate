//! Presentation hints from the registered commands for the current native menu.
use super::{Inventory, Reader, Registry, Target, Value, registry};
use fm_contracts::Cancel;
use std::{collections::{BTreeMap, BTreeSet}, time::{Duration, Instant}};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Attribution {
    pub name: String,
    pub verb: String,
    pub icon: Option<String>,
}

fn label_key(label: &str) -> String {
    label.split('\t').next().unwrap_or_default().replace('&', "").trim().to_lowercase()
}

/// Find the saved captions of unconditional verbs registered for an exact file
/// extension. This is a read-only presentation hint. Dispatch still requires
/// the same canonical verb in the live, enabled Shell menu.
pub fn static_file_commands(extension: &str, saved_labels: &[String]) -> BTreeMap<String, String> {
    if extension.is_empty() || extension.len() > 63
        || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        || saved_labels.is_empty()
    {
        return BTreeMap::new();
    }
    let labels = saved_labels.iter().map(|label| (label_key(label), label)).collect::<Vec<_>>();
    let shell = format!("SystemFileAssociations\\.{}\\shell", extension.to_ascii_lowercase());
    let cancel = Cancel::default();
    let mut reader = Reader {
        registry: &registry::Native,
        cancel: &cancel,
        started: Instant::now(),
        reads: 0,
        budget: 192,
        duration: Duration::from_millis(25),
        report: Inventory::empty(),
    };
    let mut matches = BTreeMap::<String, BTreeSet<String>>::new();
    for verb in reader.children(&shell) {
        if reader.stopped() {
            break;
        }
        let key = format!("{shell}\\{verb}");
        let Some(caption) = reader.value(&key, "MUIVerb").or_else(|| reader.value(&key, ""))
            .and_then(Value::text).filter(|caption| !caption.starts_with('@'))
        else {
            continue;
        };
        let caption = label_key(&caption);
        let Some((_, label)) = labels.iter().find(|(key, _)| *key == caption) else {
            continue;
        };
        let command = format!("{key}\\command");
        if [
            "AppliesTo", "CommandStateHandler", "ExplorerCommandHandler", "Extended",
            "LegacyDisable", "ProgrammaticAccessOnly", "SubCommands",
            "ExtendedSubCommandsKey", "SuppressionPolicy", "SuppressionPolicyEx",
        ].iter().any(|flag| reader.value(&key, flag).is_some())
            || reader.value(&command, "DelegateExecute").is_some()
            || reader.children(&key).iter().any(|subkey| {
                matches!(subkey.to_ascii_lowercase().as_str(), "droptarget" | "ddeexec")
            })
            || !reader.value(&command, "").and_then(Value::text)
                .is_some_and(|value| !value.trim().is_empty())
        {
            continue;
        }
        matches.entry((*label).clone()).or_default().insert(verb);
    }
    if reader.report.completion != super::Completion::CompleteWithinScope {
        return BTreeMap::new();
    }
    matches.into_iter().filter_map(|(label, verbs)| {
        (verbs.len() == 1).then(|| (label, verbs.into_iter().next().unwrap()))
    }).collect()
}

fn display_name(raw: String) -> Option<String> {
    let name = raw.trim();
    (!name.is_empty() && name.len() <= 96 && !name.starts_with('@')
        && !name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)))
        .then(|| name.to_owned())
}

fn binary_name(command: &str) -> Option<String> {
    let command = command.trim();
    let binary = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else if command.to_ascii_lowercase().ends_with(".exe") || command.to_ascii_lowercase().ends_with(".dll") {
        command
    } else {
        command.split_ascii_whitespace().next()?
    };
    let (name, extension) = binary.rsplit(['\\', '/']).next()?.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case("exe") && !extension.eq_ignore_ascii_case("dll") {
        return None;
    }
    if ["cmd", "powershell", "pwsh", "rundll32", "explorer", "wscript", "cscript", "mshta", "dllhost"]
        .iter().any(|host| name.eq_ignore_ascii_case(host))
    {
        return None;
    }
    display_name(name.to_owned())
}

fn registered_source(reader: &mut Reader<'_, impl Registry>, key: &str) -> Option<String> {
    let command_key = format!("{key}\\command");
    reader.value(key, "ApplicationName").and_then(Value::text).and_then(display_name)
        .or_else(|| reader.value(key, "ProductName").and_then(Value::text).and_then(display_name))
        .or_else(|| {
            reader.value(key, "InstallationExecutable").and_then(Value::text)
                .or_else(|| reader.value(&command_key, "").and_then(Value::text))
                .and_then(|command| binary_name(&command))
        })
        .or_else(|| {
            let clsid = reader.value(key, "ExplorerCommandHandler").and_then(Value::text)
                .or_else(|| reader.value(&command_key, "DelegateExecute").and_then(Value::text))?;
            if clsid.len() != 38 || !clsid.starts_with('{') || !clsid.ends_with('}')
                || !clsid[1..37].bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
            {
                return None;
            }
            let key = format!("CLSID\\{clsid}");
            reader.value(&key, "").and_then(Value::text).and_then(display_name)
                .or_else(|| {
                    reader.value(&format!("{key}\\InprocServer32"), "").and_then(Value::text)
                        .and_then(|command| binary_name(&command))
                })
        })
}

pub(crate) fn command_sources(
    target: &Target,
    entries: impl IntoIterator<Item = (String, Option<String>)>,
) -> BTreeMap<String, Attribution> {
    let wanted = entries.into_iter().map(|(label, verb)| (label_key(&label), label, verb))
        .filter(|(key, _, _)| !key.is_empty()).collect::<Vec<_>>();
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    let Ok(mut classes) = target.classes() else { return BTreeMap::new(); };
    let cancel = Cancel::default();
    let mut reader = Reader {
        registry: &registry::Native, cancel: &cancel, started: Instant::now(),
        reads: 0, budget: 384, duration: Duration::from_millis(35), report: Inventory::empty(),
    };
    for extension in classes.clone().into_iter().filter(|class| class.starts_with('.')) {
        if let Some(progid) = reader.value(&extension, "").and_then(Value::text).and_then(display_name) {
            if !classes.iter().any(|class| class.eq_ignore_ascii_case(&progid)) {
                classes.push(progid);
            }
        }
    }
    let mut exact = BTreeMap::<&str, BTreeSet<Attribution>>::new();
    let mut captions = BTreeMap::<&str, BTreeSet<Attribution>>::new();
    for class in classes {
        if reader.stopped() { break; }
        let shell = format!("{class}\\shell");
        for verb in reader.children(&shell) {
            if reader.stopped() { break; }
            let key = format!("{shell}\\{verb}");
            let title = reader.value(&key, "MUIVerb").and_then(Value::text)
                .or_else(|| reader.value(&key, "").and_then(Value::text)).map(|label| label_key(&label));
            let matches = wanted.iter().filter_map(|(label_key, label, canonical)| {
                let by_verb = canonical.as_deref().is_some_and(|canonical| canonical.eq_ignore_ascii_case(&verb));
                (by_verb || title.as_ref() == Some(label_key)).then_some((label.as_str(), by_verb))
            }).collect::<Vec<_>>();
            if matches.is_empty() { continue; }
            if let Some(source) = registered_source(&mut reader, &key) {
                let source = Attribution {
                    name: source,
                    verb: verb.clone(),
                    icon: reader.value(&key, "Icon").and_then(Value::text)
                        .filter(|path| path.len() <= 2048),
                };
                for (label, by_verb) in matches {
                    let origins = if by_verb { &mut exact } else { &mut captions };
                    origins.entry(label).or_default().insert(source.clone());
                }
            }
        }
    }
    wanted.iter().filter_map(|(_, label, _)| {
        let sources = exact.get(label.as_str()).or_else(|| captions.get(label.as_str()))?;
        (sources.len() == 1).then(|| (label.clone(), sources.first().unwrap().clone()))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_source_is_a_registered_binary_and_not_a_wrapper() {
        assert_eq!(binary_name(r#""D:\Snow Shot\SnowShot.exe" --edit "%1""#).as_deref(), Some("SnowShot"));
        assert_eq!(binary_name(r#"D:\Tools\FS PDF Compressor.exe"#).as_deref(), Some("FS PDF Compressor"));
        assert!(binary_name(r#""C:\Windows\System32\rundll32.exe" a.dll,Launch"#).is_none());
        assert_eq!(label_key("Edit &image\tCtrl+E"), "edit image");
    }
}
