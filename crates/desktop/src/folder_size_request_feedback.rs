use fm_application::folder_sizes::Binding;
// A content epoch is not a user navigation identity. A click still names its
// exact row/Entry; native submission verifies that identity before reading.
pub(super) fn cell_binding(rendered:Binding,current:Option<Binding>,projection_current:bool)->Option<Binding> {
    current.filter(|now|projection_current && now.ticket==rendered.ticket && now.revision>=rendered.revision)
}
// Pure feedback policy; no stale click may target a replacement row.
pub(super) fn cell_rejection(binding_current:bool,row_current:bool)->Option<&'static str> {
    if !binding_current {Some(fm_settings::localization::tr("目录列表已更新，本次未开始统计，请在当前列表重新点击。"))}
    else if !row_current {Some(fm_settings::localization::tr("文件夹状态已更新，本次未开始统计，请重新选择后重试。"))}
    else {None}
}
pub(super) fn automatic_status<'a>(binding_ready:bool,view_settled:bool,previous:Option<&'a str>)->&'a str {
    if !binding_ready {fm_settings::localization::tr("等待目录就绪，尚未开始统计")}
    else if !view_settled {fm_settings::localization::tr("等待目录列表读取完成，尚未开始统计")}
    else {previous.unwrap_or(fm_settings::localization::tr("等待统计排队"))}
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn stale_binding_never_admits_even_with_matching_row(){assert!(cell_rejection(false,true).is_some());assert!(cell_rejection(false,false).is_some());}
 #[test] fn replaced_or_unavailable_row_does_not_admit(){assert!(cell_rejection(true,false).is_some());}
 #[test] fn only_exact_current_row_admits(){assert_eq!(cell_rejection(true,true),None);}
 #[test] fn waiting_view_overrides_old_scanning_status(){assert_eq!(automatic_status(true,false,Some("正在统计")),"等待目录列表读取完成，尚未开始统计");}
 #[test] fn missing_binding_overrides_old_complete(){assert_eq!(automatic_status(false,true,Some("已完成")),"等待目录就绪，尚未开始统计");}
 #[test] fn settled_status_retained_and_new_root_waits(){assert_eq!(automatic_status(true,true,Some("已提交 2 个")),"已提交 2 个");assert_eq!(automatic_status(true,true,None),"等待统计排队");}
}

#[cfg(test)] mod epoch_click_tests {
 use super::*;
 fn binding()->Binding {Binding{ticket:fm_contracts::Ticket{session:7,lane:fm_contracts::Lane::Directory,generation:3},revision:10}}
 #[test] fn sibling_content_epoch_can_advance_without_retargeting_click(){let b=binding();let now=Binding{revision:999,..b};assert_eq!(cell_binding(b,Some(now),true),Some(now));}
 #[test] fn stale_projection_missing_binding_and_regressed_epoch_reject(){let b=binding();assert_eq!(cell_binding(b,Some(b),false),None);assert_eq!(cell_binding(b,None,true),None);assert_eq!(cell_binding(b,Some(Binding{revision:9,..b}),true),None);}
 #[test] fn navigation_or_session_change_never_admits(){let b=binding();let mut now=b;now.ticket.generation+=1;assert_eq!(cell_binding(b,Some(now),true),None);now=b;now.ticket.session+=1;assert_eq!(cell_binding(b,Some(now),true),None);}
 #[test] fn advanced_epoch_still_requires_exact_available_row(){let b=binding();let now=Binding{revision:11,..b};assert!(cell_binding(b,Some(now),true).is_some());assert!(cell_rejection(true,false).is_some());}
}
