//! User-initiated system integration. Rendering never queries or writes HKCU.
use crate::*;
use fm_settings::localization::{format as localized, tr};
use fm_platform_windows::system_integration::{self as integration,Kind,Status};
#[derive(Clone,Copy)] enum Action {Refresh,Set(Kind,bool),Settings(bool)}
impl Browser {
    pub(crate) fn refresh_system_integration(&mut self,cx:&mut Context<Self>){self.system_integration_action(Action::Refresh,cx);}
    fn system_integration_action(&mut self,action:Action,cx:&mut Context<Self>){
        if self.functionality.integration_busy||self.functionality.system_toggles.busy{return;}
        self.functionality.integration_busy=true;self.functionality.integration_confirm=None;
        let task=cx.background_executor().spawn(async move{
            let outcome=match action {
                Action::Refresh=>Ok(tr("已重新读取系统登记状态").to_owned()),
                Action::Set(kind,enabled)=>integration::set(kind,enabled).map(|_|tr(if enabled {"已登记"} else {"已撤销登记"}).into()),
                Action::Settings(startup)=>integration::open_settings(startup).map(|_|tr("已打开 Windows 设置").into()),
            };
            (integration::snapshot(),outcome)
        });
        cx.spawn(async move|owner,cx|{
            let (snapshot,result)=task.await;
            let _=owner.update(cx,|s,cx|{
                s.functionality.integration_busy=false;s.functionality.integration_snapshot=Some(snapshot);
                s.functionality.integration_notice=Some(match result{Ok(message)=>message,Err(e)=>localized("失败：{e}", &[("e", e)])});cx.notify();
            });
        }).detach();cx.notify();
    }
    pub(crate) fn render_system_integration(&self,width:f32,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme.read(cx).clone();let enabled=!self.functionality.integration_busy&&!self.functionality.system_toggles.busy;
        let status=|kind:Kind|->String{
            let Some(snapshot)=&self.functionality.integration_snapshot else{return tr("尚未读取").into();};
            let value=match kind{Kind::Startup=>&snapshot.startup,Kind::FolderVerb=>&snapshot.folder};
            match value {
                Ok(Status::Absent)=>tr("未登记").into(),
                Ok(Status::Owned)=>tr("已登记").into(),
                Ok(Status::Partial)=>tr("登记不完整").into(),
                Ok(Status::Conflict)=>tr("与现有登记冲突").into(),
                Err(e)=>localized("读取失败：{e}", &[("e", e.to_string())]),
            }
        };
        let writable=|kind:Kind|self.functionality.integration_snapshot.as_ref().is_some_and(|s|
            matches!(match kind{Kind::Startup=>&s.startup,Kind::FolderVerb=>&s.folder},Ok(Status::Absent|Status::Owned|Status::Partial)));
        let mut body=div().w(px(width)).max_w_full().min_w_0().flex().flex_col().gap(px(t.gap))
            .child(div().text_color(rgb(t.text)).child(localized("开机启动 · {status}", &[("status", status(Kind::Startup))])))
            .child(div().flex().flex_wrap().gap(px(t.gap))
                .child(self.settings_button((1u64<<44)+73404,tr("读取/刷新登记状态"),enabled,|s,cx|s.refresh_system_integration(cx),cx))
                .child(self.settings_button((1u64<<44)+73405,tr("准备启用开机自启"),enabled&&writable(Kind::Startup),|s,cx|{s.functionality.integration_confirm=Some(Kind::Startup);cx.notify();},cx))
                .child(self.settings_button((1u64<<44)+73406,tr("撤销本路径自启"),enabled&&writable(Kind::Startup),|s,cx|s.system_integration_action(Action::Set(Kind::Startup,false),cx),cx))
                .child(self.settings_button((1u64<<44)+73407,tr("Windows 启动应用"),enabled,|s,cx|s.system_integration_action(Action::Settings(true),cx),cx)))
            .child(div().text_color(rgb(t.text)).child(localized("文件夹菜单 · {status}", &[("status", status(Kind::FolderVerb))])))
            .child(div().flex().flex_wrap().gap(px(t.gap))
                .child(self.settings_button((1u64<<44)+73408,tr("准备登记文件夹菜单"),enabled&&writable(Kind::FolderVerb),|s,cx|{s.functionality.integration_confirm=Some(Kind::FolderVerb);cx.notify();},cx))
                .child(self.settings_button((1u64<<44)+73409,tr("撤销本路径文件夹菜单"),enabled&&writable(Kind::FolderVerb),|s,cx|s.system_integration_action(Action::Set(Kind::FolderVerb,false),cx),cx))
                .child(self.settings_button((1u64<<44)+73413,tr("打开 Windows 默认应用设置"),enabled,|s,cx|s.system_integration_action(Action::Settings(false),cx),cx)));
        if let Some(kind)=self.functionality.integration_confirm {
            let target=std::env::current_exe().map(|p|p.display().to_string()).unwrap_or_else(|_|tr("无法取得当前 EXE").into());
            body=body.child(self.settings_note(&localized("登记到当前用户 · {path}", &[("path", target)]),cx))
                .child(div().flex().flex_wrap().gap(px(t.gap))
                    .child(self.settings_button((1u64<<44)+73414,tr("确认登记"),enabled,move|s,cx|s.system_integration_action(Action::Set(kind,true),cx),cx))
                    .child(self.settings_button((1u64<<44)+73415,tr("取消"),enabled,|s,cx|{s.functionality.integration_confirm=None;cx.notify();},cx)));
        }
        if self.functionality.integration_busy {body=body.child(self.settings_note(tr("正在处理系统集成请求…"),cx));}
        if let Some(notice)=&self.functionality.integration_notice {body=body.child(self.settings_note(notice,cx));}
        body.into_any_element()
    }
}
