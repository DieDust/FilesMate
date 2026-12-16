//! Test-only source wiring audit. No GPUI app, desktop input or filesystem operation.
#[derive(Clone, Copy)]
pub(super) struct Sources<'a> {
    pub main: &'a str, pub toolbar: &'a str, pub configured: &'a str, pub plan: &'a str,
    pub menu: &'a str, pub chrome: &'a str, pub host: &'a str, pub accessibility: &'a str, pub panes: &'a str,
    pub filter: &'a str, pub search: &'a str, pub navigation: &'a str, pub parts: &'a str, pub icons: &'a str,
}
pub(super) fn actual_sources() -> Sources<'static> {
    Sources { main: include_str!("main.rs"), toolbar: include_str!("toolbar.rs"),
        configured: include_str!("toolbar_functionality.rs"), plan: include_str!("chrome_ui/toolbar_plan.rs"), menu: include_str!("main_menu.rs"),
        chrome: include_str!("chrome_host.rs"), host: include_str!("workspace_host/host.rs"),
        accessibility: include_str!("workspace_host/accessibility.rs"), panes: include_str!("workspace_host/tab_panes.rs"),
        filter: include_str!("instant_filter_host.rs"), search: include_str!("search_bridge.rs"), navigation: include_str!("main_chrome.rs"),
        parts: include_str!("chrome_ui/parts.rs"), icons: include_str!("chrome_ui/controls.rs") }
}
fn compact(source: &str) -> String { source.chars().filter(|c| !c.is_whitespace()).collect() }
// Limit each check to its actual function body instead of finding an unrelated
// legacy handler elsewhere in the file. Quoted format braces do not close a body.
fn body<'a>(source: &'a str, signature: &str) -> Result<&'a str, String> {
    let at=source.find(signature).ok_or_else(||format!("missing {signature}"))?;
    let start=at+source[at..].find('{').ok_or_else(||format!("missing body: {signature}"))?;
    let mut level=0;let mut quoted=false;let mut escaped=false;
    for (offset,ch) in source[start..].char_indices() {
        if quoted { if escaped {escaped=false;} else if ch=='\\' {escaped=true;} else if ch=='"' {quoted=false;} continue; }
        if ch=='"' {quoted=true;} else if ch=='{' {level+=1;} else if ch=='}' {level-=1;if level==0{return Ok(&source[start..=start+offset]);}}
    }
    Err(format!("unclosed body: {signature}"))
}
fn require(source: &str, needle: &str, reason: &str) -> Result<(),String> {
    if compact(source).contains(&compact(needle)) {Ok(())} else {Err(reason.into())}
}
pub(super) fn validate(s: Sources<'_>) -> Result<(),String> {
    let browser_render=body(s.main.split("impl Render for Browser {").nth(1).ok_or("missing Browser render")?,"fn render(")?;
    require(browser_render,"let top = self.render_toolbar(","first directory window lost its live toolbar")?;
    require(browser_render,"toolbar: top","first directory toolbar is not mounted in the shell")?;
    require(browser_render,"self.render_recycle_page(top,","Recycle Bin lost the shared toolbar")?;
    require(body(s.toolbar,"fn render_toolbar(")?,"self.render_configured_toolbar(","toolbar does not use configured command renderer")?;
    let configured=body(s.configured,"fn render_configured_toolbar(")?;
    require(configured,"crate::chrome_ui::toolbar_plan::measured_plan(","toolbar no longer consumes its measured plan")?;
    let plan=body(s.plan,"fn measured_plan(")?;
    let primary=body(plan,"if is_primary {keys.extend(")?;
    for key in ["view-menu","filter-menu","new-file-window","split-workspace"] {
        require(primary,&format!("\"{key}\""),"editable command is missing from measured toolbar entries")?;
    }
    require(plan,"width:measured_width(key)","toolbar slots lost measured command widths")?;
    require(plan,"fit_slots(&items,budget,configured_more)","configured commands bypass measured overflow planning")?;
    require(plan,"more_width:measured_width(\"menu\")","overflow planning lost the measured More button")?;
    require(plan,"primary:slots.primary.iter().map(","primary toolbar commands bypass fitted slots")?;
    require(plan,"overflow:slots.overflow.iter().map(","overflow commands bypass fitted slots")?;
    require(plan,"(keys,plan,slots.more,toolbar)","rendered More visibility differs from fitted slots")?;
    require(configured,"self.configured_toolbar_button(\"menu\",false,cx)","More menu is not mounted")?;
    require(body(s.configured,"fn toolbar_item_command(")?,"\"view-menu\" | \"folder-size-menu\" | \"menu\"","toolbar no longer dispatches both menu keys")?;
    require(body(s.configured,"fn toolbar_item_command(")?,"self.queue_main_menu(key,cx)","toolbar menu trigger lost real dispatch")?;
    let dispatch=body(s.menu,"fn consume_main_menu(")?;
    require(dispatch,"\"view-menu\"=>self.main_view_items(&mut b,cx)","View menu no longer constructs live view commands")?;
    require(dispatch,"_=>self.main_more_items(&mut b,cx)","More menu no longer constructs live commands")?;
    let view=body(s.menu,"fn main_view_items(")?;
    require(view,"self.main_view_choices(b,cx,false)","Toolbar View lost its five-item menu")?;
    require(body(s.menu,"fn main_context_view_items(")?,"self.main_view_choices(b,cx,true)","Context View lost its size submenus")?;
    require(body(s.menu,"fn main_blank_items(")?,"self.main_context_view_items(b,cx)","Context View bypasses its own builder")?;
    require(dispatch,"\"view-context-menu\"=>self.main_context_view_items(&mut b,cx)","Legacy context View lost its native builder")?;
    require(dispatch,"\"split-workspace\"=>self.main_pane_items(&mut b,cx)","Split dropdown lost its shared pane commands")?;
    if body(s.menu,"fn main_view_choices(")?.contains("main_pane_items") {return Err("Pane layouts must belong to the Split dropdown".into());}
    let panes=body(s.menu,"fn main_pane_items(")?;let more=body(s.menu,"fn main_more_items(")?;
    for (diagram,(id, layout)) in [(52060,"Single"),(52061,"LeftRight"),(52062,"TopBottom"),
        (52063,"LeftOneRightTwo"),(52064,"TopOneBottomTwo"),(52065,"ThreeColumns")].into_iter().enumerate() {
        require(panes,&format!("({id},"),"approved pane layout command is missing")?;
        require(panes,&format!("PaneLayout::{layout}"),"approved pane layout variant is missing")?;
        let row=panes.lines().find(|line|compact(line).starts_with(&format!("({id},")))
            .ok_or("approved pane layout command is missing")?;
        require(row,&format!("PaneLayout::{layout},Icon::PaneLayout({diagram})"),
            "pane layout menu lost its matching native diagram")?;
        if compact(panes).matches(&format!("({id},")).count()!=1 {return Err("duplicate pane layout command".into());}
    }
    require(panes,"icon,self.is_primary,Some(layout==next)","pane layout command lost its primary-host gate or current checkmark")?;
    require(panes,"workspace_host::request_layout(s,next,cx)","pane layout command lost identity-bound dispatch")?;
    require(body(s.icons,"fn render(self," )?,"for &(x1,y1,x2,y2) in pane_diagram::dividers(layout)",
        "pane menu diagrams no longer paint their actual divider geometry")?;
    require(browser_render,"let local_search = self.tabs[self.active].kind == TabKind::Directory && self.advanced_search;",
        "accepted local queries must not force the advanced editor open")?;
    require(browser_render,"let show_tree_tools = self.tree_tools && !local_search;",
        "local advanced editing must not mount legacy Tools rows")?;
    if compact(browser_render).matches(".when(show_tree_tools,").count()!=3 {
        return Err("all three legacy Tools rows must share the disclosure gate".into());
    }
    require(body(s.main,"fn ordinary_view(" )?,"self.tabs[self.active].initial_recursive_depth=None; self.tree_tools = false;",
        "ordinary view must fold recursive Tools after a successful transition")?;
    require(body(s.search,"fn clear_search_at(" )?,"self.advanced_search = false; self.tree_tools = false;",
        "returning to the directory must fold search and recursive Tools")?;
    require(body(s.menu,"fn main_scope_items(" )?,"s.scope(scope,cx);","search scope choice lost its owner")?;
    require(body(s.filter,"fn toggle_instant_folder_filter(" )?,"self.advanced_search=false;self.tree_tools=false;",
        "advanced disclosure must not retain legacy Tools")?;
    require(browser_render,"} else if local_search { self.render_main_location_navigation(viewport_width, &frame, w, cx)",
        "local advanced editing lost its current directory navigation")?;
    require(body(s.navigation,"fn render_main_location_navigation(" )?,"self.render_main_navigation_mode(width, frame, w, cx, false)",
        "local advanced editing must reuse location-only navigation")?;
    let location=body(body(s.navigation,"fn render_main_navigation_mode(" )?,"if !include_search {")?;
    require(location,"return chrome::location_navigation_with_sidebar(controls, self.render_path_surface(frame,w,cx),",
        "location-only navigation lost its actual path surface")?;
    if location.contains("query_input") || location.contains("render_main_search_scope") {
        return Err("local advanced navigation must not mount another query editor".into());
    }
    require(body(s.parts,"fn location_navigation_with_sidebar(" )?,"navigation_row(controls, path, None, sidebar_width, t)",
        "location-only navigation lost the shared chrome row")?;
    let scope=body(s.navigation,"fn render_main_search_scope(" )?;
    require(scope,"let filtered = self.tabs[self.active].options.query.is_some() || self.tabs[self.active].options.search.is_some();",
        "folded local editors must still indicate accepted query conditions")?;
    require(scope,"else if filtered { format!(\"{scope_label}",
        "folded local editors lost their visible active query indicator")?;
    require(more,"b.item(68664,","new-window menu command is missing")?;
    require(more,"|s,cx|workspace_host::open_from_browser(s,false,cx)","new-window command lost its actual callback")?;
    if compact(more).matches("b.item(68664,").count()!=1 {return Err("duplicate new-window command".into());}
    let item=body(s.menu,"fn item(")?;
    require(item,"self.actions.insert(id,","menu does not register command callbacks by the semantic ID")?;
    require(item,"s.tabs[s.active].session.id==owner","menu command lost captured-session ownership guard")?;
    require(item,"Item::command(id,label).enabled(enabled)","menu model ignores command identity or enabled gate")?;
    require(body(s.chrome,"fn open_chrome_menu(")?,"commands.get(id)","menu invocation no longer resolves registered commands")?;
    let overlay=body(s.chrome,"fn render_chrome_overlay(")?;
    require(overlay,"self.consume_main_menu(w,cx)","Browser no longer consumes queued menus")?;
    require(overlay,"let id=item.id","menu accessibility lost host command IDs")?;
    require(overlay,"menu.activate_id(id,cx)","menu accessibility no longer invokes its real menu command")?;
    require(overlay,"item.enabled.then_some(semantic::Route::Button","disabled menu items can acquire an invoke route")?;
    require(browser_render,"&NewFileWindow","directory window lost NewFileWindow action")?;
    require(browser_render,"workspace_host::open_from_browser(s,false,cx)","new-window keyboard action lost backend routing")?;
    require(browser_render,"&SplitWorkspace","directory window lost SplitWorkspace action")?;
    require(browser_render,"workspace_host::request_split(s,cx)","split keyboard action lost shared in-place routing")?;
    let startup=body(s.main,"fn main(")?;
    require(startup,"shortcuts::install(cx)","startup lost the shared keyboard registry")?;
    let fixed=body(s.main,"fn fixed_keys(")?;
    require(fixed,"KeyBinding::new(\"ctrl-n\",NewFileWindow,Some(\"Browser && !TextInput\"))","new-window shortcut or text-input gate changed")?;
    require(fixed,"KeyBinding::new(\"ctrl-alt-2\",SplitWorkspace,Some(\"Browser && !TextInput\"))","split shortcut or text-input gate changed")?;
    let open=body(s.host,"fn open_from_browser(")?;
    require(open,"match open(","new-window backend no longer constructs a real window")?;
    require(open,"s.operations.clone()","new workspace window lost shared operation coordinator")?;
    require(open,"if dual { request_split(s,cx); return; }","split request no longer retains the shared in-place workspace route")?;
    let split=body(s.host,"fn request_split(")?;
    require(split,"super::tab_panes::cycle_layout(s,cx)","split shortcut lost shared pane-layout cycling")?;
    let cycle=body(s.panes,"fn cycle_layout(")?;
    require(cycle,"cx.defer(","embedded split shortcut lost borrow-safe owner dispatch")?;
    require(cycle,"geometry.layout.next_primary()","split shortcut lost its reversible layout sequence")?;
    require(cycle,"set_layout(s,index,next,cx)","embedded split shortcut no longer reaches its owner tab")?;
    require(cycle,"set_layout(s,s.active,next,cx)","primary split shortcut no longer reaches the active tab")?;
    require(body(s.host,"fn request_single(")?,"super::pane_geometry::Layout::Single","single-pane command lost safe shared-layout routing")?;
    let requested=body(s.panes,"fn request_layout(")?;
    require(requested,"cx.defer(","embedded pane layout lost borrow-safe owner dispatch")?;
    require(requested,"set_layout(s,s.active,layout,cx)","primary layout no longer reaches the current tab")?;
    require(body(s.panes,"fn set_layout(")?,"apply_layout(s,index,layout,None,None,cx)","layout entry lost real dispatch")?;
    let apply=body(s.panes,"fn apply_layout(")?;
    require(apply,"!s.is_primary || s.session_closing.is_some()","layout lost primary/closing admission")?;
    require(apply,"make_peer(s,index,initial_path,initial_bound,initial_home,cx)","layout lost peer construction")?;
    require(apply,"commit_layout(s,index,layout,prepared,","layout bypasses commit")?;
    let implementation=body(s.panes,"fn make_peer(")?;
    let commit=body(s.panes,"fn commit_layout(")?;
    require(commit,"panes.model.commit(layout,prepared)","prepared peers are not committed to the tab")?;
    require(commit,"prepare(s,cx)","layout no longer publishes to peers")?;
    require(body(s.panes,"fn prepare(")?,"tab.panes.shared_layout.set(tab.panes.model.geometry.layout)","shared current layout is not published")?;
    require(commit,"let panes=&mut s.tabs[index].panes;","pane commit lost its current tab owner")?;
    for (needle,reason) in [
        ("PanelLease::acquire()","pane capacity lease is missing"),("DirectoryRuntime::new()","peer has no real directory runtime"),
        ("Browser::new(","peer has no full Browser"),("s.operations.clone()","peers no longer share the operation coordinator"),
        ("sidebar_width:s.tabs[index].panes.sidebar_width.clone()","peer sidebar width is no longer shared"),
        ("shared_layout:s.tabs[index].panes.shared_layout.clone()","peer layout state is no longer shared")] {require(implementation,needle,reason)?;}
    require(body(s.panes,"fn page_shell(")?,"slots.sidebar=super::pane_controls::sidebar(","active page lost its shared resizable sidebar")?;
    let window=body(s.host,"fn open_inner(")?;
    require(window,"DirectoryRuntime::new()","new window has no real directory runtime")?;
    require(window,"Browser::new(","new window has no full Browser")?;
    let host_render=body(s.host.split("impl Render for Host {").nth(1).ok_or("missing Host render")?,"fn render(")?;
    require(host_render,"self.accessible_control(69001,fm_settings::localization::tr(\"新窗口\")","workspace Host lost new-window title control")?;
    require(host_render,"self.accessible_control(69002,fm_settings::localization::tr(\"双栏\")","workspace Host lost split title control")?;
    require(host_render,".child(panel.content.clone())","workspace Host no longer mounts full Browser panels")?;
    let host_commands=body(s.accessibility,"fn accessible_command(")?;
    require(host_commands,"69001=>self.new_window(cx)","new-window Host semantic ID lost execution")?;
    require(host_commands,"69002=>self.split(cx)","split Host semantic ID lost execution")?;
    require(body(s.host,"fn new_window(")?,"open_from_browser(s,false,cx)","Host new-window handler has become a no-op")?;
    Ok(())
}
#[cfg(test)] mod tests {
    use super::*;
    fn baseline() -> Sources<'static> {
        let sources=actual_sources();
        validate(sources).expect("the unchanged production sources must pass before a negative mutation is tested");
        sources
    }
    /// Mutate one live contract inside its owner, rather than an unrelated legacy
    /// copy. A stale replacement or an unexpected duplicate fails the test itself.
    fn changed(source:&str,signature:&str,from:&str,to:&str)->String {
        assert_ne!(from,to,"mutation must change the contract");
        let scope=body(source,signature).unwrap();
        assert_eq!(scope.matches(from).count(),1,"mutation must hit exactly once inside {signature}: {from}");
        let start=scope.as_ptr() as usize-source.as_ptr() as usize+scope.find(from).unwrap();
        let mut result=source.to_owned();result.replace_range(start..start+from.len(),to);
        assert_ne!(result,source,"negative mutation was a no-op");
        result
    }
    fn rejected(sources:Sources<'_>,reason:&str) {
        assert_eq!(validate(sources).expect_err("the wiring mutation must be rejected"),reason,
            "the changed contract must fail its own check, not an earlier stale assertion");
    }
    #[test] fn actual_measured_toolbar_and_workspace_routes_are_valid() { validate(actual_sources()).unwrap(); }
    #[test] fn measured_plan_missing_editable_tool_is_rejected() {
        for key in ["view-menu","filter-menu","new-file-window","split-workspace"] {
            let mut s=baseline();let from=format!("\"{key}\"");
            let replacement=changed(s.plan,"if is_primary {keys.extend(",&from,"\"unavailable-tool\"");
            s.plan=&replacement;rejected(s,"editable command is missing from measured toolbar entries");
        }
    }
    #[test] fn measured_slot_results_cannot_be_bypassed() {
        for (from,to,reason) in [
            ("width:measured_width(key)","width:1.","toolbar slots lost measured command widths"),
            ("fit_slots(&items,","ignored_slots(&items,","configured commands bypass measured overflow planning"),
            ("more_width:measured_width(\"menu\")","more_width:0.","overflow planning lost the measured More button"),
            ("primary:slots.primary.iter()","primary:slots.overflow.iter()","primary toolbar commands bypass fitted slots"),
            ("overflow:slots.overflow.iter()","overflow:slots.primary.iter()","overflow commands bypass fitted slots"),
            ("(keys,plan,slots.more,toolbar)","(keys,plan,false,toolbar)","rendered More visibility differs from fitted slots"),
        ] {
            let mut s=baseline();let replacement=changed(s.plan,"fn measured_plan(",from,to);
            s.plan=&replacement;rejected(s,reason);
        }
    }
    #[test] fn missing_menu_callback_or_enabled_entry_is_rejected() {
        for (signature,from,to,reason) in [
            ("fn main_pane_items(","workspace_host::request_layout(s,next,cx)","cx.notify()","pane layout command lost identity-bound dispatch"),
            ("fn main_more_items(","b.item(68664,","b.item(68665,","new-window menu command is missing"),
            ("fn main_pane_items(","Some(layout==next)","Some(false)","pane layout command lost its primary-host gate or current checkmark"),
            ("fn main_pane_items(","icon,self.is_primary,","icon,false,","pane layout command lost its primary-host gate or current checkmark"),
            ("fn main_pane_items(","(52062,","(52999,","approved pane layout command is missing"),
            ("fn main_pane_items(","(52065,","(52998,","approved pane layout command is missing"),
            ("fn main_view_items(","self.main_view_choices(b,cx,false)","self.main_view_choices(b,cx,true)","Toolbar View lost its five-item menu"),
            ("fn main_context_view_items(","self.main_view_choices(b,cx,true)","self.main_view_choices(b,cx,false)","Context View lost its size submenus"),
            ("fn main_blank_items(","self.main_context_view_items(b,cx)","self.main_view_items(b,cx)","Context View bypasses its own builder"),
            ("fn consume_main_menu(","\"split-workspace\"=>self.main_pane_items(&mut b,cx)","\"split-workspace\"=>self.main_view_items(&mut b,cx)","Split dropdown lost its shared pane commands"),
        ] {
            let mut s=baseline();let replacement=changed(s.menu,signature,from,to);
            s.menu=&replacement;rejected(s,reason);
        }
    }
    #[test] fn frontend_disclosures_and_native_pane_diagrams_are_required() {
        for (signature,from,to,reason) in [
            ("fn main_pane_items(","Icon::PaneLayout(2)","Icon::PaneLayout(1)","pane layout menu lost its matching native diagram"),
            ("fn main_scope_items(","s.scope(scope,cx);","cx.notify();","search scope choice lost its owner"),
        ] {
            let mut s=baseline();let replacement=changed(s.menu,signature,from,to);
            s.menu=&replacement;rejected(s,reason);
        }
        let mut s=baseline();let replacement=changed(s.filter,"fn toggle_instant_folder_filter(",
            "self.tree_tools=false;","self.tree_tools=true;");
        s.filter=&replacement;rejected(s,"advanced disclosure must not retain legacy Tools");
        let mut s=baseline();let replacement=changed(s.main,"impl Render for Browser {",
            "kind == TabKind::Directory && self.advanced_search;",
            "kind == TabKind::Directory && (self.advanced_search || self.tabs[self.active].options.query.is_some());");
        s.main=&replacement;rejected(s,"accepted local queries must not force the advanced editor open");
        let mut s=baseline();let replacement=changed(s.main,"impl Render for Browser {",
            "let show_tree_tools = self.tree_tools && !local_search;","let show_tree_tools = self.tree_tools;");
        s.main=&replacement;rejected(s,"local advanced editing must not mount legacy Tools rows");
        let mut s=baseline();
        let newline=if s.main.contains("\r\n") {"\r\n"} else {"\n"};
        let from=format!("self.tabs[self.active].initial_recursive_depth=None;{newline}        self.tree_tools = false;");
        let to=from.replace("self.tree_tools = false;","self.tree_tools = true;");
        let replacement=changed(s.main,"fn ordinary_view(",&from,&to);
        s.main=&replacement;rejected(s,"ordinary view must fold recursive Tools after a successful transition");
        let mut s=baseline();let replacement=changed(s.search,"fn clear_search_at(",
            "self.tree_tools = false;","self.tree_tools = true;");
        s.search=&replacement;rejected(s,"returning to the directory must fold search and recursive Tools");
        let mut s=baseline();let replacement=changed(s.navigation,"fn render_main_location_navigation(",
            "w, cx, false)","w, cx, true)");
        s.navigation=&replacement;rejected(s,"local advanced editing must reuse location-only navigation");
        let mut s=baseline();let replacement=changed(s.parts,"fn location_navigation_with_sidebar(",
            "path, None, sidebar_width","path, Some(duplicate_query), sidebar_width");
        s.parts=&replacement;rejected(s,"location-only navigation lost the shared chrome row");
        let mut s=baseline();let replacement=changed(s.navigation,"fn render_main_search_scope(",
            "else if filtered {","else if false {");
        s.navigation=&replacement;rejected(s,"folded local editors lost their visible active query indicator");
    }
    #[test] fn detached_sidebar_or_uncommitted_peer_is_rejected() {
        for (from,to,reason) in [
            ("sidebar_width: s.tabs[index].panes.sidebar_width.clone()","sidebar_width: Default::default()","peer sidebar width is no longer shared"),
            ("panes.model.commit(layout, prepared)","ignore_prepared(layout,prepared)","prepared peers are not committed to the tab"),
            ("s.operations.clone()","independent_operation_hub()","peers no longer share the operation coordinator"),
            ("PanelLease::acquire()","unbounded_panel()","pane capacity lease is missing"),
        ] {
            let mut s=baseline();
            let owner = if from.starts_with("panes.model.commit") { "fn commit_layout(" } else { "fn make_peer(" };
            let replacement=changed(s.panes,owner,from,to);
            s.panes=&replacement;rejected(s,reason);
        }
    }
    #[test] fn split_shortcut_must_reach_the_live_owner_cycle() {
        let mut s=baseline();let replacement=changed(s.host,"fn request_split(","super::tab_panes::cycle_layout(s,cx)","cx.notify()");
        s.host=&replacement;rejected(s,"split shortcut lost shared pane-layout cycling");
        for (from,to,reason) in [
            ("set_layout(s,index,next,cx)","cx.notify()","embedded split shortcut no longer reaches its owner tab"),
            ("set_layout(s,s.active,next,cx)","cx.notify()","primary split shortcut no longer reaches the active tab"),
        ] {
            let mut s=baseline();let replacement=changed(s.panes,"fn cycle_layout(",from,to);
            s.panes=&replacement;rejected(s,reason);
        }
    }
    #[test] fn unmounted_toolbar_wrong_shortcut_or_noop_backend_is_rejected() {
        let mut s=baseline();let replacement=changed(s.main,"impl Render for Browser {","let top = self.render_toolbar(","let top = unused_toolbar(");
        s.main=&replacement;rejected(s,"first directory window lost its live toolbar");
        let mut s=baseline();let replacement=changed(s.main,"fn fixed_keys(","\"ctrl-alt-2\", SplitWorkspace","\"ctrl-alt-2\", NewTab");
        s.main=&replacement;rejected(s,"split shortcut or text-input gate changed");
        let mut s=baseline();let replacement=changed(s.host,"fn open_inner(","DirectoryRuntime::new()","no_runtime()");
        s.host=&replacement;rejected(s,"new window has no real directory runtime");
        let mut s=baseline();let replacement=changed(s.accessibility,"fn accessible_command(","69002=>self.split(cx)","69002=>cx.notify()");
        s.accessibility=&replacement;rejected(s,"split Host semantic ID lost execution");
    }
}
