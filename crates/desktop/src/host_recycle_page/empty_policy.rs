//! complete means an eligible terminal list (Complete or Partial), not a claim of full coverage.
//! Read-only explanation gates. Never creates an EmptyConfirmation or calls Shell.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Gate {
    pub active: bool, pub route: bool, pub current: bool, pub running: bool,
    pub empty: bool, pub complete: bool, pub dirty: bool, pub busy: bool,
    pub dragging: bool, pub allowed: bool,
}
pub(super) fn blocked(g: Gate) -> Option<&'static str> {
    if !g.active {Some("回收站页面已变化，请重新打开后再试。")}
    else if !g.route {Some("清空回收站服务尚未准备好，请重新打开软件后重试。")}
    else if !g.current {Some("回收站列表已变化，请刷新后重新确认。")}
    else if g.running || g.busy {Some("正在处理其他操作，请等待完成后再清空回收站。")}
    else if !g.complete {Some("回收站列表尚未完整读取，请刷新并检查错误后重试。")}
    else if g.dirty {Some("回收站内容已变化，请先刷新，再确认清空。")}
    else if g.empty {Some("回收站当前为空，无需清空。")}
    else if g.dragging {Some("请先结束拖放，再清空回收站。")}
    else if !g.allowed {Some("当前操作会话不允许清空回收站，请先处理待确认的操作。")}
    else {None}
}
#[cfg(test)] mod tests {
    use super::*;
    fn ready()->Gate{Gate{active:true,route:true,current:true,complete:true,allowed:true,..Gate::default()}}
    #[test] fn readiness_explanation_never_loosens_execution_gate(){assert!(blocked(ready()).is_none());for i in 0..10{let mut g=ready();match i{0=>g.active=false,1=>g.route=false,2=>g.current=false,3=>g.running=true,4=>g.empty=true,5=>g.complete=false,6=>g.dirty=true,7=>g.busy=true,8=>g.dragging=true,_=>g.allowed=false};assert!(!blocked(g).unwrap().is_empty());}}
    #[test] fn busy_and_stale_are_not_misreported_as_empty(){let mut g=ready();g.empty=true;g.running=true;assert!(blocked(g).unwrap().contains("等待"));g.current=false;assert!(blocked(g).unwrap().contains("刷新"));}
    #[test] fn confirmation_must_recheck_changed_state(){let g=ready();assert!(blocked(g).is_none());let changed=Gate{dirty:true,..g};assert!(blocked(changed).is_some());assert!(blocked(Gate{allowed:false,..g}).is_some());}
}
