//! Heading hierarchy and user fold state; no layout or scroll effects live here.
//! IDs are Document block indices, never labels or regenerated anchor strings.
use fm_application::preview_model::markdown::{BlockKind, Document};
use std::{collections::BTreeSet, ops::Range};

const MAX_HEADINGS: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) block: usize,
    pub(crate) level: u8,
    pub(crate) depth: usize,
    pub(crate) parent: Option<usize>,
    pub(crate) anchor: String,
    pub(crate) title: String,
    pub(crate) source_range: Range<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct Outline {
    entries: Vec<Entry>,
    collapsed: BTreeSet<usize>,
    complete: bool,
}

impl Outline {
    pub(crate) fn from_document(document: &Document) -> Self {
        let mut entries: Vec<Entry> = Vec::new();
        let mut parents: Vec<usize> = Vec::new();
        let mut complete = !document.source_truncated && !document.render_truncated;
        for (block_index, block) in document.blocks.iter().enumerate() {
            let BlockKind::Heading(level) = &block.kind else { continue };
            let Some(anchor) = &block.anchor else { continue };
            if entries.len() == MAX_HEADINGS {
                complete = false;
                break;
            }
            while parents.last().is_some_and(|parent| entries[*parent].level >= *level) {
                parents.pop();
            }
            let parent = parents.last().map(|parent| entries[*parent].block);
            entries.push(Entry {
                block: block_index,
                level: *level,
                depth: parents.len(),
                parent,
                anchor: anchor.clone(),
                title: block.spans.iter().map(|span| span.text.as_ref()).collect(),
                source_range: block.range.clone(),
            });
            parents.push(entries.len() - 1);
        }
        Self {
            entries,
            collapsed: BTreeSet::new(),
            complete,
        }
    }

    pub(crate) fn entries(&self) -> &[Entry] { &self.entries }
    pub(crate) fn complete(&self) -> bool { self.complete }

    fn index(&self, block: usize) -> Option<usize> {
        self.entries.binary_search_by_key(&block, |entry| entry.block).ok()
    }

    pub(crate) fn entry(&self, block: usize) -> Option<&Entry> {
        self.index(block).map(|index| &self.entries[index])
    }

    pub(crate) fn has_children(&self, block: usize) -> bool {
        self.index(block).and_then(|index| self.entries.get(index + 1))
            .is_some_and(|next| next.parent == Some(block))
    }

    pub(crate) fn is_collapsed(&self, block: usize) -> bool { self.collapsed.contains(&block) }

    /// Leaves and stale IDs do not accumulate invisible fold state.
    pub(crate) fn set_collapsed(&mut self, block: usize, collapsed: bool) -> bool {
        if !self.has_children(block) { return false }
        if collapsed { self.collapsed.insert(block) } else { self.collapsed.remove(&block) }
    }

    pub(crate) fn toggle(&mut self, block: usize) -> bool {
        self.set_collapsed(block, !self.is_collapsed(block))
    }

    /// Folding affects the directory only; body blocks and jump targets stay intact.
    /// A folded descendant keeps its own state while an ancestor is folded.
    pub(crate) fn visible(&self) -> impl Iterator<Item = &Entry> {
        let mut hidden_below = None;
        self.entries.iter().filter(move |entry| {
            if hidden_below.is_some_and(|depth| entry.depth > depth) { return false }
            hidden_below = self.collapsed.contains(&entry.block).then_some(entry.depth);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::preview_model::markdown::parse;

    fn document(source: &str) -> Document { parse(source, false, || false).unwrap() }
    fn visible(outline: &Outline) -> Vec<usize> {
        outline.visible().map(|entry| entry.block).collect()
    }
    fn tree() -> Document {
        document("# Root\n\nparagraph\n\n## Branch\n\nparagraph\n\n### Leaf\n\n## Sibling\n\n# Last\n")
    }

    #[test]
    fn duplicate_titles_keep_the_parsers_distinct_anchors() {
        let document = document("# Same\n\n# Same\n\n# Same\n");
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().iter().map(|entry| entry.title.as_str()).collect::<Vec<_>>(),
            vec!["Same", "Same", "Same"]);
        assert_eq!(outline.entries().iter().map(|entry| entry.anchor.as_str()).collect::<Vec<_>>(),
            vec!["same", "same-1", "same-2"]);
        for entry in outline.entries() {
            assert_eq!(document.anchor_index(&format!("#{}", entry.anchor)), Some(entry.block));
        }
    }

    #[test]
    fn existing_suffix_collisions_and_empty_slugs_are_not_regenerated() {
        let document = document("# A\n# A-1\n# A\n# !!!\n# ???\n");
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().iter().map(|entry| entry.anchor.as_str()).collect::<Vec<_>>(),
            vec!["a", "a-1", "a-2", "section", "section-1"]);
    }

    #[test]
    fn skipped_levels_attach_to_the_nearest_existing_shallower_heading() {
        let document = document("# One\n### Three\n###### Six\n## Two\n# Other\n");
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().iter().map(|entry| (entry.level, entry.depth, entry.parent)).collect::<Vec<_>>(),
            vec![(1, 0, None), (3, 1, Some(0)), (6, 2, Some(1)), (2, 1, Some(0)), (1, 0, None)]);
    }

    #[test]
    fn leading_deep_headings_do_not_create_phantom_parents() {
        let document = document("#### Four\n###### Six\n## Two\n##### Five\n# One\n");
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().iter().map(|entry| (entry.depth, entry.parent)).collect::<Vec<_>>(),
            vec![(0, None), (1, Some(0)), (0, None), (1, Some(2)), (0, None)]);
    }

    #[test]
    fn block_ids_are_not_outline_row_numbers() {
        let document = tree();
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().iter().map(|entry| entry.block).collect::<Vec<_>>(), vec![0, 2, 4, 5, 6]);
        assert_eq!(outline.entry(4).unwrap().parent, Some(2));
        assert!(outline.entry(1).is_none());
        for entry in outline.entries() {
            assert_eq!(document.blocks[entry.block].anchor.as_ref(), Some(&entry.anchor));
        }
    }

    #[test]
    fn prose_fences_and_tables_without_headings_have_an_empty_complete_outline() {
        let document = document("paragraph\n\n```\n# code, not a heading\n```\n\n| Cell |\n| --- |\n| text |\n");
        let mut outline = Outline::from_document(&document);
        assert!(outline.entries().is_empty());
        assert!(outline.complete());
        assert!(visible(&outline).is_empty());
        assert!(!outline.toggle(0));
    }

    #[test]
    fn empty_heading_titles_keep_the_actual_parser_target() {
        let document = document("#\n\n##\n");
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().len(), 2);
        assert!(outline.entries().iter().all(|entry| entry.title.is_empty()));
        assert_eq!(outline.entries()[0].anchor, "section");
        assert_eq!(outline.entries()[1].anchor, "section-1");
        assert_eq!(outline.entries()[1].parent, Some(0));
    }

    #[test]
    fn long_unicode_title_is_complete_and_has_a_valid_source_range() {
        let title = "\u{4e2d}\u{6587}\u{1f680}".repeat(1500);
        let source = format!("# {title}\n");
        let document = document(&source);
        let outline = Outline::from_document(&document);
        let entry = &outline.entries()[0];
        assert_eq!(entry.title, title);
        assert!(entry.title.len() > 10_000);
        assert_eq!(document.text(entry.source_range.clone()), Some(source.as_str()));
        assert_eq!(document.anchor_index(&format!("#{}", entry.anchor)), None);
        // Long anchors exceed the existing fragment-link budget, but a directory
        // uses the actual block ID/ScrollAnchor rather than a reconstructed URL.
        assert_eq!(outline.entry(entry.block).unwrap().anchor, entry.anchor);
    }

    #[test]
    fn titles_reuse_decoded_inline_text_without_markdown_markup() {
        let document = document("# Read **strong** `code` &amp; [link](#target)\n");
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries()[0].title, "Read strong code & link");
        assert_eq!(outline.entries()[0].anchor, document.blocks[0].anchor.as_deref().unwrap());
    }

    #[test]
    fn unicode_crlf_offsets_remain_original_byte_offsets() {
        let source = "intro \u{4e2d}\u{6587}\r\n\r\n## \u{6807}\u{9898}\r\n";
        let document = document(source);
        let outline = Outline::from_document(&document);
        let entry = &outline.entries()[0];
        assert_eq!(entry.source_range.start, source.find("##").unwrap());
        assert_eq!(document.text(entry.source_range.clone()), Some("## \u{6807}\u{9898}\r\n"));
        assert_eq!(entry.title, "\u{6807}\u{9898}");
    }

    #[test]
    fn folding_hides_only_descendants_and_preserves_body_and_targets() {
        let document = tree();
        let mut outline = Outline::from_document(&document);
        let before = document.blocks.iter().map(|block| block.anchor.clone()).collect::<Vec<_>>();
        assert!(outline.set_collapsed(2, true));
        assert_eq!(visible(&outline), vec![0, 2, 5, 6]);
        assert_eq!(outline.entry(4).unwrap().anchor, "leaf");
        assert_eq!(document.blocks.iter().map(|block| block.anchor.clone()).collect::<Vec<_>>(), before);
        assert_eq!(document.anchor_index("#leaf"), Some(4));
    }

    #[test]
    fn nested_fold_state_survives_folding_and_reopening_the_ancestor() {
        let document = tree();
        let mut outline = Outline::from_document(&document);
        assert!(outline.set_collapsed(2, true));
        assert!(outline.set_collapsed(0, true));
        assert_eq!(visible(&outline), vec![0, 6]);
        assert!(outline.set_collapsed(0, false));
        assert_eq!(visible(&outline), vec![0, 2, 5, 6]);
        assert!(outline.is_collapsed(2));
        assert!(outline.toggle(2));
        assert_eq!(visible(&outline), vec![0, 2, 4, 5, 6]);
    }

    #[test]
    fn leaves_stale_ids_and_repeated_requests_do_not_create_state() {
        let document = tree();
        let mut outline = Outline::from_document(&document);
        assert!(outline.has_children(0));
        assert!(outline.has_children(2));
        for block in [1, 4, 5, 6, usize::MAX] {
            assert!(!outline.has_children(block));
            assert!(!outline.set_collapsed(block, true));
            assert!(!outline.is_collapsed(block));
            assert!(!outline.toggle(block));
        }
        assert!(outline.set_collapsed(0, true));
        assert!(!outline.set_collapsed(0, true));
        assert!(outline.set_collapsed(0, false));
        assert!(!outline.set_collapsed(0, false));
    }

    #[test]
    fn headings_without_a_real_anchor_do_not_get_invented_targets() {
        let mut document = document("# Missing\n## Child\n");
        document.blocks[0].anchor = None;
        let outline = Outline::from_document(&document);
        assert_eq!(outline.entries().len(), 1);
        assert_eq!(outline.entries()[0].block, 1);
        assert_eq!(outline.entries()[0].parent, None);
    }

    #[test]
    fn partial_documents_never_claim_a_complete_directory() {
        let mut document = document("# One\n");
        assert!(Outline::from_document(&document).complete());
        document.source_truncated = true;
        assert!(!Outline::from_document(&document).complete());
        document.source_truncated = false;
        document.render_truncated = true;
        assert!(!Outline::from_document(&document).complete());
        assert!(!Outline::default().complete());
    }

    #[test]
    fn parser_budget_keeps_only_real_heading_targets() {
        let source = "# Heading\n".repeat(1200);
        let document = document(&source);
        let outline = Outline::from_document(&document);
        assert!(!outline.complete());
        assert_eq!(outline.entries().len(), document.blocks.len().min(MAX_HEADINGS));
        for entry in outline.entries() {
            assert_eq!(document.blocks[entry.block].anchor.as_ref(), Some(&entry.anchor));
        }
    }
}
