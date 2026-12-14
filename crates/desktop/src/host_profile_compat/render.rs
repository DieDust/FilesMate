//! Migration presentation reads the admitted profile state; commands own all I/O.
use super::*;
use gpui::{prelude::*, *};

const PAGE_LEN: usize = 20;

fn summary_line(id: u64, title: &str, value: String, frame: &semantic::Frame,
    theme: &fm_contracts::ThemeSnapshot) -> AnyElement {
    let label = format!("{title}：{value}");
    semantic::element(div().w_full().min_w_0().whitespace_normal().flex().flex_col().gap(px(3.))
        .child(div().text_color(rgb(theme.muted)).child(title.to_owned()))
        .child(div().child(value)), id, 1, fm_platform_windows::accessibility::Role::Label,
        label, None, None, frame).into_any_element()
}

fn card(title: &str, body: Div, theme: &fm_contracts::ThemeSnapshot) -> Div {
    div().w_full().min_w_0().flex_none().p(px(theme.gap * 1.5)).rounded(px(ui_style::CornerRadii::new(theme).surface))
        .border_1().border_color(rgb(theme.border)).bg(ui_style::surface(theme, theme.panel))
        .flex().flex_col().gap(px(theme.gap))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.to_owned())).child(body)
}

fn tags_text(tags: &[compat::TagDefinition]) -> String {
    if tags.is_empty() { return fm_settings::localization::tr("无").into(); }
    tags.iter().map(|tag| fm_settings::localization::format("{}（颜色 #{:06X}，顺序 {}）", &[("0", (tag.name).to_string()), ("1:06X", format!("{:06X}", tag.color & 0xFFFFFF)), ("2", (tag.position.saturating_add(1)).to_string())]))
        .collect::<Vec<_>>().join("；")
}

fn tag_difference(old: &[compat::TagDefinition], current: &[compat::TagDefinition]) -> String {
    if old == current { return fm_settings::localization::tr("标签名称、颜色与顺序一致。").into(); }
    let mut differences=Vec::new();
    for tag in old {
        match current.iter().find(|item|item.id==tag.id) {
            None=>differences.push(fm_settings::localization::format("旧标签“{}”在当前标签中不可用。", &[("0", (tag.name).to_string())])),
            Some(now) if tag!=now=>differences.push(fm_settings::localization::format("旧标签“{}”对应当前“{}”；名称、颜色或顺序有变化。", &[("0", (tag.name).to_string()), ("1", (now.name).to_string())])),
            _=>{},
        }
    }
    for tag in current.iter().filter(|tag|old.iter().all(|item|item.id!=tag.id)) {
        differences.push(fm_settings::localization::format("当前新增标签“{}”。", &[("0", (tag.name).to_string())]));
    }
    differences.join(" ")
}

fn page_range(offset: usize, count: usize) -> (usize, usize) {
    let start=offset.min(count.saturating_sub(1) / PAGE_LEN * PAGE_LEN);
    (start,(start+PAGE_LEN).min(count))
}

impl Browser {
    pub(crate) fn render_compat_manager(&mut self, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        if !self.profile_compat.open { return div().into_any_element(); }
        let theme=self.theme.read(cx).clone();
        let busy=self.profile_compat.busy;
        let reviewing=self.profile_compat.review.is_some();
        let ready=!busy && !reviewing;
        let parent=self.profile_compat.parent.clone();
        let back=self.profile_compat.state.as_ref().and_then(|state|parent.as_ref()
            .and_then(|id|state.bookmarks.iter().find(|node|&node.legacy_id==id))
            .and_then(|node|node.parent.clone()));
        let close=self.settings_button(69500,fm_settings::localization::tr("关闭"),!busy,|host,cx|host.close_compat_manager(cx),cx);
        let root=self.settings_button(69501,fm_settings::localization::tr("全部书签"),ready,|host,cx|host.compat_browse(None,cx),cx);
        let back_button=self.settings_button(69502,fm_settings::localization::tr("返回上级"),ready && parent.is_some(),move|host,cx|host.compat_browse(back.clone(),cx),cx);
        let header=div().w_full().min_w_0().flex_none().flex().flex_wrap().items_center().justify_between().gap(px(theme.gap))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(fm_settings::localization::tr("书签与标签迁移管理")))
            .child(div().flex().flex_wrap().gap(px(theme.gap)).child(root).child(back_button).child(close));
        let mut content=div().w_full().min_w_0().flex().flex_col().gap(px(theme.gap * 1.5));
        if !self.profile_compat.error.is_empty() {
            content=content.child(summary_line(69519,fm_settings::localization::tr("暂未完成"),self.profile_compat.error.clone(),frame,&theme));
        }
        if !self.profile_compat.notice.is_empty() {
            content=content.child(summary_line(69518,fm_settings::localization::tr("处理结果"),self.profile_compat.notice.clone(),frame,&theme));
        }
        if busy { content=content.child(self.settings_note(fm_settings::localization::tr("正在处理，请稍候。"),cx)); }
        if let Some(display)=&self.profile_compat.review {
            let summary=&display.summary;
            let old=summary.get("legacy_path").cloned().and_then(|value|serde_json::from_value::<fm_contracts::SavedRoot>(value).ok());
            let target=summary.get("target").cloned().and_then(|value|serde_json::from_value::<compat::Witness>(value).ok());
            let old_tags=summary.get("legacy_tags").cloned().and_then(|value|serde_json::from_value::<Vec<compat::TagDefinition>>(value).ok()).unwrap_or_default();
            let current_tags=summary.get("current_tags").cloned().and_then(|value|serde_json::from_value::<Vec<compat::TagDefinition>>(value).ok()).unwrap_or_default();
            let old_path=old.as_ref().map(|root|root.path.display().to_string()).unwrap_or_else(||fm_settings::localization::tr("未提供").into());
            let new_path=target.as_ref().map(|target|target.file.path.display().to_string()).unwrap_or_else(||fm_settings::localization::tr("未提供").into());
            let identity=target.as_ref().map(|target|fm_settings::localization::format("卷 {:016X} · 文件 {:016X}", &[("0:016X", format!("{:016X}", target.file.id.volume)), ("1:016X", format!("{:016X}", target.file.id.object))])).unwrap_or_else(||fm_settings::localization::tr("尚未核实").into());
            let created=target.as_ref().and_then(|target|target.creation_ticks.checked_div(10_000))
                .and_then(|milliseconds|milliseconds.checked_sub(11_644_473_600_000))
                .map(|milliseconds|format!("{}:{:02}.{:03}（UTC）",fm_query::format_modified(milliseconds),milliseconds / 1_000 % 60,milliseconds % 1_000)).unwrap_or_else(||fm_settings::localization::tr("未提供").into());
            let kind=target.as_ref().map(|target|if target.is_directory {fm_settings::localization::tr("文件夹")} else {fm_settings::localization::tr("文件")}).unwrap_or(fm_settings::localization::tr("尚未核实"));
            let is_tag=summary.pointer("/subject/kind").and_then(|value|value.as_str())==Some("tag");
            let mut review=div().w_full().min_w_0().flex().flex_col().gap(px(theme.gap))
                .child(self.settings_note(fm_settings::localization::tr("请核对旧记录与本次选中的目标。确认后才会保存关联；取消会保留待确认记录。"),cx))
                .child(summary_line(69510,fm_settings::localization::tr("旧记录路径"),old_path,frame,&theme))
                .child(summary_line(69511,fm_settings::localization::tr("本次选中的完整路径"),new_path,frame,&theme))
                .child(summary_line(69512,fm_settings::localization::tr("当前文件身份"),identity,frame,&theme))
                .child(summary_line(69513,fm_settings::localization::tr("创建时间"),created,frame,&theme))
                .child(summary_line(69514,fm_settings::localization::tr("文件类型"),kind.into(),frame,&theme));
            if is_tag {
                review=review.child(summary_line(69515,fm_settings::localization::tr("旧标签"),tags_text(&old_tags),frame,&theme))
                    .child(summary_line(69516,fm_settings::localization::tr("当前对应标签"),tags_text(&current_tags),frame,&theme))
                    .child(summary_line(69517,fm_settings::localization::tr("标签差别"),tag_difference(&old_tags,&current_tags),frame,&theme))
                    .child(self.settings_note(fm_settings::localization::tr("标签将添加到所选目标，已有标签会保留。"),cx));
            }
            let digest=display.digest.clone();
            let confirm=self.settings_button(69507,fm_settings::localization::tr("确认关联此目标"),!busy && old.is_some() && target.is_some(),move|host,cx|host.compat_confirm(digest.clone(),cx),cx);
            let cancel=self.settings_button(69508,fm_settings::localization::tr("取消本次确认"),!busy,|host,cx|host.compat_cancel_review(cx),cx);
            review=review.child(div().flex().flex_wrap().gap(px(theme.gap)).child(cancel).child(confirm));
            content=content.child(card(fm_settings::localization::tr("核对目标"),review,&theme));
        }
        if let Some(state)=&self.profile_compat.state {
            let mut ancestry=Vec::new();
            let mut cursor=parent.as_deref();
            let mut visited=std::collections::HashSet::new();
            while let Some(id)=cursor {
                if !visited.insert(id) { break; }
                let Some(group)=state.bookmarks.iter().find(|node|node.legacy_id==id) else {break};
                ancestry.push(group.label.clone());cursor=group.parent.as_deref();
            }
            ancestry.reverse();
            let location=if ancestry.is_empty() {fm_settings::localization::tr("全部书签").into()} else {fm_settings::localization::format("全部书签 / {}", &[("0", (ancestry.join(" / ")).to_string())])};
            let mut children=state.bookmarks.iter().enumerate().filter(|(_,node)|node.parent.as_deref()==parent.as_deref()).collect::<Vec<_>>();
            children.sort_by_key(|(_,node)|node.ordinal);
            let count=children.len();
            let (start,end)=page_range(self.profile_compat.bookmark_offset,count);
            let mut bookmarks=div().w_full().min_w_0().flex().flex_col().gap(px(theme.gap))
                .child(summary_line(69520,fm_settings::localization::tr("当前分组"),location,frame,&theme));
            for (slot,(source_index,node)) in children.into_iter().skip(start).take(PAGE_LEN).enumerate() {
                let id=node.legacy_id.clone();
                let status=if node.is_group() {if state.collapsed_groups.contains(&node.legacy_id) {fm_settings::localization::tr("分组 · 已折叠")} else {fm_settings::localization::tr("分组 · 已展开")}}
                    else if node.needs_confirmation() {if node.is_directory {fm_settings::localization::tr("文件夹 · 待确认")} else {fm_settings::localization::tr("文件 · 待确认")}}
                    else if node.is_directory {fm_settings::localization::tr("文件夹 · 已绑定")} else {fm_settings::localization::tr("文件 · 已绑定")};
                let mut details=div().flex_1().min_w_0().whitespace_normal().flex().flex_col().gap(px(3.))
                    .child(div().font_weight(FontWeight::MEDIUM).whitespace_normal().child(node.label.clone()))
                    .child(self.settings_note(status,cx));
                if let Some(path)=&node.path {details=details.child(self.settings_note(&fm_settings::localization::format("旧路径：{}", &[("0", (path.display()).to_string())]),cx));}
                if let Some(binding)=&node.binding {details=details.child(self.settings_note(&fm_settings::localization::format("已绑定：{}", &[("0", (binding.file.path.display()).to_string())]),cx));}
                let mut actions=div().flex().flex_wrap().gap(px(theme.gap));
                let action=if node.is_group() {
                    self.settings_button(3_100_000+source_index as u64,fm_settings::localization::tr("进入分组"),ready,move|host,cx|host.compat_browse(Some(id.clone()),cx),cx)
                } else if node.needs_confirmation() {
                    self.settings_button(3_100_000+source_index as u64,fm_settings::localization::tr("选择目标并核对"),ready,move|host,cx|host.compat_choose_target(compat::Subject::Bookmark(id.clone()),cx),cx)
                } else {
                    self.settings_button(3_100_000+source_index as u64,fm_settings::localization::tr("打开"),ready,move|host,cx|host.compat_bookmark_action(id.clone(),cx),cx)
                };
                actions=actions.child(action);
                if node.is_group() {
                    let id=node.legacy_id.clone();
                    let collapsed=state.collapsed_groups.contains(&id);
                    actions=actions.child(self.settings_button(69540+slot as u64,if collapsed {fm_settings::localization::tr("设为展开")} else {fm_settings::localization::tr("设为折叠")},ready,
                        move|host,cx|host.compat_group_toggle(id.clone(),cx),cx));
                } else if !node.needs_confirmation() {
                    let id=node.legacy_id.clone();
                    actions=actions.child(self.settings_button(69560+slot as u64,fm_settings::localization::tr("重新选择目标"),ready,
                        move|host,cx|host.compat_choose_target(compat::Subject::Bookmark(id.clone()),cx),cx));
                }
                bookmarks=bookmarks.child(div().w_full().min_w_0().p(px(theme.gap)).rounded(px(ui_style::CornerRadii::new(&theme).control)).border_1().border_color(rgb(theme.border))
                    .flex().flex_col().gap(px(theme.gap)).child(details).child(actions));
            }
            if count==0 {bookmarks=bookmarks.child(self.settings_note(fm_settings::localization::tr("此分组暂无书签。"),cx));}
            let previous=self.settings_button(69503,fm_settings::localization::tr("上一页书签"),ready && start>0,|host,cx|host.compat_page(true,-1,cx),cx);
            let next=self.settings_button(69504,fm_settings::localization::tr("下一页书签"),ready && end<count,|host,cx|host.compat_page(true,1,cx),cx);
            let range=if count==0 {fm_settings::localization::tr("共 0 项").into()} else {fm_settings::localization::format("第 {}–{} 项，共 {} 项", &[("0", (start+1).to_string()), ("1", (end).to_string()), ("2", (count).to_string())])};
            bookmarks=bookmarks.child(div().flex().flex_wrap().items_center().gap(px(theme.gap)).child(previous).child(self.settings_note(&range,cx)).child(next));
            content=content.child(card(fm_settings::localization::tr("旧版书签分组"),bookmarks,&theme));

            let count=state.remaining_tags().count();
            let (start,end)=page_range(self.profile_compat.tag_offset,count);
            let mut tags=div().w_full().min_w_0().flex().flex_col().gap(px(theme.gap))
                .child(self.settings_note(fm_settings::localization::tr("每条旧路径独立保留。请选择实际目标并核对，系统不会按同名路径自动关联。"),cx));
            for (source_index,item) in state.pending_tags.iter().enumerate().filter(|(_,item)|matches!(item.outcome,compat::TagOutcome::Pending)).skip(start).take(PAGE_LEN) {
                let names=item.tags.iter().map(|id|state.legacy_tag_catalog.iter().find(|tag|tag.id==*id)
                    .map(|tag|tag.name.clone()).unwrap_or_else(||fm_settings::localization::tr("未找到的旧标签").into())).collect::<Vec<_>>().join("、");
                let key=item.legacy_key.clone();
                let choose=self.settings_button(3_200_000+source_index as u64,fm_settings::localization::tr("选择文件并核对"),ready,
                    move|host,cx|host.compat_choose_target(compat::Subject::Tag(key.clone()),cx),cx);
                let folder_key=item.legacy_key.clone();
                let choose_folder=self.settings_button(3_300_000+source_index as u64,fm_settings::localization::tr("选择文件夹并核对"),ready,
                    move|host,cx|host.compat_choose_folder_target(compat::Subject::Tag(folder_key.clone()),cx),cx);
                tags=tags.child(div().w_full().min_w_0().p(px(theme.gap)).rounded(px(ui_style::CornerRadii::new(&theme).control)).border_1().border_color(rgb(theme.border))
                    .flex().flex_col().gap(px(theme.gap))
                    .child(div().whitespace_normal().child(fm_settings::localization::format("旧路径：{}", &[("0", (item.path.display()).to_string())])))
                    .child(self.settings_note(&fm_settings::localization::format("待确认标签：{names}", &[("names", names.to_string())]),cx))
                    .child(div().flex().flex_wrap().gap(px(theme.gap)).child(choose).child(choose_folder)));
            }
            if count==0 {tags=tags.child(self.settings_note(fm_settings::localization::tr("没有待确认的旧标签关联。"),cx));}
            let previous=self.settings_button(69505,fm_settings::localization::tr("上一页标签"),ready && start>0,|host,cx|host.compat_page(false,-1,cx),cx);
            let next=self.settings_button(69506,fm_settings::localization::tr("下一页标签"),ready && end<count,|host,cx|host.compat_page(false,1,cx),cx);
            let range=if count==0 {fm_settings::localization::tr("共 0 条").into()} else {fm_settings::localization::format("第 {}–{} 条，共 {} 条", &[("0", (start+1).to_string()), ("1", (end).to_string()), ("2", (count).to_string())])};
            tags=tags.child(div().flex().flex_wrap().items_center().gap(px(theme.gap)).child(previous).child(self.settings_note(&range,cx)).child(next));
            content=content.child(card(fm_settings::localization::tr("待确认的旧标签关联"),tags,&theme));
        } else {
            content=content.child(self.settings_note(fm_settings::localization::tr("当前配置没有已导入的旧版书签与标签待确认资料。"),cx));
        }
        semantic::element(div().size_full().min_w_0().min_h_0().p(px(theme.gap * 1.5)).flex().flex_col().gap(px(theme.gap * 1.5))
            .font(ui_style::font(&theme)).text_size(px(ui_style::Typography::BODY)).text_color(rgb(theme.text))
            .bg(ui_style::surface(&theme,theme.canvas)).child(header)
            .child(div().id("compat-manager-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(content)),
                1,1,fm_platform_windows::accessibility::Role::Window,"FilesMate",None,None,frame)
            .root(workspace_host::pane_native_bridge(self)).into_any_element()
    }
}
