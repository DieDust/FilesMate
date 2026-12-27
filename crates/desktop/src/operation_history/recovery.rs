//! Read-only recovery evidence. This surface never resumes or replays an intent.
use super::*;
use fm_settings::localization::{format, tr};

impl HistoryPanel {
    pub(super) fn recovery_info(&self,scope:usize,view:&HistorySnapshot,limit:usize,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement {
        let mut content=div().w_full().min_w_0().flex().flex_col().gap(px(t.gap*0.5));
        if view.redo.last().is_some_and(|tx|matches!(tx.command,FileCommand::Transfer(OperationKind::Move)))
            &&!view.can_redo&&!view.outcome_unknown&&!self.busy {
            content=content.child(div().text_color(rgb(t.danger)).child(tr("history.recovery.unsafe_move")));
        }
        if view.outcome_unknown||view.shell_recovery.iter().any(|r|r.frozen) {
            content=content.child(div().text_color(rgb(t.danger)).child(tr("history.recovery.frozen")))
                .child(div().text_color(rgb(t.muted)).child(tr("history.recovery.uncertain")));
        }
        let records=view.shell_recovery.iter().rev().filter(|r|r.frozen || (r.latest_for_identity && (view.outcome_unknown || !r.verified_recycle_refusal()))).take(limit.min(4));
        for (index,record) in records.enumerate() {
            let mut row=div().w_full().min_w_0().p(px(t.gap)).rounded(px(crate::ui_style::Metrics::new(t).card_radius)).border_1().border_color(rgb(t.border))
                .flex().flex_col().gap(px(t.gap*0.5)).text_size(px(t.details_font_size))
                .child(format("history.recovery.source", &[("path", record.source.path.to_string_lossy().into_owned())]));
            if record.intended!=record.source.path {row=row.child(format("history.recovery.target", &[("path", record.intended.to_string_lossy().into_owned())]));}
            if let Some(file)=record.resolved.as_ref().filter(|file|file.id==record.source.id) {
                row=row.child(format("history.recovery.found", &[("path", file.path.to_string_lossy().into_owned())]))
                    .child(self.row_action(9_700_000+(scope*8+index)as u64,tr("history.recovery.locate"),HistoryAction::Locate(file.clone()),true,t,cx));
            }else{
                row=row.child(tr("history.recovery.unconfirmed"));
                if let Some((_,path))=&record.observed {row=row.child(format("history.recovery.pending", &[("path", path.to_string_lossy().into_owned())]));}
            }
            content=content.child(row);
        }
        content.into_any_element()
    }
}
