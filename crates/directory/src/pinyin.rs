//! UCD 15.1 kMandarin. See ../UNICODE-ALPHABET-LICENSE.txt. The launcher and name
//! collation share one immutable table. No filename or transliteration cache.
#[path = "alphabet_pinyin_initials.rs"]
mod initials;

const DATA: &[u8; 416 * 6 + 41_419 * 5] = include_bytes!("pinyin_15_1.bin");
const RECORDS: usize = 416 * 6;
const FIRST: usize = 0x4e00;
const BASIC_LEN: usize = 0xa000 - FIRST;

const fn point(i: usize) -> u32 {
    u32::from_le_bytes([DATA[i], DATA[i + 1], DATA[i + 2], 0])
}

const fn id(i: usize) -> u16 {
    u16::from_le_bytes([DATA[i + 3], DATA[i + 4]])
}

// A constant-time lookup for the common Han block on the sort hot path.
// Built at compile time. Other readings use the original sorted records.
static BASIC: [u16; BASIC_LEN] = {
    let mut result = [u16::MAX; BASIC_LEN];
    let mut i = RECORDS;
    while i < DATA.len() {
        let cp = point(i) as usize;
        if cp >= FIRST + BASIC_LEN {
            break;
        }
        if cp >= FIRST {
            result[cp - FIRST] = id(i);
        }
        i += 5;
    }
    result
};

/// Default single-character reading, normalized to lowercase ASCII without tones.
pub fn syllable(ch: char) -> Option<&'static [u8]> {
    let cp = ch as u32;
    let index = if let Some(&value) = BASIC.get((cp as usize).wrapping_sub(FIRST)) {
        if value == u16::MAX {
            return None;
        }
        value
    } else {
        if cp < 0x3400 || cp > point(DATA.len() - 5) {
            return None;
        }
        let (mut lo, mut hi) = (0, (DATA.len() - RECORDS) / 5);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if point(RECORDS + mid * 5) < cp {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let pos = RECORDS + lo * 5;
        if pos == DATA.len() || point(pos) != cp {
            return None;
        }
        id(pos)
    };
    let start = index as usize * 6;
    let fixed = &DATA[start..start + 6];
    Some(&fixed[..fixed.iter().position(|&c| c == 0).unwrap_or(6)])
}

/// Leading letter and remaining spelling for one name character. Keep the
/// context local to this word so "重庆" and "重量" can have different initials.
pub(crate) fn spelling(ch: char, tail: &str) -> (char, &'static [u8]) {
    if ch.is_ascii() {
        return (ch.to_ascii_lowercase(), &[]);
    }
    if matches!(ch, 'Ａ'..='Ｚ' | 'ａ'..='ｚ') {
        return (
            ((ch as u32 - 0xfee0) as u8).to_ascii_lowercase() as char,
            &[],
        );
    }
    let reading: Option<&[u8]> = match ch {
        '重' if tail.starts_with([
            '庆', '慶', '阳', '陽', '复', '複', '新', '启', '啟', '建', '装', '裝', '试', '試',
            '命',
        ]) =>
        {
            Some(b"chong")
        }
        '长' | '長'
            if tail.starts_with([
                '沙', '春', '江', '安', '城', '期', '度', '途', '文', '图', '圖',
            ]) =>
        {
            Some(b"chang")
        }
        '厦' | '廈' if tail.starts_with(['门', '門']) => Some(b"xia"),
        '地' if tail.starts_with(['理', '图', '圖', '区', '區', '址', '点', '點', '方', '球']) => {
            Some(b"di")
        }
        _ => syllable(ch),
    };
    if let Some((&first, rest)) = reading.and_then(|s| s.split_first()) {
        return (first as char, rest);
    }
    // Unicode 17 also supplies initials for rare characters not in the
    // older full-reading data. Unrecognized scripts keep their scalar order.
    (
        initials::letter(ch).map_or(ch, |c| c.to_ascii_lowercase() as char),
        &[],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_launcher_reading_round_trips_through_the_shared_table() {
        for i in (RECORDS..DATA.len()).step_by(5) {
            let ch = char::from_u32(point(i)).unwrap();
            let at = id(i) as usize * 6;
            assert!(at < RECORDS);
            let word = syllable(ch).unwrap();
            assert!(!word.is_empty() && word.iter().all(u8::is_ascii_lowercase));
            assert_eq!(word, &DATA[at..at + word.len()]);
            assert!(DATA[at + word.len()..at + 6].iter().all(|&b| b == 0));
        }
        assert_eq!(syllable('重'), Some(&b"zhong"[..]));
        assert_eq!(syllable('A'), None);
        assert_eq!(syllable('🗂'), None);
    }
}
