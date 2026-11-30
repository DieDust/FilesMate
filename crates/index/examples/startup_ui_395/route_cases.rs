// Real per-page getter and lifecycle callers are mechanically included separately.
struct WorkspaceSettings{category:usize}
struct Functionality{system_toggles:SystemToggles}
struct SystemToggles{advanced:bool}
struct SearchBinding{editor:Editor}
struct Editor;
struct Page;
impl Page{fn set_active(&mut self,_:bool,_:&mut Context<Browser>){}}
impl Editor{fn update(&self,cx:&mut Context<Browser>,f:impl FnOnce(&mut Page,&mut Context<Browser>)){f(&mut Page,cx);}}
impl Preferences{fn update<T,R>(&mut self,cx:&mut Context<T>,f:impl FnOnce(&mut Self,&mut Context<T>)->R)->R{f(self,cx)}}
impl Browser{
    fn flush_memory_anchors(&mut self){}
    fn close_tag_page(&mut self,_:&mut Context<Self>){}
    fn suspend_operation_details(&mut self,_:&mut Context<Self>){}
    fn close_chrome_menu(&mut self){}
    fn close_file_context(&mut self,_:&mut Context<Self>){}
    fn close_settings_skin_editors(&mut self,_:&mut Context<Self>){}
    fn suspend_view_thumbnails(&mut self,_:&mut Context<Self>){}
    fn refresh_system_toggles(&mut self,_:&mut Context<Self>){}
}
fn workspace_page_uses_actual_category_and_recovers(){
    let(mut b,mut cx)=fixture();b.preferences.category=0;b.tabs[0].workspace_settings=Some(WorkspaceSettings{category:2});b.index_management.was_visible=false;
    assert_eq!(b.settings_category(&cx),2);b.poll_index_management(&mut cx);
    assert_eq!(b.directories.client.0.borrow().sent.len(),1,"actual workspace index page must submit the first read, independent of shared category");
    let old=b.directories.client.0.borrow().sent[0].id;*b.index_management.pending.get_mut(&old).unwrap()=Instant::now()-Duration::from_secs(11);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.read_phase,ReadPhase::Failed);
    b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);
    assert_eq!(b.directories.client.0.borrow().sent.len(),2,"workspace current-view binding must allow its one new read");
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];fresh.tx.send(success(fresh.id)).unwrap();drop(t);b.poll_index_management(&mut cx);
    assert_eq!(b.index_management.read_phase,ReadPhase::Ready);println!("PASS route::workspace-category");
}
fn transient_navigation_revokes_before_next_poll(){
    for action in ["page-activation","category-return"]{
        let(mut b,mut cx)=fixture();retire_cold(&mut b,&mut cx);
        if action=="page-activation"{b.before_page_activation(&mut cx);}else{b.set_settings_category(3,&mut cx);b.set_settings_category(2,&mut cx);}
        b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);
        assert_eq!(b.directories.client.0.borrow().sent.len(),1,"a view leave/return between polls must not revive the old plan: {action}");
        println!("PASS route::{action}");
    }
}
// Unchanged review396 regression body: real hooks precede the first cold read.
fn entry_before_first_read(){
    let mode=std::env::args().nth(2).unwrap();
    let(mut b,mut cx)=fixture();
    assert_eq!(b.index_management.read_phase,ReadPhase::Unread);
    assert!(b.index_management.pending.is_empty()&&b.index_management.status.is_none());
    if mode=="page" {b.before_page_activation(&mut cx);}
    else if mode=="category" {b.tabs[0].workspace_settings=Some(WorkspaceSettings{category:0});b.set_settings_category(2,&mut cx);}
    else {assert_eq!(mode,"direct");}
    let old=retire_cold(&mut b,&mut cx);b.directories.client.ready_after_deadline();
    b.poll_index_management(&mut cx);
    assert_eq!(b.directories.client.0.borrow().sent.len(),2,"R396: first navigation must not consume unattempted cold read qualification");
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];assert_ne!(old,fresh.id);fresh.tx.send(success(fresh.id)).unwrap();drop(t);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.read_phase,ReadPhase::Ready);
    println!("PASS entry::{mode}");
}
// Surrounding page identity is inert; both real navigation hooks and first poll run.
fn combined_navigation_before_first_poll(){
    let(mut b,mut cx)=fixture();b.tabs[0].kind=TabKind::Directory;b.index_management.was_visible=false;
    b.before_page_activation(&mut cx);
    b.tabs[0].kind=TabKind::Settings;b.tabs[0].workspace_settings=Some(WorkspaceSettings{category:0});
    b.set_settings_category(2,&mut cx);assert_eq!(b.settings_category(&cx),2);
    b.poll_index_management(&mut cx);
    assert_eq!(b.directories.client.0.borrow().sent.len(),1,"first visible poll must submit one Inspect");
    let old=b.directories.client.0.borrow().sent[0].id;
    *b.index_management.pending.get_mut(&old).unwrap()=Instant::now()-Duration::from_secs(11);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.read_phase,ReadPhase::Failed);
    b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);
    assert_eq!(b.directories.client.0.borrow().sent.len(),2,"R396: first navigation must not consume unattempted cold read qualification");
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];
    assert_ne!(old,fresh.id);assert!(matches!(fresh.action,IndexAction::Inspect));
    let deadline=fresh.deadline.unwrap();let started=*b.index_management.pending.get(&fresh.id).unwrap();
    assert!(deadline>started&&deadline-started>Duration::from_secs(9)&&deadline-started<=Duration::from_secs(10));
    assert_eq!(b.index_management.read_phase,ReadPhase::Reading);assert!(!b.index_management.can_write());
    t.sent[0].tx.send(success(old)).unwrap();drop(t);b.poll_index_management(&mut cx);
    assert_eq!(b.index_management.pending.len(),1);assert_eq!(b.index_management.read_phase,ReadPhase::Reading);
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];fresh.tx.send(success(fresh.id)).unwrap();drop(t);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.read_phase,ReadPhase::Ready);
    b.poll_index_management(&mut cx);assert_eq!(b.directories.client.0.borrow().sent.len(),2);
    println!("PASS entry::combined-first-poll");
}
