use super::*;
#[test]
fn commonmark_gfm_events_preserve_source_and_offsets() {
    let source = "# Heading\r\n\r\n| Name | State | Size |\r\n| :--- | :---: | ---: |\r\n| **one** | `ok` | 7 |\r\n\r\n> Read only\r\n- [x] Done\r\n  - [ ] Nested\r\n";
    let document = parse(source, false, || false).unwrap(); assert_eq!(&*document.source, source);
    assert!(matches!(document.blocks[0].kind, BlockKind::Heading(1)));
    let BlockKind::TableRow { cells, alignments, header } = &document.blocks[1].kind else { panic!("missing table"); };
    assert!(*header); assert_eq!(cells.len(), 3); assert_eq!(alignments, &[TableAlignment::Left, TableAlignment::Center, TableAlignment::Right]);
    let BlockKind::TableRow { cells, header, .. } = &document.blocks[2].kind else { panic!("missing body"); };
    assert!(!*header); assert!(cells[0].spans[0].style.strong); assert!(cells[1].spans[0].style.code);
    assert!(document.blocks.iter().any(|block| matches!(block.kind, BlockKind::Quote { .. })));
    assert!(document.blocks.iter().any(|block| matches!(block.kind, BlockKind::ListItem { checked: Some(true), depth: 0, .. })));
    assert!(document.blocks.iter().any(|block| matches!(block.kind, BlockKind::ListItem { checked: Some(false), depth: 1, .. })));
    for block in &document.blocks { assert!(document.text(block.range.clone()).is_some()); }
}
#[test]
fn reference_links_images_nested_styles_and_entities_are_resolved() {
    let source = "[Full][guide] [guide][] [guide] ![Photo][img]\n\n***nested*** &amp; \\*literal\\*\n\n[guide]: https://example.com/docs \"Guide\"\n[img]: <01%20Image.png>\n";
    let document = parse(source, false, || false).unwrap();
    let spans = document.blocks.iter().flat_map(|block| &block.spans).collect::<Vec<_>>();
    assert_eq!(spans.iter().filter(|span| matches!(&span.kind, SpanKind::Link { destination, target: LinkTarget::External } if &**destination == "https://example.com/docs")).count(), 3);
    assert!(spans.iter().any(|span| matches!(&span.kind, SpanKind::ImageAlt { destination } if &**destination == "01%20Image.png")));
    assert!(spans.iter().any(|span| span.style.strong && span.style.emphasis && &*span.text == "nested"));
    let text = spans.iter().map(|span| &*span.text).collect::<String>(); assert!(text.contains("& *literal*"));
    assert_eq!(&*document.source, source);
}
#[test]
fn six_headings_duplicate_unicode_anchors_and_references() {
    let source = "[Jump][target]\n\n# One\n## Two\n### Three\n#### Four\n##### Five\n###### Six\n\n# One\n# 中文 标题\n\n[target]: #six\n";
    let document = parse(source, false, || false).unwrap();
    for level in 1..=6 { assert!(document.blocks.iter().any(|block| matches!(block.kind, BlockKind::Heading(found) if found == level))); }
    assert!(document.anchor_index("#six").is_some()); assert!(document.anchor_index("#one-1").is_some());
    assert!(document.anchor_index("#%E4%B8%AD%E6%96%87-%E6%A0%87%E9%A2%98").is_some());
    assert!(document.anchor_index("#missing").is_none()); assert!(document.anchor_index("#%00").is_none());
    assert!(document.blocks[0].spans.iter().any(|span| matches!(&span.kind, SpanKind::Link { destination, target: LinkTarget::Anchor } if &**destination == "#six")));
}
#[test]
fn syntect_formats_real_rust_python_javascript_json_and_falls_back() {
    // Each sample receives its own document budget, including on cold debug runs.
    for (language, code) in [
        ("rust", "fn main() { let answer = 42; println!(\"hello\"); }"),
        ("python", "def greet(name):\n    return \"hi\" + name"),
        ("javascript", "const answer = 42;"),
        ("json", "{\"enabled\": true, \"count\": 7}"),
        ("unknown-grammar", "raw text"),
    ] {
        let source = format!("```{language}\n{code}\n```\n");
        let document = parse(&source, false, || false).unwrap();
        let BlockKind::Code { language: actual_language, text, tokens } = &document.blocks[0].kind else {
            panic!("expected code block for {language}");
        };
        assert_eq!(&**actual_language, language);
        assert_eq!(text.trim_end(), code);
        assert_eq!(&*document.source, source);
        if language == "unknown-grammar" {
            assert!(tokens.is_empty());
        } else {
            assert!(!tokens.is_empty(), "missing highlights for {language}");
            assert!(tokens.iter().map(|token| token.light).collect::<std::collections::BTreeSet<_>>().len() > 1);
            assert!(tokens.iter().all(|token| text.get(token.range.clone()).is_some()));
        }
    }
}
#[test]
fn html_and_unsafe_references_remain_inert() {
    let source = "[bad][x]\n\n[x]: javascript:alert(1)\n\n<script>fetch('https://never')</script>\n";
    let document = parse(source, false, || false).unwrap();
    assert!(document.blocks[0].spans.iter().any(|span| matches!(&span.kind, SpanKind::Link { target: LinkTarget::Blocked, .. })));
    assert!(document.blocks.iter().flat_map(|block| &block.spans).any(|span| span.text.contains("<script>")));
    assert!(document.images.is_empty()); assert_eq!(&*document.source, source);
}
#[test]
fn budgets_unicode_and_cancel_are_bounded() {
    assert_eq!(parse("", false, || true).unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert_eq!(parse("cancel", false, || true).unwrap_err().kind(), io::ErrorKind::Interrupted);
    let text = "界".repeat(MAX_SOURCE_BYTES / 3 + 1); let document = parse(&text, false, || false).unwrap();
    assert!(document.source_truncated); assert!(document.source.len() <= MAX_SOURCE_BYTES); assert!(document.retained_bytes() <= MAX_MODEL_BYTES);
    let dense = format!("{}\n# Last section\n最后一行", "- [x] item\n".repeat(9000));
    let document = parse(&dense, false, || false).unwrap();
    assert!(!document.render_truncated && !document.source_truncated);
    assert_eq!(document.blocks.len(), 9002);
    assert_eq!(&*document.source, dense);
    let code = format!("```rust\n{}\n```", "x".repeat(9000)); let document = parse(&code, false, || false).unwrap();
    let BlockKind::Code { tokens, text, .. } = &document.blocks[0].kind else { panic!(); }; assert!(tokens.is_empty()); assert_eq!(text.trim_end().len(), 9000);
}

#[test]
fn long_markdown_retains_headings_links_and_body_after_the_old_read_boundary() {
    let paragraph = "这一段包含 **粗体**、`行内代码` 和英文文字。 ".repeat(4);
    let source = format!("# Start\n\n[Jump to the end](#尾章)\n\n{}# 尾章\n\nExactly at EOF", format!("{paragraph}\n\n").repeat(5000));
    assert!(source.find("# 尾章").unwrap() > 1_126_997);
    let document = read(&mut source.as_bytes(), || false).unwrap();
    assert!(!document.source_truncated && !document.render_truncated);
    assert_eq!(&*document.source, source);
    let last_heading = document.anchor_index("#尾章").unwrap();
    assert!(document.blocks[last_heading + 1].spans.iter().any(|span| span.text.as_ref() == "Exactly at EOF"));
}

#[test]
fn skill_metadata_is_not_a_heading_and_source_ranges_survive() {
    for nl in ["\n", "\r\n"] {
        let source = "---\nname: filesmate\ndescription: 搜索\n---\n\n# FilesMate\n\n## Usage\n".replace('\n', nl);
        let doc = parse(&source, false, || false).unwrap();
        assert_eq!(&*doc.source, source);
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.blocks[0].range.start, source.find("# FilesMate").unwrap());
        assert!(matches!(doc.blocks[0].kind, BlockKind::Heading(1)));
    }
    for source in ["---\nHeading\n---\nBody", "---\nname: example\ndescription: open\n"] {
        let doc = parse(source, false, || false).unwrap();
        assert_eq!(doc.blocks[0].range.start, 0);
    }
}
