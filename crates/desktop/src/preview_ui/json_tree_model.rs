//! Bounded JSON tree projection preserving property order and numeric spelling.
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::{collections::BTreeSet, fmt};

const MAX_NODES: usize = 4096;
const MAX_SOURCE_BYTES: usize = 512 * 1024;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind { Object, Array, Text, Number, Literal }

pub(super) struct Node {
    pub label: String,
    pub value: String,
    pub kind: Kind,
    children: Vec<usize>,
}
impl Node {
    pub(super) fn can_expand(&self) -> bool { !self.children.is_empty() }
    pub(super) fn children_slice(&self) -> &[usize] { &self.children }
}

pub(super) struct Tree { pub nodes: Vec<Node> }
impl Tree {
    pub(super) fn parse(source: &str) -> Option<Self> {
        if source.len() > MAX_SOURCE_BYTES { return None; }
        let root = serde_json::from_str::<&RawValue>(source.strip_prefix('\u{feff}').unwrap_or(source)).ok()?;
        let mut tree = Self { nodes: Vec::new() };
        tree.insert(String::new(), root, 0)?;
        Some(tree)
    }

    fn insert(&mut self, label: String, raw: &RawValue, depth: usize) -> Option<usize> {
        if self.nodes.len() == MAX_NODES || depth > MAX_DEPTH { return None; }
        let source = raw.get();
        let kind = match source.as_bytes().first()? {
            b'{' => Kind::Object,
            b'[' => Kind::Array,
            b'"' => Kind::Text,
            b'-' | b'0'..=b'9' => Kind::Number,
            _ => Kind::Literal,
        };
        let index = self.nodes.len();
        self.nodes.push(Node { label, kind, value: String::new(), children: Vec::new() });
        if matches!(kind, Kind::Object | Kind::Array) {
            let Members(members) = serde_json::from_str::<Members<'_>>(source).ok()?;
            let value = if kind == Kind::Object { format!("{{{}}}", members.len()) } else { format!("[{}]", members.len()) };
            let children = members.into_iter().map(|(label, raw)| self.insert(label, raw, depth + 1))
                .collect::<Option<Vec<_>>>()?;
            self.nodes[index].value = value;
            self.nodes[index].children = children;
        } else {
            self.nodes[index].value = clipped(source);
        }
        Some(index)
    }

    pub(super) fn ancestors_of(&self, target: usize) -> Vec<usize> {
        fn dfs(tree: &Tree, node: usize, target: usize, path: &mut Vec<usize>) -> bool {
            if node == target { return true; }
            path.push(node);
            for &child in &tree.nodes[node].children {
                if dfs(tree, child, target, path) { return true; }
            }
            path.pop();
            false
        }
        let mut path = Vec::new();
        if !self.nodes.is_empty() {
            dfs(self, 0, target, &mut path);
        }
        path
    }

    pub(super) fn visible(&self, collapsed: &BTreeSet<usize>) -> Vec<(usize, usize)> {
        let mut rows = Vec::new();
        let mut pending = vec![(0, 0)];
        while let Some((node, depth)) = pending.pop() {
            rows.push((node, depth));
            if !collapsed.contains(&node) {
                pending.extend(self.nodes[node].children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        rows
    }
}

fn clipped(value: &str) -> String {
    match value.char_indices().nth(256) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value.to_owned(),
    }
}

struct Members<'a>(Vec<(String, &'a RawValue)>);
impl<'de: 'a, 'a> Deserialize<'de> for Members<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(MembersVisitor)
    }
}
struct MembersVisitor;
impl<'de> Visitor<'de> for MembersVisitor {
    type Value = Members<'de>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("a JSON object or array") }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut result = Vec::new();
        while let Some((name, raw)) = map.next_entry::<String, &'de RawValue>()? {
            if result.len() == MAX_NODES { return Err(de::Error::custom("JSON structure limit")); }
            let label = serde_json::to_string(&clipped(&name)).map_err(de::Error::custom)?;
            result.push((label, raw));
        }
        Ok(Members(result))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut result = Vec::new();
        while let Some(raw) = seq.next_element::<&'de RawValue>()? {
            if result.len() == MAX_NODES { return Err(de::Error::custom("JSON structure limit")); }
            result.push((result.len().to_string(), raw));
        }
        Ok(Members(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_json_gets_a_tree_and_number_spelling_is_unchanged() {
        assert!(Tree::parse("{\"open\": [1,").is_none());
        assert!(Tree::parse("{\"valid\": true} trailing").is_none());
        let tree = Tree::parse(r#"{"z":1.00000000000000001,"a":[true,null],"x":"✅"}"#).unwrap();
        assert_eq!(tree.nodes[1].label, "\"z\"");
        assert_eq!(tree.nodes[1].value, "1.00000000000000001");
        assert_eq!(tree.nodes[2].label, "\"a\"");
        let mut collapsed = BTreeSet::new();
        let all_rows = [(0, 0), (1, 1), (2, 1), (3, 2), (4, 2), (5, 1)];
        assert_eq!(tree.visible(&collapsed), all_rows);
        collapsed.insert(2);
        let array_folded = [(0, 0), (1, 1), (2, 1), (5, 1)];
        assert_eq!(tree.visible(&collapsed), array_folded);
        collapsed.insert(0);
        assert_eq!(tree.visible(&collapsed), [(0, 0)]);
        collapsed.remove(&0);
        assert_eq!(tree.visible(&collapsed), array_folded);
        collapsed.remove(&2);
        assert_eq!(tree.visible(&collapsed), all_rows);
    }

    #[test]
    fn oversized_and_deep_trees_fall_back_without_a_partial_tree() {
        let array = format!("[{}0]", "0,".repeat(MAX_NODES));
        assert!(Tree::parse(&array).is_none());
        let nested = format!("{}0{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
        assert!(Tree::parse(&nested).is_none());
        assert_eq!(Tree::parse("\"plain scalar\"").unwrap().nodes[0].value, "\"plain scalar\"");
    }
}
