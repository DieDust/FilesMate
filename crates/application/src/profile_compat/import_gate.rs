//! Single publication point for a never-before-used detached profile.
use std::{fs::{self, OpenOptions}, io::{self, Read, Write}, path::{Path, PathBuf}};

pub(super) const REPORT: &str = "migration-report.json";
const PENDING: &str = "wayfinding-ready.tmp";
const MAX_REPORT: u64 = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status { Missing, Interrupted, Ready }

fn valid_key(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn slot(parent: &Path, attempt: &str, review: &str) -> io::Result<PathBuf> {
    if !parent.is_absolute() || !valid_key(attempt) || !valid_key(review) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid owned migration attempt or receipt"));
    }
    Ok(parent.join(format!("wayfinding-{attempt}")))
}

fn report(attempt: &str, review: &str, ready: bool) -> String {
    format!(r#"{{"schemaVersion":1,"readyForNativeValidation":{ready},"kind":"wayfinding-only-v1","attempt":"{attempt}","reviewSha256":"{review}"}}"#)
}

fn write_new(path: &Path, value: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(value.as_bytes())?;
    file.sync_all()
}

pub(super) fn status(root: &Path, attempt: &str, review: &str) -> io::Result<Status> {
    let meta = match fs::symlink_metadata(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Status::Missing),
        other => other?,
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Attempt is not an owned directory"));
    }
    let marker = root.join(REPORT);
    let meta = match fs::symlink_metadata(&marker) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Status::Interrupted),
        other => other?,
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_REPORT {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid detached profile report"));
    }
    let file = fm_platform_windows::source_lease(&marker, false)?;
    let mut bytes = Vec::new();
    file.take(MAX_REPORT + 1).read_to_end(&mut bytes)?;
    if bytes == report(attempt, review, true).as_bytes() {
        Ok(Status::Ready)
    } else if bytes == report(attempt, review, false).as_bytes() {
        Ok(Status::Interrupted)
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidData, "Report is torn or belongs to a different review; retained"))
    }
}

pub(super) struct Gate { root: PathBuf, attempt: String, review: String }
impl Gate {
    /// Never resume writes to an existing slot: it may already have tagged files
    /// or, after an ambiguous success receipt, be in active use.
    pub(super) fn begin(parent: &Path, attempt: &str, review: &str) -> io::Result<Self> {
        let root = slot(parent, attempt, review)?;
        fs::create_dir(&root)?;
        write_new(&root.join(REPORT), &report(attempt, review, false))?;
        Ok(Self { root, attempt: attempt.to_owned(), review: review.to_owned() })
    }
    pub(super) fn root(&self) -> &Path { &self.root }
    /// Caller holds exclusive ownership and has validated both native stores.
    pub(super) fn commit(self) -> io::Result<PathBuf> {
        if !fs::symlink_metadata(self.root.join(REPORT))?.is_file()
            || status(&self.root, &self.attempt, &self.review)? != Status::Interrupted {
            return Err(io::Error::other("Detached attempt is not pending"));
        }
        let temp = self.root.join(PENDING);
        write_new(&temp, &report(&self.attempt, &self.review, true))?;
        fm_platform_windows::replace_owned_file(&temp, &self.root.join(REPORT))?;
        Ok(self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const R: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    fn parent() -> PathBuf {
        let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("fm-owned-gate-{}-{id}", std::process::id()));
        fs::create_dir(&p).unwrap();
        p
    }
    #[test]
    fn failure_keeps_original_pending_and_fresh_attempt_works() {
        let p = parent();
        fs::write(p.join("old"), b"keep me").unwrap();
        let root = slot(&p, A, R).unwrap();
        assert_eq!(status(&root, A, R).unwrap(), Status::Missing);
        let bad = Gate::begin(&p, A, R).unwrap();
        fs::write(root.join("private-tag"), b"already changed").unwrap();
        fs::create_dir(root.join(PENDING)).unwrap();
        assert!(bad.commit().is_err());
        assert_eq!(status(&root, A, R).unwrap(), Status::Interrupted);
        assert!(Gate::begin(&p, A, R).is_err());
        let next = Gate::begin(&p, B, R).unwrap().commit().unwrap();
        assert_eq!(status(&next, B, R).unwrap(), Status::Ready);
        assert!(Gate::begin(&p, B, R).is_err());
        assert!(status(&next, B, A).is_err());
        assert_eq!(fs::read(p.join("old")).unwrap(), b"keep me");
        fs::remove_dir_all(&p).unwrap();
    }
    #[test]
    fn missing_or_invalid_receipt_never_reads_as_ready() {
        let p = parent();
        let root = slot(&p, A, R).unwrap();
        fs::create_dir(&root).unwrap();
        assert_eq!(status(&root, A, R).unwrap(), Status::Interrupted);
        fs::write(root.join(REPORT), b"{\"readyForNativeValidation\":true}").unwrap();
        assert!(status(&root, A, R).is_err());
        assert!(slot(&p, "../x", R).is_err());
        fs::remove_dir_all(&p).unwrap();
    }
}
