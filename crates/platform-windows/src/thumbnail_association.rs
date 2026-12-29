//! Read-only, worker-thread association discovery. Resolves the merged Windows
//! association without creating the handler or opening the file.
use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use windows::{
    Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW},
    core::{PCWSTR, PWSTR, w},
};

const CAPACITY: usize = 512;
const TTL: Duration = Duration::from_secs(180);

#[derive(Default)]
struct Associations(VecDeque<(String, Instant, bool)>);

impl Associations {
    fn get(&self, suffix: &str, now: Instant) -> Option<bool> {
        self.0
            .iter()
            .rev()
            .find(|(name, at, _)| {
                now.saturating_duration_since(*at) < TTL && name.eq_ignore_ascii_case(suffix)
            })
            .map(|v| v.2)
    }
    fn insert(&mut self, suffix: &str, now: Instant, supported: bool) {
        if self.0.len() == CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back((suffix.to_owned(), now, supported));
    }
}

/// Called by the background thumbnail service before any file I/O.
pub fn has_thumbnail_provider(suffix: &str) -> bool {
    if suffix.is_empty()
        || suffix.len() > 32
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
    {
        return false;
    }
    static CACHE: OnceLock<Mutex<Associations>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let now = Instant::now();
    if let Some(answer) = cache.lock().unwrap().get(suffix, now) {
        return answer;
    }
    let wide: Vec<u16> = format!(".{suffix}").encode_utf16().chain([0]).collect();
    // IThumbnailProvider and the older IExtractImage (e.g. fonts).
    let supported = [
        w!("{E357FCCD-A995-4576-B01F-234630154E96}"),
        w!("{BB2E617C-0920-11D1-9A0B-00C04FC2D6C1}"),
    ]
    .into_iter()
    .any(|iid| {
        let mut clsid = [0u16; 64];
        let mut n = clsid.len() as u32;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_SHELLEXTENSION,
                PCWSTR(wide.as_ptr()),
                iid,
                Some(PWSTR(clsid.as_mut_ptr())),
                &mut n,
            )
        };
        result.0 == 0 && n > 1 && clsid[0] != 0
    });
    cache.lock().unwrap().insert(suffix, now, supported);
    supported
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_misses_and_hits_expire_and_unknown_types_stay_bounded() {
        let mut associations = Associations::default();
        let t = Instant::now();
        for i in 0..=CAPACITY {
            associations.insert(&format!("x{i}"), t, i % 2 == 0);
        }
        assert_eq!(associations.get("x0", t), None);
        assert_eq!(associations.get("X2", t), Some(true));
        assert_eq!(associations.get("x1", t), Some(false));
        assert_eq!(associations.get("x1", t + TTL), None);
        assert_eq!(associations.get("x2", t + TTL), None);
        for ext in [
            "",
            "not.a.suffix",
            "*",
            "../x",
            "x\\y",
            "x\0y",
            "fmunknown461",
        ] {
            assert!(!has_thumbnail_provider(ext));
        }
    }
}
