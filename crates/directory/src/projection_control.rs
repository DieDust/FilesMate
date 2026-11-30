//! Scoped cooperative interruption of a disposable visible transaction only.
use fm_contracts::Cancel;
use rusqlite::Connection;
use std::sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}};
#[derive(Clone)]
pub(crate) struct Control {pub epoch:Arc<AtomicU64>,pub expected:u64,pub cancel:Option<Cancel>,pub page:Option<Arc<AtomicBool>>}
pub(crate) struct Guard<'a>(&'a Connection);
impl<'a> Guard<'a> {
    pub fn install(db:&'a Connection,control:Option<Control>,yielded:Arc<AtomicBool>)->rusqlite::Result<Option<Self>> {
        let Some(control)=control else{return Ok(None)};
        // A pre-cancelled terminal still needs its final View. Only observe a
        // new cancellation edge, never repeatedly interrupt the cancelled view.
        let observe_cancel=control.cancel.as_ref().is_some_and(|c|!c.is_cancelled());
        db.progress_handler(10_000,Some(move|| {
            let wanted=control.page.as_ref().is_some_and(|flag|flag.load(Ordering::Acquire))
                || control.epoch.load(Ordering::Acquire)!=control.expected
                || (observe_cancel && control.cancel.as_ref().is_some_and(Cancel::is_cancelled));
            wanted && !yielded.swap(true,Ordering::AcqRel)
        }))?;
        Ok(Some(Self(db)))
    }
}
impl Drop for Guard<'_> {fn drop(&mut self){let _=self.0.progress_handler(0,None::<fn()->bool>);}}
