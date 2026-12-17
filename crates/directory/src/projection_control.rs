//! Scoped cooperative interruption of a disposable visible transaction only.
use fm_contracts::Cancel;
use rusqlite::Connection;
use std::sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}};
#[derive(Clone)]
pub(crate) struct Control {pub epoch:Arc<AtomicU64>,pub expected:u64,pub cancel:Option<Cancel>,pub page:Option<Arc<AtomicBool>>}
#[derive(Clone)]
struct Signal {
    control: Control,
    observe_cancel: bool,
    yielded: Arc<AtomicBool>,
}
impl Signal {
    fn interrupt(&self) -> bool {
        let control = &self.control;
        let wanted = control.page.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire))
            || control.epoch.load(Ordering::Acquire) != control.expected
            || (self.observe_cancel && control.cancel.as_ref().is_some_and(Cancel::is_cancelled));
        wanted && !self.yielded.swap(true, Ordering::AcqRel)
    }
}

pub(crate) struct Guard<'a>(&'a Connection, Signal);
impl<'a> Guard<'a> {
    pub fn install(db:&'a Connection,control:Option<Control>,yielded:Arc<AtomicBool>)->rusqlite::Result<Option<Self>> {
        let Some(control)=control else{return Ok(None)};
        // A pre-cancelled terminal still needs its final View. Only observe a
        // new cancellation edge, never repeatedly interrupt the cancelled view.
        let observe_cancel=control.cancel.as_ref().is_some_and(|c|!c.is_cancelled());
        let signal = Signal { control, observe_cancel, yielded };
        let hook = signal.clone();
        db.progress_handler(10_000,Some(move || hook.interrupt()))?;
        Ok(Some(Self(db, signal)))
    }
    /// A series of short INSERTs can each stay below SQLite's progress period.
    pub fn checkpoint(&self) -> rusqlite::Result<()> {
        if self.1.interrupt() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT), None));
        }
        Ok(())
    }
}
impl Drop for Guard<'_> {fn drop(&mut self){let _=self.0.progress_handler(0,None::<fn()->bool>);}}
