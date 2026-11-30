//! Presence of a direct filesystem entry, independent of thumbnail suitability.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FolderOccupancy {
    #[default]
    Unknown,
    Empty,
    Nonempty,
}
#[derive(Default)]
pub(super) struct Observation {
    state: FolderOccupancy,
    incomplete: bool,
}
impl Observation {
    pub(super) fn state(&self) -> FolderOccupancy {
        self.state
    }
    pub(super) fn entry(&mut self) {
        self.state = FolderOccupancy::Nonempty;
    }
    pub(super) fn entry_error(&mut self) {
        self.incomplete = true;
    }
    pub(super) fn eof(&mut self) {
        if self.state == FolderOccupancy::Unknown && !self.incomplete {
            self.state = FolderOccupancy::Empty;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clean_eof_proves_empty() {
        let mut pending = Observation::default();
        assert_eq!(pending.state(), FolderOccupancy::Unknown);
        pending.eof();
        assert_eq!(pending.state(), FolderOccupancy::Empty);
        let mut failed = Observation::default();
        failed.entry_error();
        failed.eof();
        assert_eq!(failed.state(), FolderOccupancy::Unknown);
    }

    #[test]
    fn seeing_an_entry_alone_proves_nonempty() {
        let mut observation = Observation::default();
        observation.entry_error();
        observation.entry();
        assert_eq!(observation.state(), FolderOccupancy::Nonempty);
        observation.eof();
        assert_eq!(observation.state(), FolderOccupancy::Nonempty);
    }
}
