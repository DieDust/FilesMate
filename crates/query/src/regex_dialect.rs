//! Bounded legacy-to-Rust normalization. Ambiguous dialect features are refused, never guessed.
fn unsupported(feature: &str) -> String {
    format!("旧正则不支持兼容转换：{feature}；可明确启用增强语法使用 Rust 正则语义")
}
pub(super) fn prepare(pattern: &str) -> Result<String, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut in_class = false;
    let mut multiline = false;
    while i < chars.len() {
        let c = chars[i];
        if c as u32 > 0xffff {
            return Err(unsupported("补充平面字面量的 UTF-16 量词"));
        }
        if c == '\\' {
            let next = *chars.get(i + 1).ok_or_else(|| unsupported("不完整转义"))?;
            if "pP".contains(next) {
                return Err(unsupported("Unicode 块/类别的集合语义"));
            }
            if "wWbBdD".contains(next) {
                return Err(unsupported("Unicode 字符类或词边界"));
            }
            if "xu".contains(next) && chars.get(i + 2) == Some(&'{') {
                return Err(unsupported("Rust 花括号字符转义"));
            }
            out.push(c);
            out.push(next);
            i += 2;
            continue;
        }
        if c == '[' {
            if in_class || chars.get(i + 1) == Some(&'^') {
                return Err(unsupported("嵌套、减法或否定字符类"));
            }
            in_class = true;
        } else if c == ']' {
            in_class = false;
        }
        if in_class && ['&', '-', '~'].contains(&c) && chars.get(i + 1) == Some(&c) {
            return Err(unsupported("字符类集合运算"));
        }
        if !in_class && c == '(' && chars.get(i + 1) == Some(&'?') {
            if chars.get(i + 2) == Some(&'P') {
                return Err(unsupported("Python 命名组"));
            }
            if chars.get(i + 2) == Some(&'\'') {
                let end = (i + 3..chars.len())
                    .find(|at| chars[*at] == '\'')
                    .ok_or_else(|| unsupported("命名组未闭合"))?;
                let name: String = chars[i + 3..end].iter().collect();
                if name.is_empty()
                    || !name.as_bytes()[0].is_ascii_alphabetic() && !name.starts_with('_')
                    || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    return Err(unsupported("非 ASCII 或数字命名组"));
                }
                out.push_str("(?<");
                out.push_str(&name);
                out.push('>');
                i = end + 1;
                continue;
            }
            let flags: String = chars[i + 2..]
                .iter()
                .take_while(|c| c.is_ascii_alphabetic() || **c == '-')
                .collect();
            if flags.chars().any(|c| "uUR".contains(c)) {
                return Err(unsupported("Rust 专属模式标志"));
            }
            if flags.contains('m') && chars.get(i + 2 + flags.len()) == Some(&':') {
                return Err(unsupported("作用域多行锚点"));
            }
            let mut disabled = false;
            for flag in flags.chars() {
                if flag == '-' {
                    disabled = true;
                } else if flag == 'm' {
                    multiline = !disabled;
                }
            }
        }
        if !in_class && c == '.' && !matches!(chars.get(i + 1), Some('*' | '+')) {
            return Err(unsupported("点号的单 UTF-16 单位/有界量词"));
        }
        if !in_class && c == '$' && !multiline {
            if i + 1 != chars.len() {
                return Err(unsupported("非末尾的单行结束锚点"));
            }
            // Matching only: consuming the optional LF is equivalent for a terminal anchor.
            out.push_str("(?:\\n?\\z)");
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    Ok(out)
}
