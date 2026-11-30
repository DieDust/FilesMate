//! Pure bounded query parsing. This crate has no filesystem or operation capability.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Term(Term),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    All,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Text {
        field: Field,
        value: String,
        wildcard: bool,
        case_sensitive: bool,
        use_default: bool,
    },
    Kind(bool),
    Scope {
        value: String,
        recursive: bool,
    },
    Regex {
        field: Field,
        pattern: String,
        case_sensitive: bool,
    },
    LocalModified {
        value: String,
    },
    Number {
        field: Numeric,
        op: Compare,
        value: i64,
    },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Name,
    Path,
    Extension,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Numeric {
    Size,
    Modified,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Compare {
    Eq,
    Lt,
    Le,
    Gt,
    Ge,
}
#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Left,
    Right,
    And,
    Or,
    Not,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub match_case: bool,
    pub match_path: bool,
    pub regex: bool,
    pub extended: bool,
}
pub fn parse(input: &str) -> Result<Expr, String> {
    parse_with(
        input,
        Flags {
            extended: true,
            ..Default::default()
        },
    )
}
pub fn parse_with(input: &str, flags: Flags) -> Result<Expr, String> {
    if input.encode_utf16().count() > 2048 {
        return Err("旧兼容查询最多 2048 UTF-16 单位".into());
    }
    if flags.regex {
        let pattern = if flags.extended {
            validate_rust_regex(input, flags.match_case)?;
            input.to_owned()
        } else {
            let prepared = regex_dialect::prepare(input)?;
            validate_rust_regex(&prepared, flags.match_case)?;
            prepared
        };
        return Ok(Expr::Term(Term::Regex {
            field: if flags.match_path {
                Field::Path
            } else {
                Field::Name
            },
            pattern,
            case_sensitive: flags.match_case,
        }));
    }
    let mut expr = parse_ast(input, flags.extended)?;
    apply_flags(&mut expr, flags);
    Ok(expr)
}
fn apply_flags(e: &mut Expr, f: Flags) {
    match e {
        Expr::Term(Term::Text {
            field,
            value,
            case_sensitive,
            use_default,
            wildcard,
            ..
        }) => {
            *case_sensitive = f.match_case && *field != Field::Extension;
            if *use_default && f.match_path {
                *field = Field::Path;
            }
            if !*case_sensitive && !*wildcard {
                if *field != Field::Extension {
                    if let Some(pattern) = ordinal_literal_pattern(value) {
                        let raw_field = *field;
                        *e = Expr::Term(Term::Regex {
                            field: raw_field,
                            pattern,
                            case_sensitive: true,
                        });
                        return;
                    }
                }
                *value = value.to_lowercase();
            }
        }
        Expr::And(a, b) | Expr::Or(a, b) => {
            apply_flags(a, f);
            apply_flags(b, f);
        }
        Expr::Not(e) => apply_flags(e, f),
        _ => {}
    }
}

fn ordinal_literal_pattern(value: &str) -> Option<String> {
    if !value.contains(['k', 'K', 'σ', 'Σ', 'ς', 'K']) {
        return None;
    }
    let mut pattern = String::new();
    for ch in value.chars() {
        match ch {
            'a'..='z' | 'A'..='Z' => {
                pattern.push('[');
                pattern.push(ch.to_ascii_lowercase());
                pattern.push(ch.to_ascii_uppercase());
                pattern.push(']');
            }
            'σ' | 'Σ' | 'ς' => pattern.push_str("[Σσς]"),
            // OrdinalIgnoreCase does not equate Kelvin sign with ASCII K, unlike regex casing.
            'K' => pattern.push(ch),
            other
                if other.to_uppercase().collect::<String>() == other.to_string()
                    && other.to_lowercase().collect::<String>() == other.to_string() =>
            {
                pattern.push_str(&regex::escape(&other.to_string()));
            }
            // Do not guess other cased alphabets; keep their existing documented boundary.
            _ => return None,
        }
    }
    Some(pattern)
}

pub fn validate_regex(pattern: &str, case: bool) -> Result<(), String> {
    let prepared = regex_dialect::prepare(pattern)?;
    validate_rust_regex(&prepared, case)
}
fn validate_rust_regex(pattern: &str, case: bool) -> Result<(), String> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(!case)
        .size_limit(2 * 1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map(|_| ())
        .map_err(|e| format!("正则无效或不受支持：{e}"))
}
fn enhanced_tokens(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut literal = false;
    let flush = |word: &mut String, tokens: &mut Vec<Token>, literal: &mut bool| {
        if !word.is_empty() {
            let w = std::mem::take(word);
            tokens.push(if *literal {
                Token::Word(w)
            } else {
                match w.to_ascii_uppercase().as_str() {
                    "AND" => Token::And,
                    "OR" => Token::Or,
                    "NOT" => Token::Not,
                    _ => Token::Word(w),
                }
            });
        }
        *literal = false;
    };
    for c in input.chars() {
        match c {
            '"' => {
                literal = true;
                quoted = !quoted;
            }
            '|' if !quoted => {
                flush(&mut word, &mut tokens, &mut literal);
                tokens.push(Token::Or);
            }
            '!' if !quoted && word.is_empty() => {
                tokens.push(Token::Not);
            }
            '(' | ')' if !quoted => {
                flush(&mut word, &mut tokens, &mut literal);
                tokens.push(if c == '(' { Token::Left } else { Token::Right });
            }
            c if c.is_whitespace() && !quoted => flush(&mut word, &mut tokens, &mut literal),
            _ => word.push(c),
        }
    }
    if quoted {
        return Err("引号未闭合".into());
    }
    flush(&mut word, &mut tokens, &mut literal);
    if tokens.len() > 128 {
        return Err("查询最多 128 个词法项".into());
    }
    Ok(tokens)
}
fn parse_ast(input: &str, extended: bool) -> Result<Expr, String> {
    let tokens = if extended {
        enhanced_tokens(input)?
    } else {
        legacy_tokens(input)?
    };
    if tokens.is_empty() {
        return Ok(Expr::All);
    }
    let mut p = Parser {
        tokens,
        i: 0,
        extended,
    };
    let result = p.or(0)?;
    if p.i != p.tokens.len() {
        return Err("括号或运算符位置无效".into());
    }
    Ok(result)
}

fn legacy_tokens(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut excluded = false;
    let flush =
        |tokens: &mut Vec<Token>, word: &mut String, excluded: &mut bool| -> Result<(), String> {
            if word.is_empty() {
                if *excluded {
                    return Err("排除符号后缺少查询项".into());
                }
            } else {
                let value = std::mem::take(word);
                // The old parser checks the OR sentinel after removing quotes, before negation.
                if value == "|" {
                    tokens.push(Token::Or);
                } else {
                    if *excluded {
                        tokens.push(Token::Not);
                    }
                    tokens.push(Token::Word(value));
                }
            }
            *excluded = false;
            Ok(())
        };
    for c in input.chars() {
        match c {
            '"' => quoted = !quoted,
            '|' if !quoted => {
                flush(&mut tokens, &mut word, &mut excluded)?;
                tokens.push(Token::Or);
            }
            c if c.is_whitespace() && !quoted => flush(&mut tokens, &mut word, &mut excluded)?,
            '!' if !quoted && word.is_empty() => excluded = true,
            _ => word.push(c),
        }
    }
    if quoted {
        return Err("引号未闭合".into());
    }
    flush(&mut tokens, &mut word, &mut excluded)?;
    if tokens.len() > 128 {
        return Err("查询最多 128 个词法项".into());
    }
    Ok(tokens)
}
/// Conditions are compiled directly into the AST, never interpolated into user query text.
pub fn parse_extensions(value: &str) -> Result<Vec<String>, String> {
    let tokens: Vec<_> = value
        .split(|c: char| c.is_whitespace() || [',', ';', '，', '；'].contains(&c))
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() || tokens.len() > 64 {
        return Err("扩展名须为 1–64 个后缀".into());
    }
    let mut result = Vec::new();
    for token in tokens {
        let suffix = token.trim_start_matches(['*', '.']).to_ascii_lowercase();
        if suffix.is_empty()
            || suffix.len() > 20
            || !suffix.as_bytes()[0].is_ascii_alphanumeric()
            || !suffix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c))
        {
            return Err("扩展名后缀无效".into());
        }
        if !result.contains(&suffix) {
            result.push(suffix);
        }
    }
    Ok(result)
}

pub fn extension_condition(value: &str) -> Result<Expr, String> {
    term(&format!("ext:{value}"), false)
}
pub fn size_condition(value: &str) -> Result<Expr, String> {
    term(&format!("size:{value}"), false)
}
pub fn modified_condition(value: &str) -> Result<Expr, String> {
    term(&format!("dm:{value}"), false)
}

struct Parser {
    tokens: Vec<Token>,
    i: usize,
    extended: bool,
}
impl Parser {
    fn or(&mut self, depth: usize) -> Result<Expr, String> {
        let mut e = self.and(depth)?;
        while self.tokens.get(self.i) == Some(&Token::Or) {
            self.i += 1;
            e = Expr::Or(Box::new(e), Box::new(self.and(depth)?));
        }
        Ok(e)
    }
    fn and(&mut self, depth: usize) -> Result<Expr, String> {
        let mut e = self.unary(depth)?;
        loop {
            match self.tokens.get(self.i) {
                None | Some(Token::Right | Token::Or) => break,
                Some(Token::And) => {
                    self.i += 1;
                }
                _ => {}
            }
            e = Expr::And(Box::new(e), Box::new(self.unary(depth)?));
        }
        Ok(e)
    }
    fn unary(&mut self, depth: usize) -> Result<Expr, String> {
        if depth > 16 {
            return Err("查询括号/否定深度最多 16".into());
        }
        match self.tokens.get(self.i).cloned() {
            Some(Token::Not) => {
                self.i += 1;
                Ok(Expr::Not(Box::new(self.unary(depth + 1)?)))
            }
            Some(Token::Left) => {
                self.i += 1;
                let e = self.or(depth + 1)?;
                if self.tokens.get(self.i) != Some(&Token::Right) {
                    return Err("括号未闭合".into());
                }
                self.i += 1;
                Ok(e)
            }
            Some(Token::Word(w)) => {
                self.i += 1;
                term(&w, self.extended)
            }
            _ => Err("缺少查询项".into()),
        }
    }
}
fn term(w: &str, extended: bool) -> Result<Expr, String> {
    let drive = w.len() >= 2 && w.as_bytes()[0].is_ascii_alphabetic() && w.as_bytes()[1] == b':';
    if drive || w.starts_with(r"\\") {
        return Ok(Expr::Term(Term::Scope {
            value: normalize_scope(&if w.len() == 2 {
                format!("{w}\\")
            } else {
                w.into()
            })?,
            recursive: true,
        }));
    }
    let (field, value) = w.split_once(':').unwrap_or(("name", w));
    if !extended
        && w.contains(':')
        && !["file", "folder", "ext", "path", "parent", "size", "dm"]
            .contains(&field.to_ascii_lowercase().as_str())
    {
        return Err(format!("旧语法不支持查询字段：{field}；可显式启用增强语法"));
    }
    match field.to_ascii_lowercase().as_str() {
        "file" | "folder" => Ok(Expr::And(
            Box::new(Expr::Term(Term::Kind(field.eq_ignore_ascii_case("folder")))),
            Box::new(Expr::Term(Term::Text {
                field: Field::Name,
                value: value.into(),
                wildcard: value.contains(['*', '?']),
                case_sensitive: false,
                use_default: false,
            })),
        )),
        "parent" => Ok(Expr::Term(Term::Scope {
            value: normalize_scope(value)?,
            recursive: false,
        })),
        "dm" => {
            local_window(value, "2026-10-11")?;
            Ok(Expr::Term(Term::LocalModified {
                value: value.into(),
            }))
        }
        "size" if value.contains("..") => {
            let parts = value.split("..").collect::<Vec<_>>();
            if parts.len() != 2 {
                return Err("大小范围为 min..max".into());
            }
            let min = size_with_mode(parts[0], extended)?;
            let max = size_with_mode(parts[1], extended)?;
            if min > max {
                return Err("大小范围顺序无效".into());
            }
            Ok(Expr::And(
                Box::new(Expr::Term(Term::Number {
                    field: Numeric::Size,
                    op: Compare::Ge,
                    value: min,
                })),
                Box::new(Expr::Term(Term::Number {
                    field: Numeric::Size,
                    op: Compare::Le,
                    value: max,
                })),
            ))
        }
        "ext" => {
            let mut result = None;
            for ext in parse_extensions(value)? {
                let e = Expr::Term(Term::Text {
                    field: Field::Extension,
                    value: ext,
                    wildcard: false,
                    case_sensitive: false,
                    use_default: false,
                });
                result = Some(if let Some(old) = result {
                    Expr::Or(Box::new(old), Box::new(e))
                } else {
                    e
                });
            }
            Ok(Expr::And(
                Box::new(Expr::Term(Term::Kind(false))),
                Box::new(result.unwrap()),
            ))
        }
        _ => simple_term(w, extended).map(Expr::Term),
    }
}
/// Lexical Windows scope normalization. No path is opened or resolved through the filesystem.
pub fn normalize_scope(input: &str) -> Result<String, String> {
    let value = input.trim().trim_matches('\"').replace('/', "\\");
    if value.encode_utf16().count() > 4096 || value.contains(['\0', '*', '?']) {
        return Err("范围路径无效或设备路径不受支持".into());
    }
    let drive = value.len() >= 3
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.as_bytes()[1] == b':'
        && value.as_bytes()[2] == b'\\';
    let unc = value.starts_with(r"\\");
    if !drive && !unc {
        return Err("范围必须为完整驱动器或 UNC 路径".into());
    }
    let (prefix, tail, minimum) = if drive {
        (value[..2].to_string(), &value[3..], 0)
    } else {
        (String::from(r"\\"), &value[2..], 2)
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in tail.split('\\').filter(|p| !p.is_empty()) {
        match part {
            "." => {}
            ".." => {
                if parts.len() <= minimum {
                    return Err("范围超出根目录".into());
                }
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    if unc && parts.len() < 2 {
        return Err("UNC 范围需要服务器和共享名".into());
    }
    if unc {
        Ok(format!("{prefix}{}", parts.join("\\")))
    } else if parts.is_empty() {
        Ok(prefix)
    } else {
        Ok(format!("{prefix}\\{}", parts.join("\\")))
    }
}
fn simple_term(w: &str, extended: bool) -> Result<Term, String> {
    let (field, value) = w.split_once(':').unwrap_or(("name", w));
    if value.is_empty() {
        return Err("字段值为空".into());
    }
    match field.to_ascii_lowercase().as_str() {
        "name" | "path" | "ext" => Ok(Term::Text {
            field: match field.to_ascii_lowercase().as_str() {
                "path" => Field::Path,
                "ext" => Field::Extension,
                _ => Field::Name,
            },
            value: value
                .trim_start_matches(if field.eq_ignore_ascii_case("ext") {
                    '.'
                } else {
                    '\0'
                })
                .to_string(),
            wildcard: value.contains(['*', '?']) && !field.eq_ignore_ascii_case("path"),
            case_sensitive: false,
            use_default: w.split_once(':').is_none(),
        }),
        "type" => match value.to_ascii_lowercase().as_str() {
            "file" => Ok(Term::Kind(false)),
            "dir" | "folder" => Ok(Term::Kind(true)),
            _ => Err("type 支持 file、dir、folder".into()),
        },
        "size" | "modified" | "date" => {
            let value = value.trim();
            let (op, v) = if let Some(v) = value.strip_prefix(">=") {
                (Compare::Ge, v)
            } else if let Some(v) = value.strip_prefix("<=") {
                (Compare::Le, v)
            } else if let Some(v) = value.strip_prefix('>') {
                (Compare::Gt, v)
            } else if let Some(v) = value.strip_prefix('<') {
                (Compare::Lt, v)
            } else {
                (Compare::Eq, value.trim_start_matches('='))
            };
            let field = if field.eq_ignore_ascii_case("size") {
                Numeric::Size
            } else {
                Numeric::Modified
            };
            let value = if field == Numeric::Size {
                size_with_mode(v, extended)?
            } else {
                date(v)?
            };
            Ok(Term::Number { field, op, value })
        }
        _ => Err(format!("未知查询字段：{field}")),
    }
}
fn size_with_mode(v: &str, extended: bool) -> Result<i64, String> {
    if !extended && v.trim().to_ascii_lowercase().ends_with("ib") {
        return Err("旧大小单位支持 B、KB、MB、GB、TB；KiB 等须启用增强语法".into());
    }
    size(v)
}
fn size(v: &str) -> Result<i64, String> {
    let v = v.trim();
    let split = v
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(v.len());
    let number = &v[..split];
    let unit = v[split..].trim().to_ascii_uppercase();
    let factor: u128 = match unit.as_str() {
        "" | "B" => 1,
        "KB" | "KIB" => 1024,
        "MB" | "MIB" => 1024 * 1024,
        "GB" | "GIB" => 1024 * 1024 * 1024,
        "TB" | "TIB" => 1024u128.pow(4),
        _ => return Err("未知大小单位".into()),
    };
    let parts = number.split('.').collect::<Vec<_>>();
    if parts.len() > 2 || parts[0].is_empty() || parts.iter().any(|p| p.is_empty()) {
        return Err("大小应为非负数".into());
    }
    let fractional = parts.get(1).map(|s| s.len()).unwrap_or(0);
    if fractional > 18 {
        return Err("小数精度超过 18 位".into());
    }
    let numerator = parts.join("").parse::<u128>().map_err(|_| "大小无效")?;
    let bytes = numerator.checked_mul(factor).ok_or("大小溢出")? / 10u128.pow(fractional as u32);
    i64::try_from(bytes).map_err(|_| "大小溢出".into())
}
pub fn local_window(v: &str, today: &str) -> Result<(i64, i64), String> {
    let today = date(today)? / 86400000;
    let v = v.trim().to_ascii_lowercase();
    if v == "today" {
        return Ok((today, today + 1));
    }
    if v == "yesterday" {
        return Ok((today - 1, today));
    }
    if let Some(n) = v.strip_suffix("days") {
        let days = n.parse::<i64>().map_err(|_| "天数无效")?;
        if !(1..=36500).contains(&days) {
            return Err("天数为 1–36500".into());
        }
        return Ok((today + 1 - days, today + 1));
    }
    let parts = v.split("..").collect::<Vec<_>>();
    if parts.len() > 2 {
        return Err("日期范围无效".into());
    }
    if parts.iter().any(|part| *part == "9999-12-31") {
        return Err("本地日期必须早于 9999-12-31".into());
    }
    let start = date(parts[0])? / 86400000;
    let end = date(parts[parts.len() - 1])? / 86400000 + 1;
    if start >= end {
        return Err("日期范围顺序无效".into());
    }
    Ok((start, end))
}
pub fn civil_date(days: i64) -> (i32, u16, u16) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yo = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yo + era * 400;
    let doy = doe - (365 * yo + yo / 4 - yo / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    y += i64::from(m <= 2);
    (y as i32, m as u16, d as u16)
}
fn date(v: &str) -> Result<i64, String> {
    if v.len() != 10
        || v.as_bytes()[4] != b'-'
        || v.as_bytes()[7] != b'-'
        || !v
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return Err("日期格式为 YYYY-MM-DD".into());
    }
    let parts = v
        .split('-')
        .map(str::parse::<i64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "日期格式为 YYYY-MM-DD（UTC）")?;
    if parts.len() != 3 {
        return Err("日期格式为 YYYY-MM-DD（UTC）".into());
    }
    let (y, m, d) = (parts[0], parts[1], parts[2]);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    };
    if !(1970..=9999).contains(&y) || d < 1 || d > days {
        return Err("日期无效".into());
    }
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yo = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yo * 365 + yo / 4 - yo / 100 + doy;
    Ok((era * 146097 + doe - 719468) * 86400000)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_units_negation_scope_and_dates_are_explicit() {
        assert!(matches!(
            parse_with("alpha OR beta", Flags::default()).unwrap(),
            Expr::And(..)
        ));
        assert!(matches!(parse("alpha OR beta").unwrap(), Expr::Or(..)));
        assert!(
            matches!(parse_with("(report)",Flags::default()).unwrap(),Expr::Term(Term::Text{value,..})if value=="(report)")
        );
        assert_eq!(size("1kb").unwrap(), 1024);
        assert_eq!(size("1.5 MB").unwrap(), 1572864);
        assert!(parse("file:*.txt | folder:child !file:backup").is_ok());
        assert!(parse(r#"parent:"E:\root" ext:txt;md dm:today size:1kb..2kb"#).is_ok());
        assert_eq!(
            local_window("yesterday", "2026-10-11").unwrap().1,
            local_window("today", "2026-10-11").unwrap().0
        );
        assert_eq!(
            local_window("2026-10-01..2026-10-11", "2026-10-11")
                .unwrap()
                .1
                - local_window("2026-10-01..2026-10-11", "2026-10-11")
                    .unwrap()
                    .0,
            11
        );
        for bad in [
            "x |",
            "!",
            "size:2kb..1kb",
            "dm:0days",
            "dm:2026-02-30",
            "parent:relative",
            "parent:E:relative",
            "parent:\\server",
            "content:secret",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(
            parse_with(
                "(?<=x)y",
                Flags {
                    regex: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(
            matches!(parse("\"AND\"").unwrap(),Expr::Term(Term::Text{value,..})if value=="and")
        );
    }

    #[test]
    fn utf16_limits_and_legacy_lexing_are_independent_from_enhanced_mode() {
        assert!(parse_with(&"中".repeat(2048), Flags::default()).is_ok());
        assert!(parse_with(&"中".repeat(2049), Flags::default()).is_err());
        assert!(parse_with(&"😀".repeat(1024), Flags::default()).is_ok());
        assert!(parse_with(&"😀".repeat(1025), Flags::default()).is_err());
        assert!(matches!(
            parse_with(&format!("{}word", "!".repeat(200)), Flags::default()).unwrap(),
            Expr::Not(_)
        ));
        assert!(parse_with("! word", Flags::default()).is_err());
        assert!(parse_with("size:\" >= 1kb\"", Flags::default()).is_ok());
        assert!(parse_with("dm:2026-9-28", Flags::default()).is_err());
        assert_eq!(
            normalize_scope(r#" "E:/samples/../safe" "#).unwrap(),
            r"E:\safe"
        );
        assert_eq!(
            normalize_scope(r"\\server\share\child\..").unwrap(),
            r"\\server\share"
        );
    }
    #[test]
    fn bounded_grammar_and_dates() {
        assert!(parse("(ext:txt OR ext:md) NOT type:dir size:>=1KiB date:>=2024-02-29").is_ok());
        assert!(parse("date:2023-02-29").is_err());
        assert!(parse("name:\"中文 报告\"").is_ok());
        assert!(parse("name:\"broken").is_err());
        assert!(parse("x OR").is_err());
        assert!(parse(&"(".repeat(18)).is_err());
        assert_eq!(date("1970-01-01").unwrap(), 0);
        assert_eq!(date("2000-01-01").unwrap(), 946684800000);
        assert!(size("999999999999999999GiB").is_err());
    }
}

#[cfg(test)]
#[path = "regex_compatibility.rs"]
mod regex_compatibility;

/// Known compatibility boundaries are visible in the existing owned panel, without new protocol fields.
pub fn compatibility_notice(text: &str, flags: Flags) -> Option<&'static str> {
    if flags.regex && !flags.extended {
        Some("旧正则兼容子集：不等价的字符类/量词会报错；Unicode 大小写仍有边界差异。")
    } else if !flags.regex
        && !flags.match_case
        && ordinal_literal_pattern(text).is_none()
        && text.contains(['k', 'K', 'σ', 'Σ', 'ς', 'K'])
    {
        Some("部分 Unicode 大小写与旧版尚不等价；需要精确结果时请区分大小写。")
    } else {
        None
    }
}
#[path = "regex_dialect.rs"]
mod regex_dialect;
