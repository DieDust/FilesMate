use serde_json::Value;
use std::collections::{BTreeSet, VecDeque};

#[derive(Clone)]
struct Field {
    path: Vec<String>,
    before: Option<Value>,
    after: Option<Value>,
}

struct Change {
    id: u64,
    fields: Vec<Field>,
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
        self.undo.push_back(Change { id: self.last_id, fields: change });
    }

    fn current(&self, forward: bool) -> Option<&Change> {
        if forward { self.redo.last() } else { self.undo.back() }
    }

    pub fn target(&self, forward: bool) -> Option<u64> {
        self.current(forward).map(|change| change.id)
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
    fn redo_identifies_the_exact_pending_edit() {
        let mut h = History::default();
        let first = json!({"text": true});
        let second = json!({"text": false});
        let third = json!({"text": false, "sort": "name"});
        h.record(&first, &second);
        let earlier = h.target(false).unwrap();
        h.record(&second, &third);
        let later = h.target(false).unwrap();
        h.applied(false);
        h.applied(false);
        assert_eq!(h.target(true), Some(earlier));
        h.applied(true);
        assert_eq!(h.target(true), Some(later));
        h.record(&second, &first);
        assert_eq!(h.target(true), None);
    }
}
