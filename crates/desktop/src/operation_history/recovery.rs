//! Read-only recovery evidence. This surface never resumes or replays an intent.
use super::*;

impl HistoryPanel {
    pub(super) fn recovery_info(&self,scope:usize,view:&HistorySnapshot,limit:usize,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement {
        let mut content=div().w_full().min_w_0().flex().flex_col().gap(px(t.gap*0.5));
        if view.redo.last().is_some_and(|tx|matches!(tx.command,FileCommand::Transfer(OperationKind::Move)))
            &&!view.can_redo&&!view.outcome_unknown&&!self.busy {
            content=content.child(div().text_color(rgb(t.danger)).child("这条移动记录无法证明可安全重做，已禁用重做；请先核对原件。"));
        }
        if view.outcome_unknown||view.shell_recovery.iter().any(|r|r.frozen) {
            content=content.child(div().text_color(rgb(t.danger)).child("恢复已冻结 · 不会自动重放"))
                .child(div().text_color(rgb(t.muted)).child("完成状态或持久回执尚未确认。请先核对文件位置与日志，再选择处理方式。"));
        }
        let records=view.shell_recovery.iter().rev().filter(|r|r.frozen||r.latest_for_identity).take(limit.min(4));
        for (index,record) in records.enumerate() {
            let mut row=div().w_full().min_w_0().p(px(t.gap)).rounded(px(crate::ui_style::Metrics::new(t).card_radius)).border_1().border_color(rgb(t.border))
                .flex().flex_col().gap(px(t.gap*0.5)).text_size(px(t.details_font_size))
                .child(format!("原位置：{}",record.source.path.to_string_lossy()));
            if record.intended!=record.source.path {row=row.child(format!("原目标：{}",record.intended.to_string_lossy()));}
            if let Some(file)=record.resolved.as_ref().filter(|file|file.id==record.source.id) {
                row=row.child(format!("观察到的位置：{}",file.path.to_string_lossy()))
                    .child(self.row_action(9_700_000+(scope*8+index)as u64,"定位观察到的文件",HistoryAction::Locate(file.clone()),true,t,cx));
            }else{
                row=row.child("尚未确认文件位置；请勿重复原操作。");
                if let Some((_,path))=&record.observed {row=row.child(format!("待核对的位置：{}",path.to_string_lossy()));}
            }
            content=content.child(row);
        }
        content.into_any_element()
    }
}
