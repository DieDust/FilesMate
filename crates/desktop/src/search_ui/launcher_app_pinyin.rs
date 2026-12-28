//! Accentless full pinyin keys for verified launcher display names only.
//! Share the directory's Unihan readings, without changing launcher tokenization.
use fm_application::mandarin_syllable as syllable;

const MAX_LABEL_BYTES: usize = 288;
const MAX_LABEL_CHARS: usize = 96;
const MAX_QUERY_BYTES: usize = 64;

#[derive(Debug)]
pub(super) struct Keys {
    flat: Vec<u8>,
    ends: Vec<u16>,
}

impl Keys {
    pub(super) fn for_label(text: &str) -> Option<Self> {
        if text.is_empty() || text.len() > MAX_LABEL_BYTES { return None; }
        let mut result = Self { flat: Vec::with_capacity(text.len()), ends: Vec::new() };
        let mut ascii_run = false;
        let mut han = false;
        for (i, ch) in text.chars().enumerate() {
            if i >= MAX_LABEL_CHARS { return None; }
            if ch.is_ascii_alphanumeric() {
                ascii_run = true;
                result.flat.push(ch.to_ascii_lowercase() as u8);
                continue;
            }
            if ascii_run {
                result.ends.push(result.flat.len() as u16);
                ascii_run = false;
            }
            if ch.is_whitespace() || matches!(ch, '-' | '_' | '.' | '(' | ')' | '（' | '）' | '·') {
                continue;
            }
            // Unknown han/other script is not silently skipped: that would
            // manufacture a pronunciation across unrecognized words.
            let spell = syllable(ch)?;
            han = true;
            result.flat.extend_from_slice(spell);
            result.ends.push(result.flat.len() as u16);
        }
        if ascii_run { result.ends.push(result.flat.len() as u16); }
        han.then_some(result)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Match { Exact, Prefix }

pub(super) struct Query {
    flat: Vec<u8>,
    breaks: Vec<u16>,
}

impl Query {
    /// Receive only the current app lane's already admitted, case-folded literal.
    /// No new parser behavior or case-sensitive alias is implied.
    pub(super) fn new(text: &str) -> Option<Self> {
        let text = text.trim_matches(' ');
        if text.len() > MAX_QUERY_BYTES || !text.bytes().all(|b| b.is_ascii_alphabetic() || b == b' ') {
            return None;
        }
        let mut flat = Vec::with_capacity(text.len());
        let mut breaks = Vec::new();
        for part in text.split(' ').filter(|s| !s.is_empty()) {
            if !flat.is_empty() { breaks.push(flat.len() as u16); }
            flat.extend(part.bytes().map(|b| b.to_ascii_lowercase()));
        }
        (flat.len() >= 2).then_some(Self { flat, breaks })
    }
    pub(super) fn matches(&self, keys: &Keys) -> Option<Match> {
        if !keys.flat.starts_with(&self.flat) || !self.breaks.iter().all(|b| keys.ends.binary_search(b).is_ok()) {
            return None;
        }
        Some(if keys.flat.len() == self.flat.len() { Match::Exact } else { Match::Prefix })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn m(text: &str, label: &str) -> Option<Match> {
        Query::new(text)?.matches(&Keys::for_label(label)?)
    }
    #[test]
    fn baidu_full_pinyin_and_token_boundaries() {
        assert_eq!(m("baidu", "百度网盘"), Some(Match::Prefix));
        assert_eq!(m("BAI du wang pan", "百度网盘"), Some(Match::Exact));
        assert_eq!(m("baidu wangp", "百度网盘"), Some(Match::Prefix));
        assert_eq!(m("ba idu", "百度网盘"), None);
        assert_eq!(m("baidu", "卸载百度网盘"), None);
        assert_eq!(m("xie zai baidu", "卸载百度网盘"), Some(Match::Prefix));
        assert_eq!(m("a", "百度网盘"), None);
    }
    #[test]
    fn do_not_convert_paths_file_extensions_or_invalid_words() {
        assert!(Query::new("baidu.exe").is_none());
        assert!(Query::new(r"C:\baidu").is_none());
        assert!(Query::new("baidu|disk").is_none());
        assert!(Query::new("百度").is_none());
        assert!(Keys::for_label("English App").is_none());
        assert!(Keys::for_label("百度🪄网盘").is_none());
        assert_eq!(m("QQ yin", "QQ音乐"), Some(Match::Prefix));
        assert_eq!(m("lv", "吕"), Some(Match::Exact));
    }
}
