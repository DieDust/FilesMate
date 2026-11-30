//! Shared mutation admission and durable history boundary for Shell menu execution.
use super::*;
use fm_operations::coordinator::{Coordinator, history::HistorySnapshot};
pub struct Prepared {
    pub coordinator: Arc<std::sync::Mutex<Coordinator>>,
    pub snapshot: HistorySnapshot,
    pub error: Option<String>,
    read_pause: PauseGuard,
}
impl Runtime {
    pub fn reserve_external(&mut self, id: u64, files: Vec<LocatedFile>, roots: Vec<PathBuf>) -> Result<(), String> {
        if self.is_shutting_down() {return Err("Application shutdown has stopped new Shell operations".into());}
        if self.operation.is_some() { return Err("A shared operation is already active".into()); }
        let scope = self.operation_scope(roots.clone());
        let read_scope = if matches!(scope, fm_operations::coordinator::ExecutionScope::UserCaptured) { files.iter().map(|f| f.path.clone()).collect() } else { roots };
        let coordinator = self.coordinator.clone();
        let tx = self.tx.clone();
        let cancel=Cancel::default();
        self.operation = Some(cancel.clone());
        let spawned = thread::Builder::new().name("fm-shell-history-admit".into()).spawn(move || {
            let result = (|| {
                let read_pause=file_reads().pause(&read_scope,&cancel)?;
                let coordinator = match coordinator {
                    Some(c) => c,
                    None => {
                        let journal = owned_history_directory().join(format!("process-{}-shell-{}.jsonl",std::process::id(),id));
                        Arc::new(std::sync::Mutex::new(Coordinator::new_for_scope(scope, &journal).map_err(|e|e.to_string())?))
                    }
                };
                let (snapshot,error) = {
                    let mut c=coordinator.lock().map_err(|_|"History lock failed")?;
                    let error=c.prepare_external(id,&files).err().map(|e|e.to_string());
                    (c.history_snapshot(),error)
                };
                Ok(Prepared{coordinator,snapshot,error,read_pause})
            })();
            let _=tx.send(Event::ExternalPrepared{id,result});
        });
        if let Err(e)=spawned {self.operation=None;return Err(e.to_string());}
        Ok(())
    }
    pub fn accept_external(&mut self, prepared: Prepared) -> (HistorySnapshot,Option<String>) {
        self.coordinator=Some(prepared.coordinator);
        self.external_read_pause=Some(prepared.read_pause);
        (prepared.snapshot,prepared.error)
    }
    pub fn finish_external(&mut self, id:u64, invoked:bool, unknown:bool) -> Result<(),String> {
        if self.operation.is_none() {return Err("External operation reservation missing".into());}
        let coordinator=self.coordinator.clone().ok_or("External history coordinator missing")?;
        let tx=self.tx.clone();
        thread::Builder::new().name("fm-shell-history-finish".into()).spawn(move || {
            let result=coordinator.lock().map_err(|_|"History lock failed".to_owned())
                .and_then(|mut c|c.finish_external(id,invoked,unknown).map_err(|e|e.to_string()));
            let _=tx.send(Event::ExternalFinished{id,result});
        }).map_err(|e|e.to_string())?;
        Ok(())
    }
}
