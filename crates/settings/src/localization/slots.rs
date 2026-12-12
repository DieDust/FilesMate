// Keep the hash identical on the build host and target. The key itself is
// always compared, including for strings supplied by a caller at runtime.
pub fn first(key: &str, capacity: usize) -> usize {
    let hash = key.bytes().fold(2166136261u32, |h, b| (h ^ u32::from(b)).wrapping_mul(16777619));
    hash as usize & (capacity - 1)
}
