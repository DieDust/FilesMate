//! Private app-owned UI proof. Never sends Windows input or accesses a real profile.
use super::*;
use std::time::{Duration,Instant};
use std::path::Path;
use std::fs;
fn same_path(path:&Path,expected:&str)->bool {
 path.file_name().is_some_and(|n|n==expected)
}
pub(crate) fn begin(args:&[String],smoke:Option<u64>,cx:&mut App){
 if value(args,"--qa-scope-flow21").as_deref()!=Some("fixture-only") {return;}
 if !smoke.is_some_and(|n|(60_000..=1_200_000).contains(&n)){return;}
 let owned=value(args,"--settings-dir").zip(value(args,"--data-dir"))
 .and_then(|(s,d)|{
  let s=fs::canonicalize(s).ok()?;let d=fs::canonicalize(d).ok()?;let p=s.parent()?;
  (d.parent()?==p&&same_path(&s,"profile")&&same_path(&d,"data")&&same_path(p,"GUI-SCOPE21-OWNED")
    &&same_path(p.parent()?,"APP-INTERNAL21-SCOPE-PROOF")).then(||p.to_owned())
 });
 let fixture=value(args,"--search-source-record").is_some_and(|p|{
    let Some(p)=fs::canonicalize(p).ok() else{return false;};
    same_path(&p,"current.source.json")&&p.components().any(|x|x.as_os_str()=="FilesMate-Scope21-OwnedQA-01")
 });
 let Some(owned)=owned.filter(|_|fixture) else{return;};
 let visual=value(args,"--qa-visual37");
 let wide=visual.as_deref()==Some("wide-details");
 let sized=visual.as_deref()==Some("sized-results");
 if wide || sized {
   let open=value(args,"--open").and_then(|p|fs::canonicalize(p).ok());
   if (wide && value(args,"--qa-scope-flow-width").as_deref()!=Some("840"))
       || (sized && value(args,"--qa-scope-flow-width").is_some())
       || !same_path(owned.parent().and_then(Path::parent).unwrap_or(&owned),"GUI-OPAQUE37-wide-details")
       || open.is_none() || open.as_ref()!=fs::canonicalize(owned.join("owned")).ok().as_ref()
       || !owned.join("synthetic-wide-details").is_file() { return; }
   begin_wide(owned,wide,cx);
   return;
 }
 let width=value(args,"--qa-scope-flow-width").and_then(|s|s.parse::<u16>().ok()).filter(|v|*v==360||*v==620);
 cx.spawn(async move|cx|{
   Timer::after(Duration::from_millis(350)).await;
   let mut stage=0; let mut changed=Instant::now(); let start=changed; let mut original=None;
   loop {
    if Instant::now().duration_since(start)>Duration::from_secs(540){
      let _=cx.update(|_|record(serde_json::json!({"event":"scope21_qa_timeout","stage":stage})));
      break;
    }
    let result=cx.update(|cx|{
      if stage==0 {quick_hotkey::open(cx);}
      let Some(handle)=cx.try_global::<IndependentSearchWindow>().map(|w|w.0) else{return false;};
      handle.update(cx,|s,w,cx|{
        if stage==0 {
          if let Some(width)=width {
            let height=w.viewport_size().height;crate::ui_scale::resize_content(w,size(px(f32::from(width)),height));
          }
          s.query_input.update(cx,|input,cx|{
           input.buffer.text="scope needle".into();input.buffer.marked=None;cx.notify();
          });
          s.search_panel.update(cx,|p,cx|p.submit(cx));
          stage=1;changed=Instant::now();return false;
        }
        if !s.quick_projection_current(){return false;}
        let t=&s.tabs[s.active];let Some(view)=t.view.as_ref() else{return false;};
        if !matches!(t.session.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)){return false;}
        let current=(0..view.rows.min(50)).filter_map(|i|t.cache.get(&i)).collect::<Vec<_>>();
        let mut names=current.iter().map(|r|r.entry.name.as_str()).collect::<Vec<_>>(); names.sort_unstable();
        let global=["scope needle nested.txt","scope needle parent.txt","scope needle sibling.txt"];
        let narrowed=["scope needle nested.txt","scope needle parent.txt"];
        let record_state=|phase:&str|{
          record(serde_json::json!({"event":"scope21_qa_rendered","phase":phase,"names":names,
           "total":view.total,"hwnd":s.native_handle,"ticket":view.ticket,
           "viewport_width": f32::from(w.viewport_size().width),
           "query":s.query_input.read(cx).buffer.text,
           "scope":s.quick_folder.active.as_ref().map(|c|&c.directory.path),
           "primary":view.primary.as_ref().map(|(_,e)|&e.file),
           "physical_input":false}));
        };
        if stage==1 && names==global {
          let Some(row)=current.iter().find(|r|r.entry.name=="scope needle parent.txt") else{return false;};
          original=Some(row.entry.file.clone());
          let cmd=DirectoryCommand::Select{ticket:view.ticket,revision:view.revision,
            selection:SelectionCommand::One{row:row.id,toggle:false},primary:Some(row.id)};
          let _=s.send_directory_command(cmd,cx);
          stage=2;return false;
        }
        if stage==2 && names==global && view.primary.as_ref().is_some_and(|(_,e)|Some(&e.file)==original.as_ref()) {
          record_state("global-selected");
          stage=3;changed=Instant::now();return false;
        }
        // Markers are only local test controls for sequencing captures. No user
        // content/commands can be supplied and actions are the real host UI methods.
        if stage==3 && Instant::now().duration_since(changed)>Duration::from_millis(350)
            && owned.join("advance-narrow").is_file() && names==global {
          let Some(row)=current.iter().find(|r|Some(&r.entry.file)==original.as_ref())else{return false;};
          let binding=QuickBinding{result:search_ui::ResultIdentity::from_view(view),
            row:row.id,file:row.entry.file.clone()};
          s.quick_folder_capture(binding, 0, cx);
          stage=4;return false;
        }
        if stage==4 && names==narrowed && s.quick_folder.active.is_some() {
          record_state("scoped");
          stage=5;changed=Instant::now();return false;
        }
        if stage==5 && Instant::now().duration_since(changed)>Duration::from_millis(350)
           && owned.join("advance-clear").is_file() {
          s.quick_folder_clear(s.quick_folder.revision,cx);
          stage=6;return false;
        }
        if stage==6 && names==global && s.quick_folder.active.is_none()
            && view.primary.as_ref().is_some_and(|(_,e)|Some(&e.file)==original.as_ref()) {
          record_state("global-restored");return true;
        }
        false
      }).unwrap_or(false)
    }).unwrap_or(false);
    if result{break;}
    Timer::after(Duration::from_millis(150)).await;
   }
 }).detach();
}


/// Internal proof only: the caller has checked the exact disposable profile,
/// index manifest, fixed smoke timeout and owned marker. No OS input or I/O
/// path is accepted from the test case.
fn begin_wide(owned:std::path::PathBuf,wide:bool,cx:&mut App){
 cx.spawn(async move|cx|{
   Timer::after(Duration::from_millis(350)).await;
   let mut stage=0;
   let start=Instant::now();
   let mut selected=None;
   loop {
    if start.elapsed()>Duration::from_secs(220) {
      let _=cx.update(|_|record(serde_json::json!({"event":"opaque37_qa_timeout","stage":stage})));
      break;
    }
    let result=cx.update(|cx|{
      if stage==0 {quick_hotkey::open(cx);}
      let Some(handle)=cx.try_global::<IndependentSearchWindow>().map(|w|w.0) else{return false;};
      handle.update(cx,|s,w,cx|{
        if stage==0 {
          if wide {
            let height=w.viewport_size().height;
            crate::ui_scale::resize_content(w,size(px(840.),height));
          }
          s.query_input.update(cx,|input,cx|{
            input.buffer.text="2025".into();input.buffer.marked=None;cx.notify();
          });
          s.search_panel.update(cx,|p,cx|p.submit(cx));
          stage=1;
          return false;
        }
        let Some(stamp)=s.quick_inline_view() else{return false;};
        let t=&s.tabs[s.active];let Some(view)=t.view.as_ref() else{return false;};
        let width=f32::from(w.viewport_size().width);
        let height=f32::from(w.viewport_size().height);
        if (wide && (view.total<4 || view.rows<4 || width<800. || height<240.))
            || (!wide && (view.total<7 || view.rows<7)) {return false;}
        if stage==1 {
          let owned_row=|row:&&DirectoryRow| {
            let n=&row.entry.name;
            let fixture_name=matches!(n.as_str(),"2025 世界史.docx"|"2025 历史草稿.txt"|
                "2025 中国历史笔记.pdf"|"会议纪要 2025.docx"|"历史 2025 原文.pdf")
               || (n.len()==14 && n.as_bytes()[0]==b'B' && n.as_bytes()[1..5].iter().all(u8::is_ascii_digit)
                   && n.ends_with(" 2025.txt"));
            fixture_name && row.entry.file.path.components()
                 .any(|part|part.as_os_str()=="FilesMate-Scope21-OwnedQA-01")
          };
          let candidates=(0..view.rows.min(50)).filter_map(|i|t.cache.get(&i)).filter(owned_row);
          let row=candidates.clone().find(|r|!r.entry.name.starts_with('B'))
                    .or_else(||candidates.into_iter().next());
          let Some(row)=row else{return false;};
          selected=Some(row.entry.file.clone());
          let cmd=DirectoryCommand::Select{ticket:view.ticket,revision:view.revision,
            selection:SelectionCommand::One{row:row.id,toggle:false},primary:Some(row.id)};
          let _=s.send_directory_command(cmd,cx);
          stage=2;
          return false;
        }
        let Some((_,file,row))=s.quick_inline_primary() else{return false;};
        if Some(file)!=selected.as_ref() {return false;}
        let stamp_event=|phase:&str|record(serde_json::json!({
            "event":"opaque37_qa_wide","phase":phase,"hwnd":s.native_handle,
            "query":"2025","viewport":[width,height],"name":row.entry.name,
            "total":view.total,"physical_input":false,"metadata_only":true}));
        if stage==2 {
          stamp_event(if wide {"before-toggle-capture-ready"} else {"sized-results-capture-ready"});
          if !wide {return true;}
          stage=3;
        } else if stage==3 && owned.join("show-details").is_file() {
          stamp_event("toggle-command-delivered");
          s.quick_toggle_inline_details(stamp,cx);
          stage=4;
        } else if stage==4 && owned.join("hide-details").is_file() {
          stamp_event("close-command-delivered");
          s.quick_toggle_inline_details(stamp,cx);
          return true;
        }
        false
      }).unwrap_or(false)
    }).unwrap_or(false);
    if result{break;}
    Timer::after(Duration::from_millis(150)).await;
   }
 }).detach();
}
