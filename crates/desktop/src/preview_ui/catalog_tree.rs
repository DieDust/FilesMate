//! A view of the admitted archive catalog. Name ranges borrow the original member strings.
use std::{collections::BTreeSet, ops::Range};

const SEPARATORS: [char; 2] = ['/', '\\'];
const MAX_DEPTH: usize = 12;

pub(super) struct Member<'a> {
    pub path: &'a str,
    pub is_dir: bool,
    pub size: Option<u64>,
}

pub(super) struct Node {
    pub source: usize,
    label: Range<usize>,
    pub is_dir: bool,
    pub size: Option<u64>,
    complete_directory: bool,
    children: Vec<usize>,
}

impl Node {
    pub fn name<'a>(&self, source: &'a str) -> &'a str {
        &source[self.label.clone()]
    }

    pub fn path<'a>(&self, source: &'a str) -> &'a str {
        &source[..self.label.end]
    }

    pub fn can_expand(&self) -> bool {
        !self.children.is_empty()
    }

    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    pub fn children_slice(&self) -> &[usize] {
        &self.children
    }
}

#[derive(Default)]
pub(super) struct Tree {
    pub nodes: Vec<Node>,
    roots: Vec<usize>,
}

impl Tree {
    pub fn build<'a>(count: usize, complete: bool, member: impl Fn(usize) -> Member<'a>) -> Self {
        let mut tree = Self::default();
        for source in 0..count {
            let Member { path, is_dir, size } = member(source);
            let trimmed = if is_dir { path.trim_end_matches(SEPARATORS) } else { path };
            let offset = usize::from(trimmed.starts_with("./")) * 2;
            let relative = &trimmed[offset..];
            if relative.split(SEPARATORS).any(|part| {
                part.is_empty() || part == "." || part == ".." || part.contains(':')
            }) {
                tree.push(None, Node {
                    source, label: 0..path.len(), is_dir, size,
                    complete_directory: false, children: Vec::new(),
                });
                continue;
            }
            let mut start = offset;
            let mut parent = None;
            for _ in 0..MAX_DEPTH {
                let Some((component, _)) = trimmed[start..].split_once(SEPARATORS) else { break };
                let end = start + component.len();
                parent = Some(tree.directory(parent, source, start..end, &member));
                start = end + 1;
            }
            let label = start..trimmed.len();
            if is_dir {
                tree.directory(parent, source, label, &member);
            } else {
                tree.push(parent, Node {
                    source, label, is_dir, size, complete_directory: false, children: Vec::new(),
                });
            }
        }
        if complete {
            // Parents precede children in this array. Unknown sizes cannot become totals.
            for index in (0..tree.nodes.len()).rev() {
                if tree.nodes[index].complete_directory {
                    tree.nodes[index].size = tree.nodes[index].children.iter().try_fold(0u64, |sum, child| {
                        sum.checked_add(tree.nodes[*child].size?)
                    });
                }
            }
        }
        tree
    }

    fn children(&self, parent: Option<usize>) -> &[usize] {
        parent.map_or(self.roots.as_slice(), |index| self.nodes[index].children.as_slice())
    }

    fn directory<'a>(&mut self, parent: Option<usize>, source: usize, label: Range<usize>,
        member: &impl Fn(usize) -> Member<'a>) -> usize {
        let name = &member(source).path[label.clone()];
        if let Some(index) = self.children(parent).iter().copied().find(|index| {
            let node = &self.nodes[*index];
            node.is_dir && node.name(member(node.source).path) == name
        }) {
            return index;
        }
        self.push(parent, Node {
            source, label, is_dir: true, size: None,
            complete_directory: !name.contains(SEPARATORS), children: Vec::new(),
        })
    }

    fn push(&mut self, parent: Option<usize>, node: Node) -> usize {
        let index = self.nodes.len();
        self.nodes.push(node);
        if let Some(parent) = parent {
            self.nodes[parent].children.push(index);
        } else {
            self.roots.push(index);
        }
        index
    }

    pub fn initially_expanded(&self) -> BTreeSet<usize> {
        self.roots.first().copied()
            .filter(|index| self.roots.len() == 1 && self.nodes[*index].can_expand())
            .into_iter().collect()
    }

    pub fn ancestors_of(&self, target: usize) -> Vec<usize> {
        fn dfs(tree: &Tree, indices: &[usize], target: usize, path: &mut Vec<usize>) -> bool {
            for &idx in indices {
                if idx == target { return true; }
                path.push(idx);
                if dfs(tree, &tree.nodes[idx].children, target, path) { return true; }
                path.pop();
            }
            false
        }
        let mut path = Vec::new();
        dfs(self, &self.roots, target, &mut path);
        path
    }

    pub fn visible(&self, expanded: &BTreeSet<usize>) -> Vec<(usize, usize)> {
        fn visit(tree: &Tree, indices: &[usize], expanded: &BTreeSet<usize>,
            depth: usize, rows: &mut Vec<(usize, usize)>) {
            for &index in indices {
                rows.push((index, depth));
                if expanded.contains(&index) {
                    visit(tree, &tree.nodes[index].children, expanded, depth + 1, rows);
                }
            }
        }
        let mut rows = Vec::new();
        visit(self, &self.roots, expanded, 0, &mut rows);
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(entries: &[(&str, bool, Option<u64>)], complete: bool) -> Tree {
        Tree::build(entries.len(), complete, |index| {
            let (path, is_dir, size) = entries[index];
            Member { path, is_dir, size }
        })
    }

    #[test]
    fn merges_explicit_directories_and_keeps_duplicate_file_members() {
        let entries = [
            ("docs/notes/a.txt", false, Some(2)),
            ("docs/notes/", true, None),
            ("docs/notes/a.txt", false, Some(3)),
            ("docs/empty/", true, None),
        ];
        let model = tree(&entries, true);
        let mut expanded = model.initially_expanded();
        assert_eq!(model.visible(&expanded), vec![(0, 0), (1, 1), (4, 1)]);
        let names = |indices: &[(usize, usize)]| indices.iter().map(|(index, _)| {
            let node = &model.nodes[*index];
            node.name(entries[node.source].0)
        }).collect::<Vec<_>>();
        assert_eq!(names(&model.visible(&expanded)), ["docs", "notes", "empty"]);
        expanded.insert(1);
        assert_eq!(names(&model.visible(&expanded)), ["docs", "notes", "a.txt", "a.txt", "empty"]);
        assert_eq!(model.nodes[0].size, Some(5));
        assert_eq!(model.nodes[4].size, Some(0));
        expanded.remove(&0);
        assert_eq!(names(&model.visible(&expanded)), ["docs"]);
    }

    #[test]
    fn does_not_report_partial_or_unknown_directory_totals() {
        let entries = [("docs/a", false, Some(21)), ("docs/b", false, None)];
        assert_eq!(tree(&entries, true).nodes[0].size, None);
        let partial = tree(&entries[..1], false);
        assert_eq!(partial.nodes[0].size, None);
        assert_eq!(partial.nodes[1].size, Some(21));
    }

    #[test]
    fn bounds_deep_paths_and_preserves_non_relative_entries_verbatim() {
        let deep = format!("{}readme", "a/".repeat(90));
        let entries = [
            (deep.as_str(), false, None),
            ("docs/../hidden", false, Some(6)),
            ("./資料/メモ", false, Some(4)),
            ("docs\\nested\\note", false, Some(5)),
        ];
        let model = tree(&entries, true);
        assert!(model.nodes[MAX_DEPTH].name(&deep).ends_with("readme"));
        assert_eq!(model.nodes[MAX_DEPTH].path(&deep), deep);
        let raw = &model.nodes[MAX_DEPTH + 1];
        assert_eq!(raw.name(entries[raw.source].0), "docs/../hidden");
        assert!(model.nodes.iter().any(|n| n.source == 2 && n.name(entries[n.source].0) == "資料"));
        assert!(model.nodes.iter().any(|n| n.source == 3 && n.name(entries[n.source].0) == "note"));
    }
}
