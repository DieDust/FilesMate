use super::*;
use fm_contracts::UiText;

#[test]
fn pdf_page_failure_relocalizes_without_reinterpreting_nested_diagnostics() {
    let diagnostic = r"C:\資料\{page}\日本語😀.pdf: parser {error}";
    let message = UiText::with("preview.pdf.page_failed", &[
        ("requested", "2".into()), ("displayed", "1".into()),
        ("error", UiText::with("预览不可用：{e}", &[("e", diagnostic.into())])),
    ]);
    let saved = message.clone();
    let mut rendered = std::collections::BTreeSet::new();
    for language in Language::ALL {
        let value = render_at(language, &message);
        assert!(value.ends_with(diagnostic));
        assert!(value.contains('2') && value.contains('1'));
        assert!(!value.contains("preview.pdf.page_failed"));
        assert!(!value.contains("{requested}") && !value.contains("{displayed}"));
        rendered.insert(value);
    }
    assert_eq!(rendered.len(), 4);
    assert_eq!(message, saved);
}

#[test]
fn pdf_reader_status_and_validation_keep_all_numeric_arguments_in_every_language() {
    for language in Language::ALL {
        let invalid = format_at(language, "preview.pdf.page_invalid", &[("pages", "37".into())]);
        assert!(invalid.contains("37") && !invalid.contains("{pages}"));
        for key in ["preview.pdf.status", "preview.pdf.status_loading"] {
            let value = format_at(language, key, &[
                ("page", "7".into()), ("pages", "37".into()),
                ("percent", "125".into()), ("degrees", "270".into()),
            ]);
            for number in ["7", "37", "125", "270"] { assert!(value.contains(number)); }
            assert!(!value.contains('{'));
        }
        let loading = format_at(language, "preview.pdf.loading_page_with_previous", &[("page", "9".into()), ("displayed", "8".into())]);
        assert!(loading.contains('9') && loading.contains('8') && !loading.contains('{'));
        let raster = format_at(language, "preview.pdf.rendered_page", &[("page", "4".into()), ("pages", "37".into()), ("edge", "1414".into())]);
        assert!(raster.contains("1414") && raster.contains("37") && !raster.contains('{'));
    }
}
