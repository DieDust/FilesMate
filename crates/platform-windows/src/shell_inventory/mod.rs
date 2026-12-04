//! Bounded registration inventory only. Does not load COM servers, query an HMENU,
//! expand command strings, invoke verbs, or change registry/association state.
//! HKCR is the merged view for this process bitness; registrations are not evidence
//! of applicability, publisher identity, enabled extensions or Windows 11 menu parity.
use fm_contracts::Cancel;
use serde::Serialize;
use std::time::{Duration, Instant};
#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod attribution;
#[cfg(windows)]
pub(crate) use attribution::command_sources;
#[cfg(windows)]
pub use attribution::static_file_commands;

const MAX_RECORDS: usize = 1024;
const MAX_CHILDREN: usize = 256;
const MAX_READS: usize = 8192;
const MAX_DIAGNOSTICS: usize = 32;

#[derive(Clone, Debug)]
pub enum Target {
    Files { extensions: Vec<String> },
    Directory,
    DirectoryBackground,
}
impl Target {
    fn classes(&self) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = match self {
            Self::Directory => vec![
                "AllFilesystemObjects".into(),
                "Folder".into(),
                "Directory".into(),
            ],
            Self::DirectoryBackground => vec!["Directory\\Background".into()],
            Self::Files { extensions } => {
                if extensions.len() > 16 {
                    return Err("At most 16 extension classes may be inspected".into());
                }
                let mut classes = vec!["*".into(), "AllFilesystemObjects".into()];
                for extension in extensions {
                    if !extension.starts_with('.')
                        || extension.len() < 2
                        || extension.len() > 64
                        || extension
                            .chars()
                            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
                    {
                        return Err("Invalid file extension class".into());
                    }
                    let extension = extension.to_lowercase();
                    classes.push(extension.clone());
                    classes.push(format!("SystemFileAssociations\\{extension}"));
                }
                classes
            }
        };
        let mut seen = std::collections::HashSet::new();
        out.retain(|key| seen.insert(key.to_lowercase()));
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Kind {
    StaticVerb,
    ContextHandler,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Registration {
    pub class: String,
    pub name: String,
    pub kind: Kind,
    /// May be an indirect resource string, not a localized menu label.
    pub label_hint: Option<String>,
    pub clsid_hint: Option<String>,
    pub extended: bool,
    pub suppressed: bool,
    pub cascade: bool,
    pub delegated: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Completion {
    CompleteWithinScope,
    Partial,
    Cancelled,
    Unsupported,
}
#[derive(Clone, Debug, Serialize)]
pub struct Inventory {
    pub completion: Completion,
    pub classes: Vec<String>,
    pub registrations: Vec<Registration>,
    pub diagnostics: Vec<String>,
    pub registry_reads: usize,
    pub process_bits: u32,
}
impl Inventory {
    fn empty() -> Self {
        Self {
            completion: Completion::CompleteWithinScope,
            classes: Vec::new(),
            registrations: Vec::new(),
            diagnostics: Vec::new(),
            registry_reads: 0,
            process_bits: usize::BITS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Text(String),
    Other,
}
impl Value {
    fn text(self) -> Option<String> {
        if let Self::Text(s) = self {
            Some(s)
        } else {
            None
        }
    }
}
#[derive(Default)]
struct Children {
    names: Vec<String>,
    truncated: bool,
}
trait Registry {
    fn children(&self, key: &str) -> Result<Children, String>;
    fn value(&self, key: &str, name: &str) -> Result<Option<Value>, String>;
}

struct Reader<'a, R> {
    registry: &'a R,
    cancel: &'a Cancel,
    started: Instant,
    reads: usize,
    budget: usize,
    duration: Duration,
    report: Inventory,
}
impl<R: Registry> Reader<'_, R> {
    fn note(&mut self, error: String) {
        if self.report.completion != Completion::Cancelled {
            self.report.completion = Completion::Partial;
        }
        if self.report.diagnostics.len() < MAX_DIAGNOSTICS {
            self.report.diagnostics.push(error);
        }
    }
    fn check(&mut self) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            self.report.completion = Completion::Cancelled;
            return Err("Inventory cancelled".into());
        }
        if self.reads >= self.budget || self.started.elapsed() >= self.duration {
            return Err("Inventory read/time budget exhausted".into());
        }
        self.reads += 1;
        Ok(())
    }
    fn value(&mut self, key: &str, name: &str) -> Option<Value> {
        match self.check().and_then(|_| self.registry.value(key, name)) {
            Ok(value) => value,
            Err(error) => {
                self.note(format!("{key}: {error}"));
                None
            }
        }
    }
    fn children(&mut self, key: &str) -> Vec<String> {
        match self.check().and_then(|_| self.registry.children(key)) {
            Ok(list) => {
                if list.truncated || list.names.len() > MAX_CHILDREN {
                    self.note(format!("{key}: child limit reached"));
                }
                let mut names = Vec::new();
                for name in list.names.into_iter().take(MAX_CHILDREN) {
                    if name.is_empty()
                        || name.len() > 1024
                        || name
                            .chars()
                            .any(|c| c.is_control() || c == '\\' || c == '/')
                    {
                        self.note(format!("{key}: unsupported subkey name omitted"));
                    } else {
                        names.push(name);
                    }
                }
                names
            }
            Err(error) => {
                self.note(format!("{key}: {error}"));
                Vec::new()
            }
        }
    }
    fn stopped(&mut self) -> bool {
        if self.cancel.is_cancelled() {
            self.report.completion = Completion::Cancelled;
            true
        } else if self.reads >= self.budget
            || self.started.elapsed() >= self.duration
            || self.report.registrations.len() >= MAX_RECORDS
        {
            self.note("Inventory budget reached; remaining classes were not scanned".into());
            true
        } else {
            false
        }
    }
}

fn enumerate<R: Registry>(
    registry: &R,
    target: &Target,
    cancel: &Cancel,
    budget: usize,
    duration: Duration,
) -> Result<Inventory, String> {
    let mut classes = target.classes()?;
    let mut reader = Reader {
        registry,
        cancel,
        started: Instant::now(),
        reads: 0,
        budget,
        duration,
        report: Inventory::empty(),
    };
    // These are registration hints, not the user's effective default association.
    let extension_classes: Vec<_> = classes
        .iter()
        .filter(|c| c.starts_with('.'))
        .cloned()
        .collect();
    for extension in extension_classes {
        if reader.stopped() {
            break;
        }
        if let Some(prog_id) = reader.value(&extension, "").and_then(Value::text) {
            if !prog_id.is_empty()
                && prog_id.len() <= 255
                && !prog_id
                    .chars()
                    .any(|c| c.is_control() || "\\/:*?".contains(c))
            {
                if !classes.iter().any(|c| c.eq_ignore_ascii_case(&prog_id)) {
                    classes.push(prog_id);
                }
            } else {
                reader.note(format!("{extension}: invalid ProgID hint"));
            }
        }
    }
    'scan: for class in classes {
        if reader.stopped() {
            break;
        }
        reader.report.classes.push(class.clone());
        for (suffix, kind) in [
            ("shell", Kind::StaticVerb),
            ("shellex\\ContextMenuHandlers", Kind::ContextHandler),
        ] {
            let parent = format!("{class}\\{suffix}");
            for name in reader.children(&parent) {
                if reader.stopped() {
                    break 'scan;
                }
                let key = format!("{parent}\\{name}");
                let mut item = Registration {
                    class: class.clone(),
                    name,
                    kind: kind.clone(),
                    label_hint: None,
                    clsid_hint: None,
                    extended: false,
                    suppressed: false,
                    cascade: false,
                    delegated: false,
                };
                match kind {
                    Kind::ContextHandler => {
                        item.clsid_hint = reader.value(&key, "").and_then(Value::text)
                    }
                    Kind::StaticVerb => {
                        item.label_hint = reader
                            .value(&key, "MUIVerb")
                            .and_then(Value::text)
                            .or_else(|| reader.value(&key, "").and_then(Value::text));
                        item.clsid_hint = reader
                            .value(&key, "ExplorerCommandHandler")
                            .and_then(Value::text);
                        item.extended = reader.value(&key, "Extended").is_some();
                        item.suppressed = reader.value(&key, "LegacyDisable").is_some()
                            | reader.value(&key, "ProgrammaticAccessOnly").is_some();
                        item.cascade = reader.value(&key, "SubCommands").is_some()
                            | reader.value(&key, "ExtendedSubCommandsKey").is_some();
                        item.delegated = item.clsid_hint.is_some()
                            || reader
                                .value(&format!("{key}\\command"), "DelegateExecute")
                                .is_some();
                    }
                }
                reader.report.registrations.push(item);
            }
        }
    }
    // Detect cancellation/time exhaustion after the last blocking OS read too.
    if cancel.is_cancelled() {
        reader.report.completion = Completion::Cancelled;
    } else if reader.started.elapsed() >= duration {
        reader.note("Inventory time budget reached".into());
    }
    reader.report.registry_reads = reader.reads;
    Ok(reader.report)
}

/// Run off the UI thread. Cooperative two-second/read limits cannot interrupt a
/// blocking registry syscall; the caller must retain its worker slot until return.
/// No filenames or user file contents are accessed; target contains class names only.
pub fn read_inventory(target: &Target, cancel: &Cancel) -> Result<Inventory, String> {
    #[cfg(windows)]
    {
        enumerate(
            &registry::Native,
            target,
            cancel,
            MAX_READS,
            Duration::from_secs(2),
        )
    }
    #[cfg(not(windows))]
    {
        target.classes()?;
        let mut out = Inventory::empty();
        out.completion = Completion::Unsupported;
        out.diagnostics
            .push("Windows registry unavailable on this platform".into());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    #[derive(Default)]
    struct Fake {
        keys: BTreeMap<String, Vec<String>>,
        values: BTreeMap<(String, String), Value>,
        deny: Option<String>,
    }
    impl Registry for Fake {
        fn children(&self, key: &str) -> Result<Children, String> {
            if self.deny.as_deref() == Some(key) {
                return Err("Access denied".into());
            }
            Ok(Children {
                names: self.keys.get(key).cloned().unwrap_or_default(),
                truncated: false,
            })
        }
        fn value(&self, key: &str, name: &str) -> Result<Option<Value>, String> {
            Ok(self.values.get(&(key.into(), name.into())).cloned())
        }
    }
    fn file_target() -> Target {
        Target::Files {
            extensions: vec![".TXT".into(), ".txt".into()],
        }
    }
    fn run(fake: &Fake) -> Inventory {
        enumerate(
            fake,
            &file_target(),
            &Cancel::default(),
            MAX_READS,
            Duration::from_secs(2),
        )
        .unwrap()
    }
    #[test]
    fn shell_inventory_records_registration_metadata_without_commands_or_activation() {
        let mut fake = Fake::default();
        fake.keys
            .insert("*\\shell".into(), vec!["private-verb".into()]);
        fake.values.insert(
            ("*\\shell\\private-verb".into(), "MUIVerb".into()),
            Value::Text("@unresolved.dll,-1".into()),
        );
        for name in ["Extended", "LegacyDisable", "SubCommands"] {
            fake.values
                .insert(("*\\shell\\private-verb".into(), name.into()), Value::Other);
        }
        fake.values.insert(
            (".txt".into(), "".into()),
            Value::Text("Private.Text".into()),
        );
        fake.keys.insert(
            "Private.Text\\shellex\\ContextMenuHandlers".into(),
            vec!["handler".into()],
        );
        fake.values.insert(
            (
                "Private.Text\\shellex\\ContextMenuHandlers\\handler".into(),
                "".into(),
            ),
            Value::Text("{untrusted-clsid-hint}".into()),
        );
        let result = run(&fake);
        assert_eq!(result.completion, Completion::CompleteWithinScope);
        assert_eq!(result.registrations.len(), 2);
        assert_eq!(result.classes.iter().filter(|c| *c == ".txt").count(), 1);
        assert!(
            result.registrations[0].extended
                && result.registrations[0].suppressed
                && result.registrations[0].cascade
        );
        assert_eq!(
            result.registrations[0].label_hint.as_deref(),
            Some("@unresolved.dll,-1")
        );
        assert_eq!(result.registrations[1].kind, Kind::ContextHandler);
    }
    #[test]
    fn shell_inventory_preserves_partial_denied_reads_and_bounded_results() {
        let mut fake = Fake {
            deny: Some("*\\shell".into()),
            ..Default::default()
        };
        fake.keys.insert(
            "AllFilesystemObjects\\shellex\\ContextMenuHandlers".into(),
            (0..300).map(|n| format!("handler-{n}")).collect(),
        );
        let result = run(&fake);
        assert_eq!(result.completion, Completion::Partial);
        assert_eq!(result.registrations.len(), MAX_CHILDREN);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|s| s.contains("Access denied"))
        );
        let result = enumerate(
            &fake,
            &file_target(),
            &Cancel::default(),
            1,
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(result.completion, Completion::Partial);
        assert_eq!(result.registry_reads, 1);
    }
    #[test]
    fn shell_inventory_rejects_path_injection_and_honors_cancel_before_read() {
        let mut fake = Fake::default();
        fake.keys
            .insert("*\\shell".into(), vec!["invalid\\nested".into()]);
        let partial = run(&fake);
        assert_eq!(partial.completion, Completion::Partial);
        assert!(partial.registrations.is_empty());
        for extension in [
            "txt",
            ".",
            ".txt\\shell",
            ".txt\0",
            ".txt/child",
            ".*",
            ".txt:ads",
        ] {
            assert!(
                Target::Files {
                    extensions: vec![extension.into()]
                }
                .classes()
                .is_err()
            );
        }
        let cancel = Cancel::default();
        cancel.cancel();
        let result = enumerate(
            &Fake::default(),
            &file_target(),
            &cancel,
            MAX_READS,
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(result.completion, Completion::Cancelled);
        assert_eq!(result.registry_reads, 0);
        let result = enumerate(
            &Fake::default(),
            &file_target(),
            &Cancel::default(),
            MAX_READS,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(result.completion, Completion::Partial);
        assert_eq!(result.registry_reads, 0);
    }
}
