//! Bounded, copied helper metadata; never a file-operation receipt.
use std::collections::BTreeMap;

pub(super) const MAX_FORMATS: usize = 12;
pub(super) const MAX_SINGLE_BYTES: usize = 512 * 1024;
pub(super) const MAX_TOTAL_BYTES: usize = 1024 * 1024;

pub(super) fn eligible(format: u16, protected: &[u16], aspect: u32,
    index: i32, tymed: u32, target_device: bool) -> bool {
    format >= 0xc000 && !protected.contains(&format) && aspect == 1
        && index == -1 && tymed == 1 && !target_device
}

#[derive(Default)]
pub(super) struct Store {
    entries: BTreeMap<u16, Vec<u8>>,
    media: BTreeMap<u16,u32>,
    bytes: usize,
}
impl Store {
    pub(super) fn get(&self, format: u16) -> Option<&[u8]> {
        self.entries.get(&format).map(Vec::as_slice)
    }
    pub(super) fn medium(&self, format:u16)->Option<u32>{self.media.get(&format).copied()}
    pub(super) fn put_stream(&mut self,format:u16,bytes:Vec<u8>)->Result<(),()>{self.put(format,bytes)?;self.media.insert(format,4);Ok(())}
    pub(super) fn formats(&self) -> impl Iterator<Item = u16> + '_ {
        self.entries.keys().copied()
    }
    pub(super) fn admits(&self, format: u16, bytes: usize) -> bool {
        if bytes == 0 || bytes > MAX_SINGLE_BYTES { return false; }
        if !self.entries.contains_key(&format) && self.entries.len() >= MAX_FORMATS { return false; }
        let previous = self.entries.get(&format).map_or(0, Vec::len);
        self.bytes.checked_sub(previous).and_then(|n| n.checked_add(bytes))
            .is_some_and(|total| total <= MAX_TOTAL_BYTES)
    }
    pub(super) fn put(&mut self, format: u16, bytes: Vec<u8>) -> Result<(), ()> {
        if !self.admits(format, bytes.len()) { return Err(()); }
        let old = self.entries.insert(format, bytes);
        self.media.insert(format,1);
        self.bytes -= old.as_ref().map_or(0, Vec::len);
        self.bytes += self.entries[&format].len();
        Ok(())
    }
    pub(super) fn clear(&mut self) { self.entries.clear(); self.media.clear(); self.bytes = 0; }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_never_admits_primary_formats_or_effect_receipts() {
        let protected = [15, 0xc001, 0xc002, 0xc003, 0xc004];
        for f in protected { assert!(!eligible(f, &protected, 1, -1, 1, false)); }
        for f in [0, 14, 15, 0xbfff] { assert!(!eligible(f, &[], 1, -1, 1, false)); }
        assert!(eligible(0xc005, &protected, 1, -1, 1, false));
        assert!(!eligible(0xc005, &protected, 2, -1, 1, false));
        assert!(!eligible(0xc005, &protected, 1, 0, 1, false));
        assert!(!eligible(0xc005, &protected, 1, -1, 3, false));
        assert!(!eligible(0xc005, &protected, 1, -1, 1, true));
    }
    #[test]
    fn replacement_and_rejection_preserve_exact_budget_and_existing_bytes() {
        let mut store = Store::default();
        store.put(0xc010, vec![1; MAX_SINGLE_BYTES]).unwrap();
        store.put(0xc011, vec![2; MAX_SINGLE_BYTES]).unwrap();
        assert!(store.put(0xc012, vec![3]).is_err());
        assert_eq!(store.bytes, MAX_TOTAL_BYTES);
        assert_eq!(store.get(0xc010).unwrap()[0], 1);
        store.put(0xc010, vec![4]).unwrap();
        assert_eq!(store.bytes, MAX_SINGLE_BYTES + 1);
        assert!(store.put(0xc010, vec![5; MAX_SINGLE_BYTES + 1]).is_err());
        assert_eq!(store.get(0xc010), Some(&[4][..]));
    }
    #[test]
    fn count_limit_and_copy_out_do_not_alias_or_lose_prior_entries() {
        let mut store = Store::default();
        for f in 0..MAX_FORMATS { store.put(0xc100 + f as u16, vec![f as u8]).unwrap(); }
        assert!(store.put(0xc200, vec![9]).is_err());
        let mut returned = store.get(0xc100).unwrap().to_vec(); returned[0] = 99;
        assert_eq!(store.get(0xc100), Some(&[0][..]));
        assert_eq!(store.formats().count(), MAX_FORMATS);
        store.clear(); assert_eq!(store.bytes, 0); assert_eq!(store.formats().count(), 0);
    }
}
