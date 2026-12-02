//! Recycle-specific column semantics, with no I/O or restore policy.
pub(super) const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
pub(super) fn deleted_unix_ms(value: Option<u64>) -> Option<u64> {
    let ms = value?.checked_sub(FILETIME_UNIX_EPOCH)? / 10_000;
    (ms <= 253_402_300_799_999).then_some(ms)
}
