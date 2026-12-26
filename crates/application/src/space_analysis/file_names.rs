//! Disk analysis reads names directly from the inventory. Most extension
//! lookups and filters need no per-file allocation, including the MCP path.
use std::{borrow::Cow, collections::HashMap};

pub(super) fn ext<'a>(name: &[u16], scratch: &'a mut [u8; 32]) -> Cow<'a, str> {
    folded_extension(name, scratch, true)
}

pub fn suffix<'a>(name: &[u16], scratch: &'a mut [u8; 32]) -> Cow<'a, str> {
    folded_extension(name, scratch, false)
}

// The common extension fits in a stack buffer. Keep the original Unicode
// lowercasing (including contextual mappings) for non-ASCII or long suffixes.
fn folded_extension<'a>(
    name: &[u16],
    scratch: &'a mut [u8; 32],
    include_dot: bool,
) -> Cow<'a, str> {
    let Some(i) = name.iter().rposition(|&ch| ch == 46) else {
        return Cow::Borrowed("");
    };
    if i == 0 || i + 1 == name.len() {
        return Cow::Borrowed("");
    }
    let suffix = &name[i + usize::from(!include_dot)..];
    if suffix.len() <= scratch.len() && suffix.iter().all(|&ch| ch < 128) {
        for (out, &ch) in scratch.iter_mut().zip(suffix) {
            *out = (ch as u8).to_ascii_lowercase();
        }
        return Cow::Borrowed(std::str::from_utf8(&scratch[..suffix.len()]).unwrap());
    }
    Cow::Owned(String::from_utf16_lossy(suffix).to_lowercase())
}

pub fn by_extension<T: Default>(
    map: &mut HashMap<String, T>,
    key: Cow<'_, str>,
    update: impl FnOnce(&mut T),
) {
    if let Some(value) = map.get_mut(key.as_ref()) {
        update(value);
    } else {
        update(map.entry(key.into_owned()).or_default());
    }
}

/// Reuse the UTF-8 buffer for each match in a scan. Keep the contextual
/// final-sigma mapping and replacement of unpaired UTF-16 surrogates.
pub(super) fn name_contains(name: &[u16], needle: &str, scratch: &mut String) -> bool {
    if name.len() <= 256 && name.iter().all(|&c| c < 128) {
        if !needle.is_ascii() {
            return false;
        }
        let mut ascii = [0u8; 256];
        for (lower, &c) in ascii.iter_mut().zip(name) {
            *lower = (c as u8).to_ascii_lowercase();
        }
        return std::str::from_utf8(&ascii[..name.len()])
            .unwrap()
            .contains(needle);
    }
    scratch.clear();
    for unit in char::decode_utf16(name.iter().copied()) {
        let c = unit.unwrap_or(char::REPLACEMENT_CHARACTER);
        if c == 'Σ' {
            return String::from_utf16_lossy(name)
                .to_lowercase()
                .contains(needle);
        } else if c.is_ascii() {
            scratch.push(c.to_ascii_lowercase());
        } else {
            scratch.extend(c.to_lowercase());
        }
    }
    scratch.contains(needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_match_utf16_lossy_lowercase_including_final_sigma() {
        let mut scratch = String::new();
        let cases = [
            "",
            ".env",
            "System32.OPUS",
            "报告.中文",
            "日記の整理.XLSX",
            "Ｐ価格.JPG",
            "ΟΣ.ΤΈΛΟΣ",
            "Σ",
            "ΟΔΟΣ",
            "İstanbul.ΣΣ",
            "🗂資產.📷",
            "ΔΣ\u{301}.txt",
            &"Very_Long_Alpha".repeat(42),
        ];
        let needles = [
            "", "system", "报告", "中文", "日記", "ς", "σ", "i", "i\u{307}", ".📷", "🗂", ".txt",
            "\u{fffd}", "alpha", "a日",
        ];
        for value in cases {
            let units: Vec<_> = value.encode_utf16().collect();
            for extra in [vec![], vec![0xd800], vec![0xdead, 65, 0x65e5]] {
                let input: Vec<u16> = units.iter().copied().chain(extra).collect();
                let expected = String::from_utf16_lossy(&input).to_lowercase();
                for needle in needles {
                    assert_eq!(
                        name_contains(&input, needle, &mut scratch),
                        expected.contains(needle),
                        "{input:?}, {needle:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn tool_and_ui_group_the_same_suffix_with_their_original_spelling_convention() {
        for (name, expected) in [
            ("README", ""),
            (".gitignore", ""),
            ("file.", ""),
            ("A.B.JpG", "jpg"),
            ("A.ドキュメント", "ドキュメント"),
            ("海.ΣΣ", "σς"),
            (".docs.CsV", "csv"),
            (
                "a.abcdefghijklmnopqrstuvxyzABCDEFGHIJK",
                "abcdefghijklmnopqrstuvxyzabcdefghijk",
            ),
        ] {
            let units: Vec<_> = name.encode_utf16().collect();
            let mut buf = [0; 32];
            let key = suffix(&units, &mut buf);
            assert_eq!(key, expected);
            if expected.is_ascii() && expected.len() < 32 {
                assert!(matches!(key, Cow::Borrowed(_)));
            }
            let display = ext(&units, &mut buf);
            assert_eq!(
                display.as_ref(),
                if expected.is_empty() {
                    String::new()
                } else {
                    format!(".{expected}")
                }
            );
        }
    }
}
