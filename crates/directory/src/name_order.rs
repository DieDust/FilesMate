//! One collation for native pages, SQLite projections and search merges.
//! Compare the expanded spelling as a stream: "安" + "徽" and "anhui"
//! must share the same primary key, even across syllable boundaries.
use std::cmp::Ordering;

enum Part<'a> {
    Letter(char),
    Number(&'a [u8]),
}

struct Key<'a> {
    remaining: &'a str,
    letters: &'static [u8],
}

impl<'a> Key<'a> {
    fn new(remaining: &'a str) -> Self {
        Self {
            remaining,
            letters: &[],
        }
    }

    #[inline]
    fn next(&mut self) -> Option<Part<'a>> {
        if let Some((&letter, rest)) = self.letters.split_first() {
            self.letters = rest;
            return Some(Part::Letter(letter as char));
        }
        let mut chars = self.remaining.chars();
        let ch = chars.next()?;
        if ch.is_ascii_digit() {
            let count = self
                .remaining
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            let (digits, rest) = self.remaining.split_at(count);
            self.remaining = rest;
            return Some(Part::Number(digits.as_bytes()));
        }
        self.remaining = chars.as_str();
        let (first, rest) = crate::pinyin::spelling(ch, self.remaining);
        self.letters = rest;
        Some(Part::Letter(first))
    }
}

fn numbers(left: &[u8], right: &[u8]) -> Ordering {
    fn significant(run: &[u8]) -> &[u8] {
        &run[run.iter().take_while(|&&b| b == b'0').count()..]
    }
    let (a, b) = (significant(left), significant(right));
    a.len()
        .cmp(&b.len())
        .then_with(|| a.cmp(b))
        .then_with(|| left.len().cmp(&right.len()))
}

/// Pinyin and Latin names share one A–Z order. Numeric runs never need
/// integer parsing. Use the unexpanded keys only after an entire phonetic
/// tie, so homophones stay distinct without overriding later characters.
pub fn natural(left: &str, right: &str) -> Ordering {
    let (a, b) = (left.as_bytes(), right.as_bytes());
    let mut prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if prefix == a.len() && prefix == b.len() {
        return Ordering::Equal;
    }
    if let (Some(&x), Some(&y)) = (a.get(prefix), b.get(prefix)) {
        let (dx, dy) = (x.is_ascii_digit(), y.is_ascii_digit());
        // Back up if a shared digit run ends on just one side: 12a < 123.
        if dx && dy || (dx || dy) && prefix > 0 && a[prefix - 1].is_ascii_digit() {
            let start = a[..prefix]
                .iter()
                .rposition(|x| !x.is_ascii_digit())
                .map_or(0, |i| i + 1);
            let run = |s: &[u8]| s[start..].iter().take_while(|x| x.is_ascii_digit()).count();
            return numbers(&a[start..start + run(a)], &b[start..start + run(b)]);
        }
        // Directory and index keys are already case-folded. Avoid spelling
        // or decoding anything for a difference between two ASCII bytes.
        if x.is_ascii() && y.is_ascii() && !x.eq_ignore_ascii_case(&y) {
            return x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
        }
    }

    // The difference can be inside a UTF-8 scalar. Revisit the preceding
    // non-ASCII character too: the next character may change its reading.
    while !left.is_char_boundary(prefix) {
        prefix -= 1;
    }
    if prefix > 0 && !a[prefix - 1].is_ascii() {
        prefix -= left[..prefix].chars().next_back().unwrap().len_utf8();
    }
    compare_spelling(&left[prefix..], &right[prefix..])
}

fn compare_spelling(left: &str, right: &str) -> Ordering {
    use Part::{Letter, Number};
    let (mut a, mut b) = (Key::new(left), Key::new(right));
    loop {
        let order = match (a.next(), b.next()) {
            (Some(Letter(x)), Some(Letter(y))) => x.cmp(&y),
            (Some(Number(x)), Some(Number(y))) => numbers(x, y),
            (Some(Letter(x)), Some(Number(_))) => x.cmp(&'0'),
            (Some(Number(_)), Some(Letter(y))) => '0'.cmp(&y),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return left.cmp(right),
        };
        if !order.is_eq() {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provinces_and_english_share_one_alphabet() {
        let mut names = [
            "上海",
            "云南",
            "内蒙古",
            "北京",
            "压缩本",
            "台湾",
            "吉林",
            "四川",
            "地理",
            "大型文本",
            "天津",
            "宁夏",
            "安徽",
            "山东",
            "山西",
            "广东",
            "广西",
            "待分派1",
            "待分派2",
            "待分类",
            "待整理",
            "新疆",
            "江苏",
            "江西",
            "河北",
            "河南",
            "河湖大典",
            "浙江",
            "海南",
            "湖北",
            "湖南",
            "澳门",
            "Apple",
            "Banana",
            "A",
            "Backups",
            "file",
            "Xray",
            "重庆",
            "长沙",
            "厦门",
            "北京2",
            "北京10",
        ];
        names.sort_unstable_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "A",
                "安徽",
                "澳门",
                "Apple",
                "Backups",
                "Banana",
                "北京",
                "北京2",
                "北京10",
                "长沙",
                "重庆",
                "待分类",
                "待分派1",
                "待分派2",
                "待整理",
                "大型文本",
                "地理",
                "file",
                "广东",
                "广西",
                "海南",
                "河北",
                "河湖大典",
                "河南",
                "湖北",
                "湖南",
                "江苏",
                "江西",
                "吉林",
                "内蒙古",
                "宁夏",
                "山东",
                "上海",
                "山西",
                "四川",
                "台湾",
                "天津",
                "厦门",
                "新疆",
                "Xray",
                "压缩本",
                "云南",
                "浙江",
            ]
        );
    }

    #[test]
    fn mixed_scripts_compare_whole_spellings_before_ties() {
        for (a, b) in [
            ("a安徽", "aApple"),
            ("Ａ档案", "az"),
            ("重庆", "重庆2"),
            ("长春", "Chart"),
            ("北京2", "beijing10"),
            ("BÉ", "🗂"),
            ("北Jing02", "北京10"),
            ("先2", "西安10"),
            ("市2", "shi10"),
            ("安10", "按20"),
            ("图99999999999999999999999", "tu100000000000000000000000"),
            ("foo12.txt", "foo123.txt"),
            ("foo12北", "foo123"),
        ] {
            assert!(natural(a, b).is_lt(), "{a} vs {b}");
            assert!(natural(b, a).is_gt());
        }
        for (a, b) in [("西安", "先"), ("文件", "wenjian"), ("市", "试")] {
            assert_eq!(natural(a, b), a.cmp(b));
            assert_ne!(natural(a, b), Ordering::Equal);
        }
    }

    #[test]
    fn skipping_the_common_prefix_preserves_context_and_numeric_runs() {
        let tails = [
            "", "安", "安徽", "澳门", "B", "b", "Ba", "bA", "2", "12", "123", "2中", "01a", "000",
            "02", "庆", "量", "门", "春", "重", "重庆", "𠀀", "🗂",
        ];
        for head in [
            "",
            "a",
            "12",
            "00",
            "北京",
            "重庆",
            "县城重",
            "x长",
            "123厦",
            "地",
        ] {
            let keys = tails.map(|s| format!("{head}{s}"));
            for a in &keys {
                for b in &keys {
                    assert_eq!(natural(a, b), compare_spelling(a, b), "{a:?} vs {b:?}");
                }
            }
        }
    }

    #[test]
    fn mixed_sort_is_total_for_sql_pages_and_search_merges() {
        let mut keys = [
            "", "a", "A", "a!", "安", "aN", "按", "an", "AN", "安0", "安00", "an00", "安0001",
            "an2", "按10", "aN12", "an012", "an12b", "aN123", "aN123北", "阿", "昂", "ａ", "Α",
            "🗂", "Ω", "𠀀", "é", "重", "重量", "重庆", "重启", "a.a", "a0", "a00", "a1", "a1b",
            "a11", "a.1",
        ];
        keys.sort_by(|a, b| natural(a, b));
        for (i, a) in keys.iter().enumerate() {
            for (j, b) in keys.iter().enumerate() {
                assert_eq!(natural(a, b), i.cmp(&j), "{a:?} and {b:?}");
            }
        }
    }
}
