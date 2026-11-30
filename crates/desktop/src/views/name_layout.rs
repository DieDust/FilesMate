//! Two-line filename policy. Widths come from the active GPUI font, not character counts.
fn boundaries(text: &str) -> Vec<usize> {
    let mut result = vec![0];
    let mut previous = '\0';
    for (index, ch) in text.char_indices() {
        // Keep common combining sequences and joined emoji together when eliding.
        let continuation = matches!(ch, '\u{200d}' | '\u{0300}'..='\u{036f}'
            | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}');
        if index > 0 && !continuation && previous != '\u{200d}' {
            result.push(index);
        }
        previous = ch;
    }
    result.push(text.len());
    result
}

#[derive(Default)]
pub(crate) struct NameLine {pub text:String, pub prefix:usize, pub suffix:usize}
impl NameLine {
    fn prefix(s:&str)->Self{ Self{text:s.into(),prefix:s.len(),suffix:0} }
}
fn middle(text: &str, width: f32, measure: &mut impl FnMut(&str) -> f32) -> NameLine {
    if measure(text) <= width {
        return NameLine::prefix(text);
    }
    if measure("…") > width {
        return NameLine::default();
    }
    let cuts = boundaries(text);
    let count = cuts.len().saturating_sub(1);
    let candidate = |keep: usize| {
        let first = keep * 3 / 5;
        let last = keep - first;
        format!("{}…{}", &text[..cuts[first]], &text[cuts[count - last]..])
    };
    let (mut low, mut high) = (0, count);
    while low < high {
        let mid = (low + high + 1) / 2;
        if measure(&candidate(mid)) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    let first=low*3/5;
    NameLine{text:candidate(low),prefix:cuts[first],suffix:text.len()-cuts[count-(low-first)]}
}

// A final number remains intact even for extensionless filenames.
fn suffix_start(name: &str, is_dir: bool) -> usize {
    if is_dir {
        return name.len();
    }
    let mut start = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
    while start > 0 && name.as_bytes()[start - 1].is_ascii_digit() {
        start -= 1;
    }
    start
}

fn final_line(
    text: &str,
    protected: usize,
    width: f32,
    measure: &mut impl FnMut(&str) -> f32,
) -> NameLine {
    if measure(text) <= width {
        return NameLine::prefix(text);
    }
    let suffix = &text[protected..];
    if suffix.is_empty() || measure(suffix) > width {
        return middle(text, width, measure);
    }
    let cuts = boundaries(&text[..protected]);
    let (mut low, mut high) = (0, cuts.len().saturating_sub(1));
    let candidate = |keep: usize| format!("{}\u{2026}{}", &text[..cuts[keep]], suffix);
    if measure(&candidate(0)) > width {
        return NameLine{text:suffix.into(),prefix:0,suffix:suffix.len()};
    }
    while low < high {
        let mid = (low + high + 1) / 2;
        if measure(&candidate(mid)) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    NameLine{text:candidate(low),prefix:cuts[low],suffix:suffix.len()}
}

#[cfg(test)]
pub fn two_lines(name:&str,is_dir:bool,width:f32,measure:impl FnMut(&str)->f32)->[String;2] {
    two_lines_mapped(name,is_dir,width,measure).map(|line|line.text)
}
pub(crate) fn two_lines_mapped(
    name: &str,
    is_dir: bool,
    width: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> [NameLine; 2] {
    if name.is_empty() || !width.is_finite() || width <= 0. {
        return Default::default();
    }
    if measure(name) <= width {
        return [NameLine::prefix(name),NameLine::default()];
    }
    // Keep the final number and extension as a unit: document-01.txt -> document- / 01.txt.
    let protected = suffix_start(name, is_dir);
    let cuts: Vec<_> = boundaries(name)
        .into_iter()
        .filter(|i| *i > 0 && *i < name.len() && *i <= protected)
        .collect();
    let mut best: Option<(f32, usize)> = None;
    for &i in &cuts {
        if !name[..i].ends_with(['-', '_', ' ', '.']) {
            continue;
        }
        let (a, b) = (measure(&name[..i]), measure(&name[i..]));
        if a <= width && b <= width && best.is_none_or(|(score, _)| (a - b).abs() < score) {
            best = Some(((a - b).abs(), i));
        }
    }
    if let Some((_, split)) = best {
        return [NameLine::prefix(&name[..split]),NameLine::prefix(&name[split..])];
    }
    // Unbroken CJK/stems use measured boundaries. Only the final line is elided.
    let (mut low, mut high) = (0, cuts.len());
    while low < high {
        let mid = (low + high) / 2;
        if measure(&name[..cuts[mid]]) <= width {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    if low > 0 {
        let split = cuts[low - 1];
        [
            NameLine::prefix(&name[..split]),
            final_line(&name[split..], protected - split, width, &mut measure),
        ]
    } else {
        [
            final_line(name, protected, width, &mut measure),
            NameLine::default(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn measured(s: &str) -> f32 {
        s.chars().map(|c| if c.is_ascii() { 7. } else { 13. }).sum()
    }
    #[test]
    fn extension_and_number_are_not_split_at_the_last_digit() {
        assert_eq!(
            two_lines("document-01.txt", false, 72., measured),
            ["document-", "01.txt"]
        );
        assert_eq!(two_lines("big.txt", false, 72., measured), ["big.txt", ""]);
    }
    #[test]
    fn long_stems_preserve_the_complete_fitting_number_and_extension() {
        for name in [
            "this_is_a_very_long_final_draft-000123.txt",
            "long-numbered-document-123456",
            "an_unbroken_long_filename20261013.pdf",
        ] {
            let lines = two_lines(name, false, 100., measured);
            assert!(lines[1].ends_with(&name[suffix_start(name, false)..]));
            assert!(lines.iter().all(|line| measured(line) <= 100.));
        }
        assert_eq!(
            two_lines("document-01", false, 72., measured),
            ["document-", "01"]
        );
    }
    #[test]
    fn unicode_long_names_and_tiny_cells_stay_within_two_measured_lines() {
        for name in [
            "项目设计说明-2026最终确认版本.txt",
            "very_long_final_report.tar.gz",
            "👩‍💻开发日志与审查意见.md",
            ".gitignore",
        ] {
            for width in [1., 16., 48., 72., 256.] {
                let lines = two_lines(name, false, width, measured);
                assert!(lines.iter().all(|line| measured(line) <= width));
                assert!(!lines.iter().any(|s| s.ends_with('\u{200d}')));
            }
        }
        assert_eq!(two_lines("x", false, f32::NAN, measured), ["", ""]);
    }
}
