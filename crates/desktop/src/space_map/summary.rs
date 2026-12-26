//! Keep the clipboard report bounded and tied to the displayed query.
//! No file-system lookups or background rescans are needed.
use super::{
    render::percent,
    scan::Tree,
    view::{Mode, Rows, Scope},
};
use crate::columns::{format_count_commas, format_size};
use fm_settings::localization::{Language, text};
use std::fmt::Write;

const MAX_ROWS: usize = 20;

pub(super) fn report(
    tree: &Tree,
    rows: &Rows,
    scope: &Scope,
    stale: bool,
    lang: Language,
) -> String {
    let tr = |key: &'static str| text(lang, key);
    let metric = |disk| tr(if disk { "磁盘占用" } else { "文件大小" });
    let disk = scope.disk && tree.physical;
    let heading = metric(disk);
    let mut out = tree.path(scope.dir).display().to_string();
    if stale {
        let _ = write!(out, "\r\n{}", tr("内容已变化，按 F5 重新扫描"));
    }
    if let Some(ext) = scope.extension.as_deref() {
        let name = if ext.is_empty() {
            tr("无扩展名")
        } else {
            ext
        };
        let _ = write!(out, "\r\n{}  {name}", tr("文件类型"));
    }
    if !scope.filter.trim().is_empty() {
        let _ = write!(out, "\r\n{}  {}", tr("筛选条件"), scope.filter);
    }
    let _ = write!(
        out,
        "\r\n{heading} {} · {} {}",
        format_size(rows.total),
        tr("文件数"),
        format_count_commas(rows.count)
    );
    if let Some(other) = rows.alternate_total.filter(|&bytes| bytes != rows.total) {
        let _ = write!(out, " · {} {}", metric(!disk), format_size(other));
    }
    if tree.unreadable != 0 {
        let _ = write!(out, "\r\n{}", tr("部分结果"));
        if scope.dir == 0 && !scope.is_subset() {
            let _ = write!(
                out,
                " · {} {}",
                tr("不可读项目"),
                format_count_commas(tree.unreadable)
            );
        }
    }
    if scope.dir == 0 && !scope.is_subset() {
        for (key, n) in [("跳过的链接", tree.links), ("硬链接去重", tree.shared)] {
            if n != 0 {
                let _ = write!(out, "\r\n{} {}", tr(key), format_count_commas(n));
            }
        }
    }
    if rows.is_empty() {
        return out;
    }
    let head = |out: &mut String, name: &'static str| {
        let _ = write!(
            out,
            "\r\n\r\n{heading}\t{}\t{}\t{}",
            tr("占比"),
            tr("文件数"),
            tr(name)
        );
    };
    let item = |out: &mut String, bytes, count: u32, name: &str| {
        let _ = write!(
            out,
            "\r\n{}\t{}\t{}\t{name}",
            format_size(bytes),
            percent(bytes, rows.total),
            format_count_commas(count.into())
        );
    };
    if !rows.overview.is_empty() && scope.extension.is_none() {
        head(&mut out, "space.type_overview");
        for part in &rows.overview {
            let name = match part.kind.as_deref() {
                Some("") => tr("无扩展名"),
                Some(k) => k,
                None => tr("其他项目"),
            };
            item(&mut out, part.bytes, part.files, name);
        }
    }
    let kinds = scope.mode == Mode::Types && scope.extension.is_none();
    head(&mut out, if kinds { "文件类型" } else { "名称" });
    for i in 0..rows.len().min(MAX_ROWS) {
        let name = match rows.kind(i) {
            Some("") => tr("无扩展名").to_owned(),
            Some(k) => k.to_owned(),
            None if scope.path_rows() => tree.path(rows.id(i).unwrap()).display().to_string(),
            None => rows.name(tree, i),
        };
        item(
            &mut out,
            rows.bytes(tree, scope, i),
            rows.files(tree, i),
            &name,
        );
    }
    if rows.len() > MAX_ROWS {
        let _ = write!(
            out,
            "\r\n… +{}",
            format_count_commas((rows.len() - MAX_ROWS) as u64)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::space_analysis::scan;
    use fm_contracts::Cancel;
    use std::fs;

    #[test]
    fn report_disambiguates_filtered_names_and_preserves_language_and_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let name = "Test-資料-图.JpG";
        for sub in ["甲", "乙"] {
            let folder = dir.path().join(sub);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join(name), b"abc").unwrap();
            fs::write(folder.join("untitled"), vec![65; 8192]).unwrap();
        }
        let cancel = Cancel::default();
        let mut tree = scan::run(dir.path(), &cancel, &scan::Progress::default()).unwrap();
        let scope = Scope {
            filter: "Test-資料".to_owned(),
            ..Scope::root(false)
        };
        let rows = Rows::query(&tree, &scope, &cancel);
        assert_eq!((rows.count, rows.total), (2, 6));
        if tree.physical {
            let allocated = (0..2)
                .map(|i| tree.get(rows.id(i).unwrap()).disk)
                .sum::<u64>();
            assert_eq!(rows.alternate_total, Some(allocated));
            assert_ne!(rows.alternate_total, Some(tree.get(0).disk));
        }
        tree.unreadable = 1;
        let no_ext = Scope {
            mode: Mode::Types,
            extension: Some(String::new()),
            ..Scope::root(false)
        };
        let plain = Rows::query(&tree, &no_ext, &cancel);
        assert_eq!(plain.total, 16_384);
        for lang in Language::ALL {
            let output = report(&tree, &rows, &scope, true, lang);
            for k in [
                "筛选条件",
                "文件大小",
                "文件数",
                "内容已变化，按 F5 重新扫描",
                "部分结果",
                "占比",
            ] {
                assert!(output.contains(text(lang, k)), "{output}");
            }
            for folder in ["甲", "乙"] {
                assert!(output.contains(&dir.path().join(folder).join(name).display().to_string()));
            }
            assert!(!output.contains("untitled"));
            assert_eq!(output.matches("50.0%").count(), 2);
            assert!(!output.replace("\r\n", "").contains('\n'));
            let txt = report(&tree, &plain, &no_ext, false, lang);
            assert!(txt.contains(text(lang, "无扩展名")));
            assert!(!txt.contains(text(lang, "内容已变化，按 F5 重新扫描")));
            assert!(!txt.contains(name));
        }
    }

    #[test]
    fn report_limits_details_but_retains_the_chart_breakdown_and_empty_totals() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..512 {
            let ext = if i % 2 == 0 { "txt" } else { "csv" };
            fs::write(dir.path().join(format!("asset-{i}.{ext}")), b"xyz").unwrap();
        }
        let cancel = Cancel::default();
        let tree = scan::run(dir.path(), &cancel, &scan::Progress::default()).unwrap();
        let scope = Scope::root(false);
        let rows = Rows::query(&tree, &scope, &cancel);
        let empty = Scope {
            filter: "not-present".to_owned(),
            ..scope.clone()
        };
        let zero = Rows::query(&tree, &empty, &cancel);
        for lang in Language::ALL {
            let output = report(&tree, &rows, &scope, false, lang);
            assert_eq!(output.matches("asset-").count(), MAX_ROWS);
            assert!(output.contains(text(lang, "space.type_overview")));
            for k in [".csv", ".txt"] {
                assert!(output.contains(&format!("50.0%\t256\t{k}")));
            }
            assert!(output.ends_with("… +492"));
            let none = report(&tree, &zero, &empty, false, lang);
            assert!(none.contains(&format!("{} 0", text(lang, "文件数"))));
            assert!(!none.contains("asset-"));
        }
    }
}
