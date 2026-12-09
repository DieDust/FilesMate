use crate::operation_history::{WorkspaceKey, WorkspaceRecord, recorded_now};
use serde_json::Value;
use std::collections::{BTreeSet, VecDeque};

#[derive(Clone)]
struct Field {
    path: Vec<String>,
    before: Option<Value>,
    after: Option<Value>,
}

struct Change {
    step: Step,
    fields: Vec<Field>,
    hidden: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Step {
    pub id: u64,
    pub at_ms: u64,
    pub appearance: bool,
}

fn appearance_label(field: &Field) -> Option<&'static str> {
    let [name] = field.path.as_slice() else { return None; };
    Some(match name.as_str() {
        "font" => "字体",
        "name_size" => "文件/文件夹名称字号",
        "details_size" => "次要信息字号",
        "ui_scale_percent" => "ui.scale.title",
        _ => return None,
    })
}

fn appearance_value(value: Option<&Value>, percent: bool) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) if percent => format!("{number}%"),
        Some(Value::Number(number)) => number.as_f64().map_or_else(|| number.to_string(), |size| size.to_string()),
        _ => "—".into(),
    }
}

impl Change {
    fn appearance_record(&self, restored: bool, undo: Option<u64>) -> Option<WorkspaceRecord> {
        if self.hidden || !self.step.appearance {
            return None;
        }
        let mut fields = self.fields.iter().filter_map(|field| appearance_label(field).map(|label| (field, label)));
        let (field, label) = fields.next()?;
        let (title, subject) = if fields.next().is_none() {
            let percent = label == "ui.scale.title";
            let before = appearance_value(field.before.as_ref(), percent);
            let after = appearance_value(field.after.as_ref(), percent);
            (label, format!("{before} → {after}"))
        } else {
            ("history.workspace.changed_appearance", String::new())
        };
        Some(WorkspaceRecord {
            key: WorkspaceKey::DisplaySettings(self.step.id),
            title,
            subject,
            at_ms: Some(self.step.at_ms),
            restored,
            can_undo: undo == Some(self.step.id),
        })
    }
}

#[derive(Default)]
pub(super) struct History {
    last_id: u64,
    undo: VecDeque<Change>,
    redo: Vec<Change>,
}

fn excluded(path: &[String]) -> bool {
    let at = |index| path.get(index).map_or("", String::as_str);
    match (at(0), at(1)) {
        ("collection", _) | ("context_menu", "known_entries")
        | ("extensions", "shell_menu_icons_v1" | "main_window_placement_v1")
        | ("search", "live_resume_intents" | "history") => true,
        _ => false,
    }
}

fn differences(path: &mut Vec<String>, before: Option<&Value>, after: Option<&Value>, into: &mut Vec<Field>) {
    if before == after || excluded(path) { return; }
    if let (Some(Value::Object(a)), Some(Value::Object(b))) = (before, after) {
        let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
        for key in keys {
            path.push(key.clone());
            differences(path, a.get(key), b.get(key), into);
            path.pop();
        }
    } else if !path.is_empty() {
        into.push(Field { path: path.clone(), before: before.cloned(), after: after.cloned() });
    }
}

impl History {
    pub fn record(&mut self, before: &Value, after: &Value) {
        let mut change = Vec::new();
        differences(&mut Vec::new(), Some(before), Some(after), &mut change);
        if change.is_empty() { return; }
        self.redo.clear();
        if self.undo.len() >= 32 { self.undo.pop_front(); }
        self.last_id += 1;
        let step = Step {
            id: self.last_id,
            at_ms: recorded_now(),
            appearance: change.iter().any(|field| appearance_label(field).is_some()),
        };
        self.undo.push_back(Change { step, fields: change, hidden: false });
    }

    fn current(&self, forward: bool) -> Option<&Change> {
        if forward { self.redo.last() } else { self.undo.back() }
    }

    pub fn target(&self, forward: bool) -> Option<Step> {
        self.current(forward).map(|change| change.step)
    }

    pub fn appearance_records(&self, undo: Option<u64>) -> impl Iterator<Item = WorkspaceRecord> + '_ {
        self.undo.iter().rev().filter_map(move |change| change.appearance_record(false, undo))
            .chain(self.redo.iter().rev().filter_map(|change| change.appearance_record(true, None)))
    }

    pub fn hide_appearance(&mut self, edit: Option<u64>) -> bool {
        let mut changed = false;
        for entry in self.undo.iter_mut().chain(&mut self.redo) {
            if entry.step.appearance && !entry.hidden && edit.is_none_or(|id| id == entry.step.id) {
                entry.hidden = true;
                changed = true;
            }
        }
        changed
    }

    pub fn preview(&self, current: Value, forward: bool) -> Result<Option<Value>, &'static str> {
        let Some(change) = self.current(forward) else { return Ok(None); };
        let mut next = current;
        for field in &change.fields {
            let (name, parents) = field.path.split_last().ok_or("无效的设置撤回记录")?;
            let mut at = &mut next;
            for parent in parents { at = at.get_mut(parent).ok_or("设置已变化，无法应用此记录")?; }
            let target = at.as_object_mut().ok_or("设置已变化，无法应用此记录")?;
            let (expected, replacement) = if forward { (&field.before, &field.after) } else { (&field.after, &field.before) };
            if target.get(name) != expected.as_ref() { return Err("设置已变化，无法应用此记录"); }
            if let Some(value) = replacement {
                target.insert(name.clone(), value.clone());
            } else {
                target.remove(name);
            }
        }
        Ok(Some(next))
    }

    pub fn applied(&mut self, forward: bool) {
        if forward {
            if let Some(step) = self.redo.pop() { self.undo.push_back(step); }
        } else if let Some(step) = self.undo.pop_back() {
            self.redo.push(step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_other_fields_and_restores_a_missing_value() {
        let mut h = History::default();
        let old = json!({"view":{"icons":true},"extensions":{}});
        let edited = json!({"view":{"icons":false},"extensions":{"menu-title":"My item"}});
        h.record(&old, &edited);
        let latest = json!({"view":{"icons":false,"last_preview":14},"extensions":{"menu-title":"My item"}});
        let undo = h.preview(latest.clone(), false).unwrap().unwrap();
        assert_eq!(undo, json!({"view":{"icons":true,"last_preview":14},"extensions":{}}));
        h.applied(false);
        assert_eq!(h.preview(undo, true).unwrap().unwrap(), latest);
    }

    #[test]
    fn passive_index_state_keeps_the_redo_step() {
        let mut h = History::default();
        let old = json!({"search":{"live_resume_intents":[]}, "theme":"a"});
        let edited = json!({"search":{"live_resume_intents":[]}, "theme":"b"});
        h.record(&old, &edited);
        h.applied(false);
        let live = json!({"search":{"live_resume_intents":[3]}, "theme":"a"});
        h.record(&old, &live);
        assert_eq!(h.preview(live, true).unwrap().unwrap(), json!({"search":{"live_resume_intents":[3]}, "theme":"b"}));
    }

    #[test]
    fn appearance_records_follow_the_same_undo_and_redo_step() {
        let mut history = History::default();
        let original = json!({"name_size": 13.0, "details_size": 12.0, "ui_scale_percent": 100, "view": {"icons": true}});
        let larger = json!({"name_size": 17.0, "details_size": 12.0, "ui_scale_percent": 100, "view": {"icons": true}});
        let scaled = json!({"name_size": 17.0, "details_size": 12.0, "ui_scale_percent": 125, "view": {"icons": true}});
        history.record(&original, &larger);
        let font = history.target(false).unwrap();
        history.record(&larger, &scaled);
        let scale = history.target(false).unwrap();
        assert!(font.appearance && scale.appearance);
        let rows: Vec<_> = history.appearance_records(Some(scale.id)).collect();
        assert_eq!(rows[0].subject, "100% → 125%");
        assert!(rows[0].can_undo);
        assert_eq!(rows[1].subject, "13 → 17");
        assert!(!rows[1].can_undo);
        assert_eq!(history.preview(scaled, false).unwrap(), Some(larger));
        history.applied(false);
        assert_eq!(history.target(true).unwrap().id, scale.id);
        let rows: Vec<_> = history.appearance_records(Some(font.id)).collect();
        assert!(rows[0].can_undo && rows[1].restored);
        assert!(history.hide_appearance(Some(scale.id)));
        assert_eq!(history.appearance_records(Some(font.id)).count(), 1);
        assert_eq!(history.target(true).unwrap().id, scale.id);
    }

    #[test]
    fn redo_identifies_the_exact_pending_edit() {
        let mut h = History::default();
        let first = json!({"text": true});
        let second = json!({"text": false});
        let third = json!({"text": false, "sort": "name"});
        h.record(&first, &second);
        let earlier = h.target(false).unwrap().id;
        h.record(&second, &third);
        let later = h.target(false).unwrap().id;
        h.applied(false);
        h.applied(false);
        assert_eq!(h.target(true).map(|step| step.id), Some(earlier));
        h.applied(true);
        assert_eq!(h.target(true).map(|step| step.id), Some(later));
        h.record(&second, &first);
        assert!(h.target(true).is_none());
    }
}
