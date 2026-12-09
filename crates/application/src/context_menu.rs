//! Pure menu planning/admission. Rendering, selection capture and execution stay in the host.
use fm_contracts::{Ticket, context_menu::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Implementation {
    ExistingRoute,
    ModuleOnly,
    Missing,
    ShellBridge,
}

pub fn implementation(command: MenuCommand) -> Implementation {
    use MenuCommand::*;
    match command {
        Cut | Copy | Paste | Recycle | Rename | Open | OpenWith | CopyPath | Terminal | MoveTo
        | Properties => Implementation::ExistingRoute,
        CreateShortcut | Bookmark | Collect | Tags | LockOwners => Implementation::ModuleOnly,
        MoreOptions => Implementation::ShellBridge,
        SelectSameType | InvertSelection | Compress | Extract => {
            Implementation::Missing
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    QueryRequired,
    HostNotImplemented,
    PlatformUnsupported,
    QueryFailed,
    QueryPartial,
    Busy,
    TimedOut,
}
/// Only the real Shell host may report NativeMenu/InlinePlainRows. Registry inventory
/// cannot produce either capability. All variants describe the current menu session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellBridge {
    Unavailable(Unavailable),
    NativeMenu,
    InlinePlainRows,
}

impl Default for ShellBridge {
    fn default() -> Self {
        Self::Unavailable(Unavailable::HostNotImplemented)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellShape {
    NotQueried,
    PlainRows,
    NeedsNative,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellPlacement {
    Unavailable,
    MoreOptions,
    Direct,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    None,
    Unavailable(Unavailable),
    NativeHostOnly,
    NativeRenderingRequired,
    QueryRequired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellPlan {
    pub requested: ThirdPartyMode,
    pub effective: ShellPlacement,
    pub fallback: Fallback,
}
pub fn shell_plan(requested: ThirdPartyMode, bridge: ShellBridge, shape: ShellShape) -> ShellPlan {
    let (effective, fallback) = match (requested, bridge, shape) {
        (_, ShellBridge::Unavailable(reason), _) => {
            (ShellPlacement::Unavailable, Fallback::Unavailable(reason))
        }
        (ThirdPartyMode::MoreOptions, _, _) => (ShellPlacement::MoreOptions, Fallback::None),
        (_, ShellBridge::NativeMenu, _) => (ShellPlacement::MoreOptions, Fallback::NativeHostOnly),
        (_, ShellBridge::InlinePlainRows, ShellShape::PlainRows) => {
            (ShellPlacement::Direct, Fallback::None)
        }
        (_, ShellBridge::InlinePlainRows, ShellShape::NeedsNative) => (
            ShellPlacement::MoreOptions,
            Fallback::NativeRenderingRequired,
        ),
        (_, ShellBridge::InlinePlainRows, ShellShape::NotQueried) => {
            (ShellPlacement::MoreOptions, Fallback::QueryRequired)
        }
    };
    ShellPlan {
        requested,
        effective,
        fallback,
    }
}

/// Host supplies the originating panel, authoritative directory/search ticket, view
/// revision, selection epoch and unique menu generation. A row change, right-click
/// target change, filter, panel switch or reopen must invalidate the captured binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub owner: u64,
    pub ticket: Ticket,
    pub revision: u64,
    pub query_generation: u64,
    pub selection_epoch: u64,
    pub menu_generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context {
    pub binding: Binding,
    pub selected: usize,
    pub selected_directories: usize,
    pub selected_unavailable: bool,
    pub selection_pending: bool,
    pub destination_ready: bool,
    pub clipboard_available: bool,
    pub mutation_blocked: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disabled {
    SelectionPending,
    SelectionUnavailable,
    SelectItems,
    SelectOne,
    FilesOnly,
    DirectoriesOnly,
    NoDestination,
    NoClipboard,
    MutationBlocked,
    ModuleNotConnected,
    NotImplemented,
    ShellUnavailable(Unavailable),
    StaleContext,
    HostRejected,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub spec: &'static MenuSpec,
    pub implementation: Implementation,
    pub disabled: Option<Disabled>,
}

fn disabled(command: MenuCommand, c: Context, bridge: ShellBridge, connected: &[MenuCommand]) -> Option<Disabled> {
    use MenuCommand::*;
    let route = if connected.contains(&command) { Implementation::ExistingRoute } else { implementation(command) };
    match route {
        Implementation::ModuleOnly => return Some(Disabled::ModuleNotConnected),
        Implementation::Missing => return Some(Disabled::NotImplemented),
        Implementation::ShellBridge => {
            if let ShellBridge::Unavailable(reason) = bridge {
                return Some(Disabled::ShellUnavailable(reason));
            }
        }
        _ => {}
    }
    if c.selection_pending {
        return Some(Disabled::SelectionPending);
    }
    if command == Paste {
        return if c.mutation_blocked {
            Some(Disabled::MutationBlocked)
        } else if !c.destination_ready {
            Some(Disabled::NoDestination)
        } else if !c.clipboard_available {
            Some(Disabled::NoClipboard)
        } else {
            None
        };
    }
    if c.selected == 0 {
        return Some(Disabled::SelectItems);
    }
    if c.selected_unavailable {
        return Some(Disabled::SelectionUnavailable);
    }
    if matches!(command, Open | OpenWith | Terminal | Properties) && c.selected != 1 {
        return Some(Disabled::SelectOne);
    }
    if command == OpenWith && c.selected_directories != 0 {
        return Some(Disabled::FilesOnly);
    }
    if command == Bookmark {
        if c.selected != 1 { return Some(Disabled::SelectOne); }
    }
    // An arbitrary Shell verb has unknown side effects. Never bypass blocked history.
    if matches!(command, Cut | Recycle | Rename | MoreOptions | MoveTo) && c.mutation_blocked {
        return Some(Disabled::MutationBlocked);
    }
    None
}

#[derive(Clone, Debug)]
pub struct MenuModel {
    pub rows: Vec<Row>,
    pub shell: ShellPlan,
    captured: Context,
    connected: Vec<MenuCommand>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    /// Route through the existing shared admission and identity-capture path, never
    /// by synthesizing key events or invoking a system verb from a display label.
    ExistingKey(&'static str),
    NativeMenu,
}
impl MenuModel {
    pub fn new(
        context: Context,
        requested: ThirdPartyMode,
        bridge: ShellBridge,
        shape: ShellShape,
    ) -> Self {
        Self {
            rows: MENU_COMMANDS
                .iter()
                .map(|spec| Row {
                    spec,
                    implementation: implementation(spec.command),
                    disabled: disabled(spec.command, context, bridge, &[]),
                })
                .collect(),
            shell: shell_plan(requested, bridge, shape),
            captured: context,
            connected: Vec::new(),
        }
    }
    /// Opt in only when a real host tag editor routes through captured identity
    /// commands. Existing desktop callers remain disabled until they connect it.
    pub fn with_tag_editor(self) -> Self { self.connect(MenuCommand::Tags) }
    /// Enable only the concrete bookmark adapter and, for directory views, the
    /// existing actor-captured collection adapter. This never promotes stubs.
    pub fn with_organization(self, collection_connected: bool) -> Self {
        let model = self.connect(MenuCommand::Bookmark);
        if collection_connected { model.connect(MenuCommand::Collect) } else { model }
    }
    pub fn with_lock_owners(self) -> Self { self.connect(MenuCommand::LockOwners) }
    fn connect(mut self, command: MenuCommand) -> Self {
        if !self.connected.contains(&command) { self.connected.push(command); }
        if let Some(row) = self.rows.iter_mut().find(|r| r.spec.command == command) {
            row.implementation = Implementation::ExistingRoute;
            row.disabled = disabled(command, self.captured, ShellBridge::default(), &self.connected);
        }
        self
    }
    /// Recheck binding AND live conditions on activation. The caller must also apply
    /// existing ui_catalog/coordinator admission; this model grants no write authority.
    pub fn admit(
        &self,
        command: MenuCommand,
        current: Context,
        bridge: ShellBridge,
        host_admits: bool,
    ) -> Result<Dispatch, Disabled> {
        if current.binding != self.captured.binding {
            return Err(Disabled::StaleContext);
        }
        if let Some(reason) = self
            .rows
            .iter()
            .find(|r| r.spec.command == command)
            .and_then(|r| r.disabled)
        {
            return Err(reason);
        }
        if let Some(reason) = disabled(command, current, bridge, &self.connected) {
            return Err(reason);
        }
        if !host_admits {
            return Err(Disabled::HostRejected);
        }
        Ok(if command == MenuCommand::MoreOptions {
            Dispatch::NativeMenu
        } else {
            Dispatch::ExistingKey(command.spec().key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context() -> Context {
        Context {
            binding: Binding {
                owner: 1,
                ticket: Ticket {
                    session: 2,
                    lane: fm_contracts::Lane::Directory,
                    generation: 3,
                },
                revision: 4,
                query_generation: 7,
                selection_epoch: 5,
                menu_generation: 6,
            },
            selected: 1,
            selected_directories: 0,
            selected_unavailable: false,
            selection_pending: false,
            destination_ready: true,
            clipboard_available: true,
            mutation_blocked: false,
        }
    }
    #[test]
    fn move_target_uses_existing_route_and_rejects_stale_selection() {
        let mut c = context();
        c.selected = 2;
        let model = MenuModel::new(c, ThirdPartyMode::Direct, ShellBridge::default(), ShellShape::PlainRows);
        assert_eq!(model.admit(MenuCommand::MoveTo, c, ShellBridge::default(), true), Ok(Dispatch::ExistingKey("move-target")));
        let mut stale = c;
        stale.binding.selection_epoch += 1;
        assert_eq!(model.admit(MenuCommand::MoveTo, stale, ShellBridge::default(), true), Err(Disabled::StaleContext));
    }
    #[test]
    fn move_target_respects_blocked_history_and_pending_selection() {
        let mut c = context();
        c.mutation_blocked = true;
        let model = MenuModel::new(c, ThirdPartyMode::Direct, ShellBridge::default(), ShellShape::PlainRows);
        assert_eq!(model.admit(MenuCommand::MoveTo, c, ShellBridge::default(), true), Err(Disabled::MutationBlocked));
        c.mutation_blocked = false;
        c.selection_pending = true;
        let model = MenuModel::new(c, ThirdPartyMode::Direct, ShellBridge::default(), ShellShape::PlainRows);
        assert_eq!(model.admit(MenuCommand::MoveTo, c, ShellBridge::default(), true), Err(Disabled::SelectionPending));
    }
    #[test]
    fn context_menu_never_promotes_inventory_or_module_to_executable() {
        let c = context();
        let model = MenuModel::new(
            c,
            ThirdPartyMode::Direct,
            ShellBridge::default(),
            ShellShape::PlainRows,
        );
        assert_eq!(model.shell.effective, ShellPlacement::Unavailable);
        for command in [
            MenuCommand::CreateShortcut,
            MenuCommand::Bookmark,
            MenuCommand::Collect,
        ] {
            assert_eq!(
                model.admit(command, c, ShellBridge::default(), true),
                Err(Disabled::ModuleNotConnected)
            );
        }
        assert_eq!(
            model.admit(MenuCommand::Copy, c, ShellBridge::default(), true),
            Ok(Dispatch::ExistingKey("clipboard-copy"))
        );
        assert_eq!(
            model.admit(MenuCommand::MoreOptions, c, ShellBridge::default(), true),
            Err(Disabled::ShellUnavailable(Unavailable::HostNotImplemented))
        );
    }
    #[test]
    fn context_menu_organization_requires_real_adapter_and_one_file_or_folder() {
        let mut c = context(); c.selected_directories = 1;
        let model = MenuModel::new(c, ThirdPartyMode::MoreOptions, ShellBridge::default(), ShellShape::NotQueried)
            .with_tag_editor().with_organization(true);
        for command in [MenuCommand::Bookmark, MenuCommand::Collect] {
            assert_eq!(model.admit(command,c,ShellBridge::default(),true),Ok(Dispatch::ExistingKey(command.spec().key)));
            assert_eq!(model.admit(command,c,ShellBridge::default(),false),Err(Disabled::HostRejected));
            let mut stale=c;stale.binding.selection_epoch+=1;
            assert_eq!(model.admit(command,stale,ShellBridge::default(),true),Err(Disabled::StaleContext));
            let mut pending=c;pending.selection_pending=true;
            assert_eq!(model.admit(command,pending,ShellBridge::default(),true),Err(Disabled::SelectionPending));
        }
        let mut file=c;file.selected_directories=0;
        let file_model=MenuModel::new(file,ThirdPartyMode::MoreOptions,ShellBridge::default(),ShellShape::NotQueried).with_organization(false);
        assert_eq!(file_model.admit(MenuCommand::Bookmark,file,ShellBridge::default(),true),Ok(Dispatch::ExistingKey("bookmark-selection")));
        let mut unavailable=file;unavailable.selected_unavailable=true;
        assert_eq!(file_model.admit(MenuCommand::Bookmark,unavailable,ShellBridge::default(),true),Err(Disabled::SelectionUnavailable));
        let mut changed=file;changed.binding.query_generation+=1;
        assert_eq!(file_model.admit(MenuCommand::Bookmark,changed,ShellBridge::default(),true),Err(Disabled::StaleContext));
        let mut multi=c;multi.selected=2;
        assert_eq!(model.admit(MenuCommand::Bookmark,multi,ShellBridge::default(),true),Err(Disabled::SelectOne));
        assert_eq!(model.admit(MenuCommand::Collect,multi,ShellBridge::default(),true),Ok(Dispatch::ExistingKey("collect-selection")));
        let search=MenuModel::new(c,ThirdPartyMode::MoreOptions,ShellBridge::default(),ShellShape::NotQueried).with_organization(false);
        assert_eq!(search.admit(MenuCommand::Collect,c,ShellBridge::default(),true),Err(Disabled::ModuleNotConnected));
        for missing in [MenuCommand::CreateShortcut,MenuCommand::SelectSameType,MenuCommand::InvertSelection,MenuCommand::Compress,MenuCommand::Extract,MenuCommand::LockOwners] {
            assert!(model.admit(missing,c,ShellBridge::default(),true).is_err());
        }
    }
    #[test]
    fn quick_access_file_roundtrip_follows_same_identity_and_rejects_replacement() {
        let root=std::env::temp_dir().join(format!("fm-quick-access-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let path=root.join("original.ini");std::fs::write(&path,b"[owned]\nkey=value\n").unwrap();
        let file=fm_platform_windows::locate(&path).unwrap();
        let mut preferences=fm_settings::Preferences::default();
        let add=||fm_settings::bookmarks::Command::Add {directory:file.clone(),label:"original.ini".into()};
        let first=preferences.bookmark_command(add()).unwrap();
        assert_eq!(preferences.bookmark_command(add()).unwrap(),first);
        let decoded:fm_settings::Preferences=serde_json::from_slice(&serde_json::to_vec(&preferences).unwrap()).unwrap();
        assert_eq!(decoded.navigation.pins.len(),1);decoded.validate().unwrap();
        let saved=decoded.navigation.pins[0].location().unwrap().clone();assert_eq!(saved,file);
        // Hold the old inode at a different path so a replacement cannot reuse it.
        let moved=root.join("renamed.ini");std::fs::rename(&path,&moved).unwrap();
        let destination=fm_platform_windows::locate(&moved).unwrap();assert_eq!(destination.id,file.id);
        let change=crate::LocationChange{source:file.clone(),destination:Some(destination.clone())};
        assert_eq!(crate::resolve_root(saved.clone(),&[change]).unwrap(),destination);
        std::fs::write(&path,b"replacement").unwrap();
        assert_ne!(fm_platform_windows::locate(&path).unwrap().id,file.id);
        assert!(crate::resolve_root(saved,&[]).is_err());
        assert_eq!(std::fs::read(moved).unwrap(),b"[owned]\nkey=value\n");
    }
    #[test]
    fn context_menu_direct_mode_degrades_without_losing_saved_preference() {
        for (bridge, shape, expected) in [
            (
                ShellBridge::NativeMenu,
                ShellShape::PlainRows,
                Fallback::NativeHostOnly,
            ),
            (
                ShellBridge::InlinePlainRows,
                ShellShape::NeedsNative,
                Fallback::NativeRenderingRequired,
            ),
            (
                ShellBridge::InlinePlainRows,
                ShellShape::NotQueried,
                Fallback::QueryRequired,
            ),
        ] {
            let plan = shell_plan(ThirdPartyMode::Direct, bridge, shape);
            assert_eq!(plan.requested, ThirdPartyMode::Direct);
            assert_eq!(plan.effective, ShellPlacement::MoreOptions);
            assert_eq!(plan.fallback, expected);
        }
        assert_eq!(
            shell_plan(
                ThirdPartyMode::Direct,
                ShellBridge::InlinePlainRows,
                ShellShape::PlainRows
            )
            .effective,
            ShellPlacement::Direct
        );
        assert_eq!(
            shell_plan(
                ThirdPartyMode::MoreOptions,
                ShellBridge::InlinePlainRows,
                ShellShape::PlainRows
            )
            .effective,
            ShellPlacement::MoreOptions
        );
        for reason in [
            Unavailable::QueryFailed,
            Unavailable::QueryPartial,
            Unavailable::Busy,
            Unavailable::TimedOut,
            Unavailable::PlatformUnsupported,
        ] {
            assert_eq!(
                shell_plan(
                    ThirdPartyMode::Direct,
                    ShellBridge::Unavailable(reason),
                    ShellShape::PlainRows
                )
                .fallback,
                Fallback::Unavailable(reason)
            );
        }
    }
    #[test]
    fn context_menu_rejects_every_stale_panel_view_selection_and_menu_binding() {
        let c = context();
        let model = MenuModel::new(
            c,
            ThirdPartyMode::MoreOptions,
            ShellBridge::default(),
            ShellShape::NotQueried,
        );
        for n in 0..8 {
            let mut changed = c;
            match n {
                0 => changed.binding.owner += 1,
                1 => changed.binding.ticket.session += 1,
                2 => changed.binding.ticket.generation += 1,
                3 => changed.binding.revision += 1,
                4 => changed.binding.selection_epoch += 1,
                5 => changed.binding.menu_generation += 1,
                6 => changed.binding.ticket.lane = fm_contracts::Lane::Query,
                _ => changed.binding.query_generation += 1,
            }
            assert_eq!(
                model.admit(MenuCommand::Copy, changed, ShellBridge::default(), true),
                Err(Disabled::StaleContext)
            );
        }
    }
    #[test]
    fn context_menu_rechecks_live_admission_and_selection_constraints() {
        let c = context();
        let model = MenuModel::new(
            c,
            ThirdPartyMode::MoreOptions,
            ShellBridge::NativeMenu,
            ShellShape::NotQueried,
        );
        let mut changed = c;
        changed.mutation_blocked = true;
        for command in [
            MenuCommand::Paste,
            MenuCommand::Recycle,
            MenuCommand::MoreOptions,
        ] {
            assert_eq!(
                model.admit(command, changed, ShellBridge::NativeMenu, true),
                Err(Disabled::MutationBlocked)
            );
        }
        changed = c;
        changed.selected = 2;
        assert_eq!(
            model.admit(MenuCommand::Open, changed, ShellBridge::NativeMenu, true),
            Err(Disabled::SelectOne)
        );
        changed = c;
        changed.selected_directories = 1;
        assert_eq!(
            model.admit(
                MenuCommand::OpenWith,
                changed,
                ShellBridge::NativeMenu,
                true
            ),
            Err(Disabled::FilesOnly)
        );
        changed = c;
        changed.selection_pending = true;
        assert_eq!(
            model.admit(MenuCommand::Copy, changed, ShellBridge::NativeMenu, true),
            Err(Disabled::SelectionPending)
        );
        changed = c;
        changed.clipboard_available = false;
        assert_eq!(
            model.admit(MenuCommand::Paste, changed, ShellBridge::NativeMenu, true),
            Err(Disabled::NoClipboard)
        );
        assert_eq!(
            model.admit(MenuCommand::Copy, c, ShellBridge::NativeMenu, false),
            Err(Disabled::HostRejected)
        );
        assert_eq!(
            model.admit(
                MenuCommand::MoreOptions,
                c,
                ShellBridge::Unavailable(Unavailable::TimedOut),
                true
            ),
            Err(Disabled::ShellUnavailable(Unavailable::TimedOut))
        );
    }
}
