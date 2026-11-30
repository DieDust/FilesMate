use super::*;
#[test]
fn parses_visible_xhtml_paragraphs() {
    let xml = xml(r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>章</h1><p>正文</p><p hidden="hidden">隐藏</p><script>script-text</script></body></html>"#).unwrap();
    let c = content::chapter(&xml, &Cancel::default()).unwrap();
    assert_eq!(c.title, "章");
    assert_eq!(c.lines, ["正文"]);
}
#[test]
fn relative_chapter_stays_in_book() {
    assert_eq!(resolve("volume/metadata/book.opf", "../text/one.xhtml").unwrap(), "volume/text/one.xhtml");
    assert!(resolve("book.opf", "../text/one.xhtml").is_err());
}
