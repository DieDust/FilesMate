//! Pure decoding policy for an App Paths default registry value.
//!
//! This module performs no registry, filesystem, environment or process I/O.
//! Only REG_EXPAND_SZ invokes the supplied expander, exactly once. That callback
//! must bound its native allocation; its output is also checked here. The native
//! catalog remains responsible for validating a concrete local executable path.

pub const MAX_UNITS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Missing,
    Path(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub stage: &'static str,
    pub kind: &'static str,
    pub raw_os_error: Option<i32>,
    pub registry_type: Option<u32>,
}

fn invalid(stage: &'static str, kind: &'static str, registry_type: u32) -> Failure {
    Failure {
        stage,
        kind,
        raw_os_error: None,
        registry_type: Some(registry_type),
    }
}

/// Validate text without interpreting escapes, a command line or arguments.
/// At most one enclosing pair of double quotes is removed from a returned path.
fn path_text<'a>(
    text: &'a str,
    stage: &'static str,
    registry_type: u32,
) -> Result<&'a str, Failure> {
    if text.encode_utf16().count() > MAX_UNITS {
        return Err(invalid(stage, "oversized_value", registry_type));
    }
    if text.contains('\0') {
        return Err(invalid(stage, "embedded_nul", registry_type));
    }
    // Candidate only: normalize ASCII whitespace outside a complete quote pair.
    // Never trim an unquoted path, quoted contents, or split a command line.
    let outer = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let text = if outer.len() >= 2 && outer.starts_with('"') && outer.ends_with('"') { outer } else { text };
    let path = match (text.starts_with('"'), text.ends_with('"')) {
        (false, false) => text,
        (true, true) if text.len() >= 2 => &text[1..text.len() - 1],
        _ => return Err(invalid(stage, "invalid_quotes", registry_type)),
    };
    if path.contains('"') {
        return Err(invalid(stage, "invalid_quotes", registry_type));
    }
    if path.trim().is_empty() {
        return Err(invalid(stage, "empty_target", registry_type));
    }
    Ok(path)
}

/// A nonempty token between adjacent percent signs is still variable-shaped.
/// Single percent signs and adjacent `%%` are literal text, not cmd.exe escapes.
fn has_unexpanded_variable(text: &str) -> bool {
    let mut previous = None;
    for (position, _) in text.match_indices('%') {
        if let Some(start) = previous {
            if position > start + 1 {
                return true;
            }
        }
        previous = Some(position);
    }
    false
}

/// Decode the exact `bytes` reported by RegQueryValueExW, ignoring unused buffer
/// capacity. A terminal UTF-16 NUL is optional and counts toward MAX_UNITS;
/// embedded NULs, invalid UTF-16 and incomplete payloads are rejected.
///
/// Only statuses 2/3 mean Missing. An empty successful value is a diagnostic.
/// REG_SZ preserves percent signs literally. REG_EXPAND_SZ is expanded once,
/// then checked again, including unresolved `%NAME%` tokens. Failure from the
/// expander preserves its stage, kind and OS code and gains the source type (2).
/// Unquoted text is never split into an executable and arguments: native path
/// validation must approve the entire returned string before it can be used.
pub fn decode(
    status: i32,
    kind: u32,
    bytes: u32,
    data: &[u16],
    expand: impl FnOnce(&str) -> Result<String, Failure>,
) -> Result<Target, Failure> {
    if matches!(status, 2 | 3) {
        return Ok(Target::Missing);
    }
    if status != 0 {
        return Err(Failure {
            stage: "registry.read",
            kind: if status == 234 { "oversized_value" } else { "query_failed" },
            raw_os_error: Some(status),
            registry_type: (kind != 0).then_some(kind),
        });
    }
    if !matches!(kind, 1 | 2) {
        return Err(invalid("registry.decode", "unsupported_type", kind));
    }
    if bytes % 2 != 0 {
        return Err(invalid("registry.decode", "odd_byte_count", kind));
    }
    let units = bytes as usize / 2;
    if units > MAX_UNITS {
        return Err(invalid("registry.decode", "oversized_value", kind));
    }
    let payload = data
        .get(..units)
        .ok_or_else(|| invalid("registry.decode", "truncated_data", kind))?;
    let payload = payload.strip_suffix(&[0]).unwrap_or(payload);
    if payload.contains(&0) {
        return Err(invalid("registry.decode", "embedded_nul", kind));
    }
    let text = String::from_utf16(payload)
        .map_err(|_| invalid("registry.decode", "invalid_utf16", kind))?;
    let literal = path_text(&text, "registry.decode", kind)?;
    if kind == 1 {
        return Ok(Target::Path(literal.to_owned()));
    }
    let expanded = expand(&text).map_err(|mut failure| {
        failure.registry_type = Some(kind);
        failure
    })?;
    let path = path_text(&expanded, "registry.expand", kind)?;
    if has_unexpanded_variable(path) {
        return Err(invalid("registry.expand", "unexpanded_variable", kind));
    }
    Ok(Target::Path(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn value(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn literal(text: &str) -> Result<Target, Failure> {
        let data = value(text);
        decode(0, 1, (data.len() * 2) as u32, &data, |_| {
            panic!("REG_SZ must not expand")
        })
    }

    fn expanded(output: &str) -> Result<Target, Failure> {
        let data = value(r"%ROOT%\app.exe");
        decode(0, 2, (data.len() * 2) as u32, &data, |_| Ok(output.into()))
    }

    #[test]
    fn missing_statuses_bypass_content_and_expansion() {
        for status in [2, 3] {
            assert_eq!(
                decode(status, 99, u32::MAX, &[], |_| panic!("missing value")),
                Ok(Target::Missing),
            );
        }
    }

    #[test]
    fn registry_read_failure_keeps_status_and_type() {
        for status in [5, 6, 1018, -1] {
            let error = decode(status, 2, 0, &[], |_| panic!("read failed")).unwrap_err();
            assert_eq!(error, Failure {
                stage: "registry.read", kind: "query_failed",
                raw_os_error: Some(status), registry_type: Some(2),
            });
        }
    }

    #[test]
    fn unknown_read_type_remains_unknown() {
        let error = decode(5, 0, 0, &[], |_| panic!("read failed")).unwrap_err();
        assert_eq!(error.registry_type, None);
        assert_eq!(error.raw_os_error, Some(5));
    }

    #[test]
    fn more_data_is_distinct_from_other_read_failures() {
        let error = decode(234, 1, 8194, &[], |_| panic!("oversized")).unwrap_err();
        assert_eq!(error.stage, "registry.read");
        assert_eq!(error.kind, "oversized_value");
        assert_eq!(error.raw_os_error, Some(234));
        assert_eq!(error.registry_type, Some(1));
    }

    #[test]
    fn unsupported_registry_types_never_expand() {
        for kind in [0, 3, 4, 7, u32::MAX] {
            let error = decode(0, kind, 0, &[], |_| panic!("unsupported type")).unwrap_err();
            assert_eq!(error.kind, "unsupported_type");
            assert_eq!(error.registry_type, Some(kind));
            assert_eq!(error.raw_os_error, None);
        }
    }

    #[test]
    fn reg_sz_keeps_percent_variable_shapes_literal() {
        for path in [r"E:\%literal%\app.exe", r"E:\100% tools\app.exe", r"E:\%%\app.exe"] {
            assert_eq!(literal(path), Ok(Target::Path(path.into())));
        }
    }

    #[test]
    fn reg_sz_accepts_one_quoted_unicode_path() {
        let path = "E:\\Program Files\\\u{5de5}\u{5177}\\\u{1f680}.exe";
        assert_eq!(literal(&format!("\"{path}\"")), Ok(Target::Path(path.into())));
    }

    #[test]
    fn expansion_runs_once_and_receives_original_quoting() {
        let calls = Cell::new(0);
        let input = r#""%ROOT%\app.exe""#;
        let data = value(input);
        let result = decode(0, 2, (data.len() * 2) as u32, &data, |text| {
            calls.set(calls.get() + 1);
            assert_eq!(text, input);
            Ok(r#""E:\Program Files\app.exe""#.into())
        });
        assert_eq!(calls.get(), 1);
        assert_eq!(result, Ok(Target::Path(r"E:\Program Files\app.exe".into())));
    }

    #[test]
    fn expansion_failure_keeps_native_diagnostic() {
        let data = value(r"%ROOT%\app.exe");
        let error = decode(0, 2, (data.len() * 2) as u32, &data, |_| Err(Failure {
            stage: "ExpandEnvironmentStringsW", kind: "native_failure",
            raw_os_error: Some(203), registry_type: None,
        })).unwrap_err();
        assert_eq!(error, Failure {
            stage: "ExpandEnvironmentStringsW", kind: "native_failure",
            raw_os_error: Some(203), registry_type: Some(2),
        });
    }

    #[test]
    fn unresolved_variables_after_expansion_are_rejected() {
        for path in [r"%MISSING%\app.exe", r"E:\%ProgramFiles(x86)%\app.exe", r"E:\%%MISSING%\app.exe"] {
            let error = expanded(path).unwrap_err();
            assert_eq!(error.stage, "registry.expand");
            assert_eq!(error.kind, "unexpanded_variable");
        }
    }

    #[test]
    fn unpaired_and_empty_percent_tokens_stay_literal_after_expansion() {
        for path in [r"E:\100% tools\app.exe", r"E:\%%\app.exe"] {
            assert_eq!(expanded(path), Ok(Target::Path(path.into())));
        }
    }

    #[test]
    fn odd_byte_counts_are_rejected() {
        let error = decode(0, 1, 3, &[65, 66], |_| panic!("invalid bytes")).unwrap_err();
        assert_eq!(error.kind, "odd_byte_count");
    }

    #[test]
    fn declared_payload_must_be_present() {
        let error = decode(0, 1, 4, &[65], |_| panic!("truncated")).unwrap_err();
        assert_eq!(error.kind, "truncated_data");
    }

    #[test]
    fn raw_value_budget_applies_before_expansion() {
        let data = vec![65; MAX_UNITS + 1];
        let error = decode(0, 2, (data.len() * 2) as u32, &data, |_| panic!("oversized")).unwrap_err();
        assert_eq!(error.stage, "registry.decode");
        assert_eq!(error.kind, "oversized_value");
    }

    #[test]
    fn raw_value_at_the_utf16_limit_is_accepted() {
        let path = format!("E:\\{}.exe", "a".repeat(MAX_UNITS - 7));
        assert_eq!(path.encode_utf16().count(), MAX_UNITS);
        assert_eq!(literal(&path), Ok(Target::Path(path)));
    }

    #[test]
    fn utf16_budget_counts_surrogate_pairs_instead_of_utf8_bytes() {
        let path = "\u{1f680}".repeat(MAX_UNITS / 2);
        assert!(path.len() > MAX_UNITS);
        assert_eq!(literal(&path), Ok(Target::Path(path.clone())));
        assert_eq!(literal(&(path + "a")).unwrap_err().kind, "oversized_value");
    }

    #[test]
    fn invalid_utf16_is_rejected() {
        for data in [vec![0xd800], vec![0xdc00], vec![65, 0xd800, 66]] {
            let error = decode(0, 1, (data.len() * 2) as u32, &data, |_| panic!("UTF-16")).unwrap_err();
            assert_eq!(error.kind, "invalid_utf16");
        }
    }

    #[test]
    fn embedded_nul_is_not_a_terminator() {
        for data in [vec![65, 0, 66], vec![65, 0, 0]] {
            let error = decode(0, 1, (data.len() * 2) as u32, &data, |_| panic!("NUL")).unwrap_err();
            assert_eq!(error.kind, "embedded_nul");
        }
    }

    #[test]
    fn optional_terminator_and_unused_buffer_tail_are_supported() {
        let path = r"E:\app.exe";
        let mut data = value(path);
        data.push(0);
        let bytes = (data.len() * 2) as u32;
        data.extend([0xd800, 0, 0]);
        assert_eq!(decode(0, 1, bytes, &data, |_| panic!("literal")), Ok(Target::Path(path.into())));
        assert_eq!(literal(path), Ok(Target::Path(path.into())));
    }

    #[test]
    fn empty_and_quote_empty_values_are_rejected_before_expansion() {
        for text in ["", " ", "\"\"", "\" \""] {
            for kind in [1, 2] {
                let data = value(text);
                let error = decode(0, kind, (data.len() * 2) as u32, &data, |_| panic!("empty")).unwrap_err();
                assert_eq!(error.kind, "empty_target");
            }
        }
        assert_eq!(decode(0, 1, 2, &[0], |_| panic!("empty")).unwrap_err().kind, "empty_target");
    }

    #[test]
    fn malformed_quotes_and_quoted_arguments_are_rejected() {
        for text in ["\"", "\"E:\\app.exe", "E:\\app.exe\"", "\"E:\\app.exe\" --flag", "E:\\ap\"p.exe", "\"\"E:\\app.exe\"\""] {
            assert_eq!(literal(text).unwrap_err().kind, "invalid_quotes");
        }
    }

    #[test]
    fn expanded_text_is_rechecked_for_nul_empty_and_quotes() {
        for (text, kind) in [("E:\\app\0.exe", "embedded_nul"), ("", "empty_target"), ("\"\"", "empty_target"), ("\"E:\\app.exe\" --flag", "invalid_quotes")] {
            let error = expanded(text).unwrap_err();
            assert_eq!(error.stage, "registry.expand");
            assert_eq!(error.kind, kind);
            assert_eq!(error.registry_type, Some(2));
        }
    }

    #[test]
    fn unquoted_text_is_never_split_into_program_and_arguments() {
        let text = r"E:\Program Files\app.exe --flag";
        assert_eq!(literal(text), Ok(Target::Path(text.into())));
    }

    #[test]
    fn expanded_text_obeys_the_same_utf16_budget() {
        let path = format!("E:\\{}.exe", "a".repeat(MAX_UNITS - 7));
        assert_eq!(expanded(&path), Ok(Target::Path(path.clone())));
        let error = expanded(&(path + "a")).unwrap_err();
        assert_eq!(error.stage, "registry.expand");
        assert_eq!(error.kind, "oversized_value");
    }
}

#[cfg(test)]
#[path="target_policy_whitespace_tests.rs"]
mod whitespace_tests;
