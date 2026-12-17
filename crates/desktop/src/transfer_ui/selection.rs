//! The displayed rows and drag icon are incomplete projections. Only the
//! originating actor, collection or space analysis owns the selection.
use super::*;
use crate::host_collection::bridge::DropClaim;
use fm_contracts::{DIRECTORY_OPERATION_LIMIT, Ticket};
use fm_settings::localization::{self, tr};

#[derive(Clone)]
pub(super) struct Source {
    origin: FileDragSource,
    count: usize,
    claim: DropClaim,
    local: Option<Stamp>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    ticket: Ticket,
    revision: u64,
    query: u64,
    selection: u64,
    count: usize,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Error {
    Pending,
    Stale,
    Limit,
    Read,
    Busy,
}
impl Error {
    pub(super) fn message(self) -> String {
        match self {
            Self::Pending => tr("operation.selection_pending").into(),
            Self::Stale => tr("transfer.selection.changed").into(),
            Self::Limit => localization::format(
                "transfer.selection.limit",
                &[("limit", DIRECTORY_OPERATION_LIMIT.to_string())],
            ),
            Self::Read => tr("transfer.selection.unreadable").into(),
            Self::Busy => tr("transfer.selection.busy").into(),
        }
    }
}
type Paths = Result<Vec<PathBuf>, Error>;
pub(super) type Selection = Result<Option<Source>, Error>;

impl Stamp {
    fn read(browser: &Browser) -> Result<Option<Self>, Error> {
        let Some(tab) = browser.tabs.get(browser.active) else {
            return Ok(None);
        };
        if !matches!(tab.kind, TabKind::Directory | TabKind::Search) {
            return Ok(None);
        }
        if browser.selection_intent_pending() {
            return Err(Error::Pending);
        }
        let Some(view) = tab.view.as_ref() else {
            return Ok(None);
        };
        if view.selected == 0 {
            return Ok(None);
        }
        if !browser.directory_projection_current() {
            return Err(Error::Pending);
        }
        Ok(Some(Self {
            ticket: view.ticket,
            revision: view.revision,
            query: view.query_generation,
            selection: view.selection_revision,
            count: view.selected,
        }))
    }
}
fn verified_paths(files: Vec<LocatedFile>, count: usize, claim: &DropClaim) -> Paths {
    if count == 0 || files.len() != count || !claim.valid() {
        return Err(Error::Stale);
    }
    if count > DIRECTORY_OPERATION_LIMIT {
        return Err(Error::Limit);
    }
    let mut seen = std::collections::HashSet::with_capacity(count);
    for file in &files {
        if !claim.valid() || !seen.insert(file.path.as_path()) {
            return Err(Error::Stale);
        }
        fm_platform_windows::verify(file).map_err(|_| Error::Read)?;
    }
    Ok(files.into_iter().map(|file| file.path).collect())
}
impl Source {
    pub(super) fn drag(drag: &FileDrag) -> Self {
        Self {
            origin: drag.source.clone(),
            count: drag.count,
            claim: drag.claim.clone(),
            local: None,
        }
    }
    fn current(&self, cx: &App) -> bool {
        self.claim.valid()
            && match &self.origin {
                FileDragSource::Collection(reference) => reference.current(cx),
                FileDragSource::Space(source) => source.current(),
                FileDragSource::Directory { .. } => true,
            }
    }
    pub(super) fn capture(&self, cx: &App) -> Result<Task<Paths>, Error> {
        if self.count > DIRECTORY_OPERATION_LIMIT {
            return Err(Error::Limit);
        }
        if self.count == 0 || !self.current(cx) || !self.claim.take() {
            return Err(Error::Stale);
        }
        let count = self.count;
        let claim = self.claim.clone();
        // Only Send data crosses the executor boundary. No UI row is
        // consulted even if a drag originated in a different window.
        let directory = match &self.origin {
            FileDragSource::Directory {
                client,
                ticket,
                revision,
                selection_revision,
                one,
            } => Some((
                client.clone(),
                *ticket,
                *revision,
                *selection_revision,
                *one,
            )),
            _ => None,
        };
        let analysis = if let FileDragSource::Space(s) = &self.origin {
            Some(s.clone())
        } else {
            None
        };
        let references = if let FileDragSource::Collection(r) = &self.origin {
            Some(r.files().to_vec())
        } else {
            None
        };
        Ok(cx.background_executor().spawn(async move {
            if !claim.valid() {
                return Err(Error::Stale);
            }
            let files = if let Some((client, ticket, revision, selection, one)) = directory {
                crate::host_collection::bridge::capture_directory(
                    client,
                    ticket,
                    revision,
                    selection,
                    one,
                    crate::next(),
                )
                .map_err(|_| Error::Stale)?
            } else if let Some(analysis) = analysis {
                analysis.capture().map_err(|_| Error::Stale)?
            } else {
                references.ok_or(Error::Stale)?
            };
            verified_paths(files, count, &claim)
        }))
    }
    pub(super) fn finish(&self, browser: Option<&Browser>, result: Paths, cx: &App) -> Paths {
        if !self.current(cx) {
            return Err(Error::Stale);
        }
        if let Some(stamp) = self.local
            && Stamp::read(browser.ok_or(Error::Stale)?)? != Some(stamp)
        {
            return Err(Error::Stale);
        }
        result
    }
}
impl Browser {
    /// A menu captures this lightweight identity while opening. Resolution
    /// runs once and only after the user actually chooses the send command.
    pub(super) fn transfer_source(&self, cx: &App) -> Selection {
        let Some(stamp) = Stamp::read(self)? else {
            return Ok(None);
        };
        if stamp.count > DIRECTORY_OPERATION_LIMIT {
            return Err(Error::Limit);
        }
        Ok(Some(Source {
            origin: FileDragSource::Directory {
                client: self.directory_capture_port(stamp.ticket, cx),
                ticket: stamp.ticket,
                revision: stamp.revision,
                selection_revision: stamp.selection,
                one: None,
            },
            count: stamp.count,
            claim: self.directory_source_claim(),
            local: Some(stamp),
        }))
    }

    pub(super) fn prepare_transfer(
        &mut self,
        source: Selection,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Browser, Vec<PathBuf>, &mut Context<Browser>) + 'static,
    ) {
        if self.transfer_ui.preparing_selection {
            self.transfer_selection_error(Error::Busy, cx);
            return;
        }
        let source = match source {
            Err(error) => {
                self.transfer_selection_error(error, cx);
                return;
            }
            Ok(None) => {
                done(self, Vec::new(), cx);
                return;
            }
            Ok(Some(source)) => source,
        };
        let capture = match source.capture(cx) {
            Ok(capture) => capture,
            Err(error) => {
                self.transfer_selection_error(error, cx);
                return;
            }
        };
        self.transfer_ui.preparing_selection = true;
        cx.spawn(async move |this, cx| {
            let result = capture.await;
            let _ = this.update(cx, |browser, cx| {
                browser.transfer_ui.preparing_selection = false;
                match source.finish(Some(browser), result, cx) {
                    Ok(paths) => done(browser, paths, cx),
                    Err(error) => browser.transfer_selection_error(error, cx),
                }
            });
        })
        .detach();
    }
    fn transfer_selection_error(&mut self, error: Error, cx: &mut Context<Self>) {
        let message = error.message();
        self.operation_notice(message.clone(), cx);
        self.record_transfer_notice(message, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn transfer_capture_rejects_partial_duplicate_replaced_and_cancelled_sources() {
        // Existing, read-only test executable so no user files are touched.
        let exe = std::env::current_exe().unwrap();
        let located = fm_platform_windows::locate(&exe).unwrap();
        let claim = DropClaim::default();
        assert_eq!(
            verified_paths(vec![located.clone()], 1, &claim),
            Ok(vec![exe])
        );
        assert_eq!(
            verified_paths(vec![located.clone(); 128], 1024, &claim),
            Err(Error::Stale)
        );
        assert_eq!(
            verified_paths(vec![located.clone(); 2], 2, &claim),
            Err(Error::Stale)
        );
        assert_eq!(
            verified_paths(
                vec![located.clone(); DIRECTORY_OPERATION_LIMIT + 1],
                DIRECTORY_OPERATION_LIMIT + 1,
                &claim
            ),
            Err(Error::Limit)
        );
        let mut replaced = located.clone();
        replaced.id.object ^= 1;
        assert_eq!(verified_paths(vec![replaced], 1, &claim), Err(Error::Read));
        let cancel = fm_contracts::Cancel::default();
        let cancelled = DropClaim::bound(Default::default(), cancel.clone());
        cancel.cancel();
        assert_eq!(
            verified_paths(vec![located], 1, &cancelled),
            Err(Error::Stale)
        );
    }
}
