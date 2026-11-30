//! Legacy anchored wildcard matching over UTF-16 units (the .NET query's string representation).
/// Query length is bounded by syntax::parse_with. No regex program or filesystem access is created.
pub fn matches(pattern: &str, candidate: &str, match_case: bool) -> bool {
    fn folded_units(text: &str, match_case: bool) -> Vec<u16> {
        text.encode_utf16()
            .map(|unit| {
                if match_case {
                    return unit;
                }
                // .NET invariant regex casing preserves code-unit count; surrogate units do not fold.
                let Some(ch) = char::from_u32(unit as u32) else {
                    return unit;
                };
                let mut lower = ch.to_lowercase();
                let first = lower.next().unwrap();
                if lower.next().is_some() || first as u32 > 0xffff {
                    unit
                } else {
                    first as u16
                }
            })
            .collect()
    }
    let pattern = folded_units(pattern, match_case);
    let candidate = folded_units(candidate, match_case);
    fn full(pattern: &[u16], text: &[u16]) -> bool {
        let (mut p, mut t) = (0, 0);
        let (mut star, mut retry) = (None, 0);
        while t < text.len() {
            if p < pattern.len()
                && ((pattern[p] == b'?' as u16 && text[t] != b'\n' as u16)
                    || (pattern[p] != b'*' as u16
                        && pattern[p] != b'?' as u16
                        && pattern[p] == text[t]))
            {
                p += 1;
                t += 1;
            } else if p < pattern.len() && pattern[p] == b'*' as u16 {
                star = Some(p);
                p += 1;
                retry = t;
            } else if let Some(at) = star {
                if retry >= text.len() || text[retry] == b'\n' as u16 {
                    return false;
                }
                retry += 1;
                t = retry;
                p = at + 1;
            } else {
                return false;
            }
        }
        while p < pattern.len() && pattern[p] == b'*' as u16 {
            p += 1;
        }
        p == pattern.len()
    }
    // .NET's generated ^...$ pattern also accepts a final LF at the end anchor.
    full(&pattern, &candidate)
        || (candidate.last() == Some(&(b'\n' as u16))
            && full(&pattern, &candidate[..candidate.len() - 1]))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn anchored_utf16_wildcards_match_old_dot_and_final_newline_semantics() {
        assert!(!matches("?", "😀", true));
        assert!(matches("??", "😀", true));
        assert!(matches("report*.pdf", "REPORT2.PDF", false));
        assert!(!matches("report*.pdf", "REPORT2.PDF", true));
        assert!(!matches("port", "report", false));
        assert!(!matches("*", "a\nb", true));
        assert!(matches("a*", "a\n", true));
        assert!(matches("*a*b?", "xxaaabbbbc", true));
    }
}
