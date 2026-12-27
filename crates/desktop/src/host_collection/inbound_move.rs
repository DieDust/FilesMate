//! Native incoming MOVE joins the existing shared operation/history owner.
use crate::*;

pub(crate) struct PendingMove {
    intent: OperationIntent,
    completion: gpui::ExternalMoveCompletion,
}

impl Browser {
    pub(super) fn receive_native_move(&mut self,paths:&ExternalPaths,target:LocatedFile,
        origin:CommandOrigin,row:Option<RowId>,cx:&mut Context<Self>) {
        let Some(transfer)=paths.move_transfer() else{return;};
        let Some(completion)=transfer.claim() else{return;};
        self.sync_collection(cx);
        if self.session_closing.is_some() || self.collection_busy(cx) || self.pending_operations.len()>=4 {return;}
        let sources=transfer.sources().iter().map(|s|LocatedFile {path:s.path.clone(),
            id:FileId{volume:s.volume,object:s.object}}).collect::<Vec<_>>();
        let request=next();let epoch=self.collection.epoch;let session=self.tabs[self.active].session.id;
        let folder_selection = self.capture_folder_drop(request, row, &target);
        self.collection.pending=Some(request);self.collection.drop_pending=true;
        self.watch_drop_preflight(request, cx);
        let task=cx.background_executor().spawn(async move {
            fm_application::inbound_move::capture(request,origin,sources,&target)
        });
        cx.spawn(async move|owner,cx| {
            let result=task.await;
            let _=owner.update(cx,|s,cx| {
                if s.collection.pending!=Some(request)||!s.collection.drop_pending{return;}
                s.collection.pending=None;s.collection.drop_pending=false;s.sync_collection(cx);
                if completion.cancel_requested()||s.session_closing.is_some()||s.collection.epoch!=epoch
                    ||s.collection_busy(cx)||s.tabs[s.active].session.id!=session{return;}
                match result {
                    Ok(intent) => {
                        if s.operations.update(cx, |hub, cx| hub.request_native_move(intent, completion, cx))
                            && folder_selection.is_some()
                        {
                            s.pending_folder_drop = folder_selection;
                        }
                    },
                    Err(error)=>s.operation_error(operation_feedback_model::cross_move_message(&error).unwrap_or(&error).to_owned(),cx),
                }
                cx.notify();
            });
        }).detach();cx.notify();
    }
}

impl OperationHub {
    fn request_native_move(&mut self, intent: OperationIntent, completion: gpui::ExternalMoveCompletion,
        cx: &mut Context<Self>) -> bool {
        if completion.cancel_requested() || !self.admit_file_request(intent.clone().into(), None, cx) {
            return false;
        }
        // The runtime reply is processed on this UI thread after this insertion.
        self.inbound_moves.insert(intent.id, PendingMove { intent, completion });
        true
    }
    pub(crate) fn finish_native_move(&mut self,report:&FileReport,history:&fm_operations::coordinator::history::HistorySnapshot) {
        if let Some(pending)=self.inbound_moves.remove(&report.operation) {
            let success=!pending.completion.cancel_requested()&&fm_application::inbound_move::confirmed(&pending.intent,report,history);
            record(serde_json::json!({"event":"incoming_move_coordinator_terminal","operation":report.operation,"confirmed":success,"source_acknowledgement_pending":true,"source_cleanup_requested":false}));
            let transfer=pending.completion.finish(success);
            // Cancellation can win while publishing the completion. Observe the
            // actual one-shot result, never the earlier proposed boolean.
            let published=transfer.result()==Some(true);
            self.inbound_receipts.insert(report.operation,(transfer,published));
        }
    }
    pub(crate) fn poll_native_move_cancel(&mut self,cx:&mut Context<Self>) {
        if self.inbound_moves.values().any(|p|p.completion.cancel_requested()) {self.runtime.cancel_operation();}
        let ready=self.inbound_receipts.iter().filter_map(|(id,(t,_))|t.acknowledgement().map(|ack|(*id,ack))).collect::<Vec<_>>();
        for (id,ack) in ready {
            let (_,moved)=self.inbound_receipts.remove(&id).expect("pending source receipt");
            record(serde_json::json!({"event":"incoming_move_terminal","operation":id,"confirmed":moved&&ack,"source_receipt_accepted":ack,"source_cleanup_requested":false}));
            if moved&&!ack {
                self.message=fm_settings::localization::tr("文件已移动并保留撤销记录，但来源程序未确认系统回执；请核验两端").into();
                self.terminal_message=None;self.revision=self.revision.wrapping_add(1);cx.notify();
            }
        }
    }
}
