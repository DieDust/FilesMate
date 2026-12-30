//! Common policy for features attached to another application's windows.
//! Only a process image's file name is stored. This is a preference, never
//! an identity or a reason to grant a process additional privileges.
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

pub const SOLIDWORKS: &str = "sldworks.exe";
const MAX_APPS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogMode {
    #[default]
    Inherit,
    FilesMate,
    Shortcuts,
    System,
}

impl DialogMode {
    pub fn auto_pick(self, automatic: bool) -> bool {
        match self {
            Self::Inherit => automatic,
            Self::FilesMate => true,
            Self::Shortcuts | Self::System => false,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub dialogs: DialogMode,
    pub pause_launcher: bool,
}

impl Rule {
    pub const NATIVE: Self = Self {
        dialogs: DialogMode::System,
        pause_launcher: false,
    };
}

/// The original spelling is unimportant. Never match window titles, substrings,
/// directories, command lines or wildcards. Use the same key at import and lookup.
pub fn executable_key(name: &str) -> Option<String> {
    if name.trim() != name
        || name.encode_utf16().count() > 255
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return None;
    }
    let name = name.to_lowercase();
    (name.len() > 4 && name.ends_with(".exe")).then_some(name)
}

/// Includes the visible factory entry. Its initial rule inherits the same global behavior as
/// unlisted apps. An explicit exception takes precedence until reset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AppRules(BTreeMap<String, Rule>);

impl Default for AppRules {
    fn default() -> Self {
        Self(BTreeMap::from([(SOLIDWORKS.to_owned(), Rule::default())]))
    }
}

impl<'de> Deserialize<'de> for AppRules {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut rules = Self::default();
        if let serde_json::Value::Object(entries) = serde_json::Value::deserialize(deserializer)? {
            for (name, value) in entries {
                if let Ok(rule) = serde_json::from_value::<Rule>(value) {
                    rules.set(&name, rule);
                }
            }
        }
        Ok(rules)
    }
}

impl AppRules {
    pub fn is_default(&self) -> bool {
        self.0.len() == 1 && self.0.get(SOLIDWORKS) == Some(&Rule::default())
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&str, Rule)> {
        self.0.iter().map(|(k, v)| (k.as_str(), *v))
    }

    pub fn has_pauses(&self) -> bool {
        self.0.values().any(|r| r.pause_launcher)
    }

    pub fn get(&self, key: &str) -> Option<Rule> {
        self.0.get(key).copied()
    }

    pub fn set(&mut self, name: &str, rule: Rule) -> bool {
        let Some(key) = executable_key(name) else {
            return false;
        };
        if self.0.len() >= MAX_APPS && !self.0.contains_key(&key) {
            return false;
        }
        self.0.insert(key, rule);
        true
    }

    pub fn reset(&mut self, key: &str) {
        if key == SOLIDWORKS {
            self.set(key, Rule::default());
        } else {
            self.0.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_overrides_are_independent_of_the_global_default() {
        for auto in [true, false] {
            assert_eq!(DialogMode::Inherit.auto_pick(auto), auto);
            assert!(DialogMode::FilesMate.auto_pick(auto));
            assert!(!DialogMode::Shortcuts.auto_pick(auto));
            assert!(!DialogMode::System.auto_pick(auto));
        }
    }

    #[test]
    fn exact_names_only_and_no_wildcard_or_path_matching() {
        for bad in [
            "x.dll",
            ".exe",
            "tool.exe ",
            "App.exe.bak",
            "*.exe",
            r"C:\app.exe",
            "a/b.exe",
            "a\nb.exe",
        ] {
            assert_eq!(executable_key(bad), None);
        }
        assert_eq!(
            executable_key("图纸 设计.EXE").as_deref(),
            Some("图纸 设计.exe")
        );
        let mut r = AppRules::default();
        assert!(r.is_default());
        assert!(r.set("SLDWORKS.EXE", Rule::NATIVE));
        assert!(!r.is_default());
        assert_eq!(r.get(SOLIDWORKS), Some(Rule::NATIVE));
        assert_eq!(r.get("other-sldworks.exe"), None);
        r.reset(SOLIDWORKS);
        assert!(r.is_default());
    }

    #[test]
    fn mixed_import_keeps_valid_rules_and_restores_presets() {
        let r: AppRules = serde_json::from_str(
            r#"{
            "TOOL.EXE":{"dialogs":"shortcuts","pause_launcher":true},
            "*.exe":{"dialogs":"system"}, "bad.exe":{"dialogs":"unknown"}
        }"#,
        )
        .unwrap();
        assert_eq!(r.entries().len(), 2);
        assert_eq!(
            r.get("tool.exe"),
            Some(Rule {
                dialogs: DialogMode::Shortcuts,
                pause_launcher: true
            })
        );
        assert_eq!(r.get(SOLIDWORKS), Some(Rule::default()));
        let mut restored: AppRules =
            serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(r, restored);
        restored.reset("tool.exe");
        assert!(restored.is_default() && !restored.has_pauses());
    }

    #[test]
    fn full_list_still_allows_editing_and_removing() {
        let mut r = AppRules::default();
        for n in 1..MAX_APPS {
            assert!(r.set(&format!("app{n}.exe"), Rule::NATIVE));
        }
        assert!(!r.set("extra.exe", Rule::NATIVE));
        assert!(r.set("app1.exe", Rule::default()));
        r.reset("app1.exe");
        assert!(r.set("extra.exe", Rule::NATIVE));
    }
}
