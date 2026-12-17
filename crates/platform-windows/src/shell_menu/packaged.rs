//! Explorer commands registered in a package manifest. Discovery runs alongside
//! the classic inventory in the Shell helper, with a shared collection budget.

use super::{
    Target,
    native::Apartment,
    prepare::Prepared,
    protocol::{ID_FIRST, ID_LAST},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::{
    Management::Deployment::PackageManager,
    Win32::{
        System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{GUID, HSTRING, PCWSTR},
};

const BUDGET: Duration = Duration::from_millis(750);
const WORKERS: usize = 4;
const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 3;
const MAX_CHILDREN: usize = 24;
const MAX_MATCHES: usize = 64;
const CATALOG_LIFETIME: Duration = Duration::from_secs(8);
const MAX_CATALOG_BYTES: usize = 256 * 1024;
static CATALOG: Mutex<Option<RegistrationCatalog>> = Mutex::new(None);

#[derive(Debug, PartialEq, Eq)]
enum SelectionKind {
    Background,
    Drive,
    Directory,
    File(String),
}

fn kind(path: &Path, is_directory: bool) -> SelectionKind {
    if !is_directory {
        SelectionKind::File(
            path.extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
        )
    } else if path.parent().is_none() {
        SelectionKind::Drive
    } else {
        SelectionKind::Directory
    }
}

fn applies(declaration: &str, selected: &SelectionKind) -> bool {
    match selected {
        SelectionKind::Background => declaration == "directory\\background",
        SelectionKind::Drive => declaration == "drive",
        SelectionKind::Directory => matches!(
            declaration,
            "directory" | "folder" | "allfilesystemobjects"
        ),
        SelectionKind::File(extension) => {
            matches!(declaration, "*" | "allfilesystemobjects")
                || declaration
                    .strip_prefix('.')
                    .is_some_and(|registered| registered == extension)
        }
    }
}

struct RegisteredClass {
    clsid: GUID,
    declarations: BTreeSet<String>,
}

impl RegisteredClass {
    fn applies_to(&self, selection: &[SelectionKind]) -> bool {
        selection.iter().all(|kind| self.declarations.iter().any(|entry| applies(entry, kind)))
    }

    fn size(&self) -> usize {
        std::mem::size_of::<Self>() + self.declarations.iter().map(|entry|
            entry.len() + std::mem::size_of::<String>()).sum::<usize>()
    }
}

struct RegistrationCatalog {
    created: Instant,
    // Keep declarations per package. Applicability and titles are always evaluated live.
    classes: Arc<[RegisteredClass]>,
}

fn manifest_classes(xml: &str) -> Vec<RegisteredClass> {
    let Ok(document) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    let mut registered = BTreeMap::<u128, RegisteredClass>::new();
    for extension in document.descendants().filter(|node| {
        node.has_tag_name("Extension")
            && node.attribute("Category") == Some("windows.fileExplorerContextMenus")
    }) {
        for item_type in extension
            .descendants()
            .filter(|node| node.has_tag_name("ItemType"))
        {
            let Some(declaration) = item_type.attribute("Type") else {
                continue;
            };
            for verb in item_type
                .children()
                .filter(|node| node.has_tag_name("Verb"))
            {
                let Some(clsid) = verb
                    .attributes()
                    .find(|attribute| attribute.name().eq_ignore_ascii_case("Clsid"))
                    .and_then(|attribute| {
                        GUID::try_from(attribute.value().trim_matches(['{', '}'])).ok()
                    })
                else {
                    continue;
                };
                registered.entry(clsid.to_u128())
                    .or_insert_with(|| RegisteredClass { clsid, declarations: BTreeSet::new() })
                    .declarations.insert(declaration.to_ascii_lowercase());
            }
        }
    }
    registered.into_values().collect()
}

fn visit_installed(
    selection: &[SelectionKind],
    deadline: Instant,
    closed: &AtomicBool,
    mut found: impl FnMut(GUID),
) {
    let mut registered = BTreeSet::new();
    let mut consider = |entry: &RegisteredClass| {
        if entry.applies_to(selection) && registered.insert(entry.clsid.to_u128()) {
            found(entry.clsid);
        }
        registered.len() < MAX_MATCHES
    };
    let in_budget = || !closed.load(Ordering::Acquire) && Instant::now() < deadline;
    let cached = CATALOG.lock().ok().and_then(|catalog| {
        catalog.as_ref().filter(|entry| entry.created.elapsed() < CATALOG_LIFETIME)
            .map(|entry| entry.classes.clone())
    });
    if let Some(classes) = cached {
        for entry in classes.iter() {
            if !in_budget() || !consider(entry) { break; }
        }
        return;
    }

    let Ok(manager) = PackageManager::new() else {
        return;
    };
    let Ok(packages) = manager.FindPackagesByUserSecurityId(&HSTRING::new()) else {
        return;
    };
    let mut classes = Vec::new();
    let mut retained_bytes = 0;
    let mut cacheable = true;
    for package in packages {
        if !in_budget() { return; }
        let Ok(path) = package.InstalledPath() else {
            continue;
        };
        let path = Path::new(&path.to_os_string()).join("AppxManifest.xml");
        let Ok(file) = File::open(path) else {
            continue;
        };
        let mut xml = String::new();
        if file
            .take((MAX_MANIFEST_BYTES + 1) as u64)
            .read_to_string(&mut xml)
            .is_ok()
            && xml.len() <= MAX_MANIFEST_BYTES
            && xml.contains("windows.fileExplorerContextMenus")
        {
            for entry in manifest_classes(&xml) {
                if !in_budget() || !consider(&entry) { return; }
                if cacheable {
                    retained_bytes += entry.size();
                    if retained_bytes > MAX_CATALOG_BYTES {
                        classes.clear();
                        cacheable = false;
                    } else {
                        classes.push(entry);
                    }
                }
            }
        }
    }
    if cacheable && in_budget() && let Ok(mut catalog) = CATALOG.lock() {
        *catalog = Some(RegistrationCatalog { created: Instant::now(), classes: classes.into() });
    }
}

pub(super) struct Probe {
    received: mpsc::Receiver<(GUID, Entry)>,
    deadline: Instant,
    entries: Vec<(GUID, Entry)>,
}

impl Probe {
    pub(super) fn start(
        prepared: &Prepared,
        target: Target,
        closed: Arc<AtomicBool>,
        progress: Option<(u64,super::early::PreviewSender)>,
    ) -> Option<Self> {
        let selection = if target == Target::DirectoryBackground {
            vec![SelectionKind::Background]
        } else {
            prepared
                .paths
                .iter()
                .map(|path| {
                    let directory = prepared.leases.get(path)?.metadata().ok()?.is_dir();
                    Some(kind(path, directory))
                })
                .collect::<Option<Vec<_>>>()?
        };
        let paths = Arc::new(prepared.paths.clone());
        let (send, received) = mpsc::channel();
        let deadline = Instant::now() + BUDGET;
        std::thread::Builder::new()
            .name("fm-packaged-registration".into())
            .spawn(move || {
                let Ok(_apartment) = Apartment::new() else {
                    return;
                };
                let (announce, headers) = mpsc::channel();
                let announce = progress.is_some().then_some(announce);
                // Only queue class IDs. Each STA owns its own shell array and
            // command objects. A blocked server must not strand the remaining
            // registrations assigned to that worker.
            let (jobs, work) = work_queue();
            let mut active = 0;
            visit_installed(&selection, deadline, &closed, |clsid| {
                if active < WORKERS
                    && start_worker(
                        work.clone(),
                        paths.clone(),
                        send.clone(),
                        closed.clone(),
                        deadline,
                        announce.clone(),
                    )
                    .is_some()
                {
                    active += 1;
                }
                let _ = jobs.send(clsid);
            });
            drop(jobs);
            drop(work);
            drop(send);
                drop(announce);
                if let Some((token, first)) = progress {
                    publish_batch(first, token, headers, &closed, deadline);
                }
            })
            .ok()?;
        Some(Self { received, deadline, entries: Vec::new() })
    }

    pub(super) fn ready(&mut self) -> bool {
        loop {
            match self.received.try_recv() {
                Ok(entry) => self.entries.push(entry),
                Err(mpsc::TryRecvError::Disconnected) => return true,
                Err(mpsc::TryRecvError::Empty) => return Instant::now() >= self.deadline,
            }
        }
    }

    pub(super) fn promote(
        &mut self, batch: &[super::early::Header], menu: HMENU, allocated: &mut u32, commands: &mut Commands,
    ) -> Result<(),String> {
        self.entries.extend(self.received.try_iter());
        for header in batch {
            let index=self.entries.iter().position(|(clsid,_)| clsid.to_u128()==header.class)
                .ok_or("Package command did not complete")?;
            let (clsid, entry)=self.entries.swap_remove(index);
            if !entry.display_item(Some(clsid)).matches_package_header(&header.row) {
                return Err("Package description changed".into());
            }
            commands.insert(menu, clsid, &entry, &mut Vec::new(), allocated);
        }
        Ok(())
    }

    pub(super) fn populate(mut self, menu: HMENU, allocated: &mut u32, commands:&mut Commands) {
        while let Ok(entry) = self
            .received
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
        {
            self.entries.push(entry);
        }
        self.entries.sort_by(|(a, lhs), (b, rhs)| {
            lhs.signature
                .title
                .cmp(&rhs.signature.title)
                .then_with(|| a.to_u128().cmp(&b.to_u128()))
        });
        for (clsid, entry) in self.entries {
            commands.insert(menu, clsid, &entry, &mut Vec::new(), allocated);
        }
    }
}

#[derive(Clone)]
struct Work(Arc<Mutex<mpsc::Receiver<GUID>>>);

fn work_queue() -> (mpsc::Sender<GUID>, Work) {
    let (tx, rx) = mpsc::channel();
    (tx, Work(Arc::new(Mutex::new(rx))))
}

impl Work {
    fn next(&self, deadline: Instant, closed: &AtomicBool) -> Option<GUID> {
        let rx = self.0.lock().ok()?;
        if closed.load(Ordering::Acquire) {
            return None;
        }
        let guid = rx
            .recv_timeout(deadline.checked_duration_since(Instant::now())?)
            .ok()?;
        (!closed.load(Ordering::Acquire) && Instant::now() < deadline).then_some(guid)
    }
}

fn start_worker(
    work: Work,
    paths: Arc<Vec<PathBuf>>,
    results: mpsc::Sender<(GUID, Entry)>,
    closed: Arc<AtomicBool>,
    deadline: Instant,
    announce: Option<mpsc::Sender<super::early::Header>>,
) -> Option<()> {
    std::thread::Builder::new()
        .name("fm-packaged-command".into())
        .spawn(move || {
            let Ok(_apartment) = Apartment::new() else {
                return;
            };
            let Ok(items) = item_array(&paths) else {
                return;
            };
            while let Some(clsid) = work.next(deadline, &closed) {
                let mut remaining = 48;
                if let Ok(root) = create(clsid)
                    && let Some(entry) = describe(&root, &items, 0, deadline, &mut remaining)
                {
                    let header=announce.as_ref().map(|_|entry.header(clsid));
                    // Announcements may only describe entries already delivered to the STA.
                    if results.send((clsid, entry)).is_err() { break; }
                    if let (Some(tx),Some(row))=(&announce,header) {let _=tx.send(row);}
                }
            }
        })
        .ok()?;
    Some(())
}

fn item_array(paths: &[PathBuf]) -> Result<IShellItemArray, String> {
    let pidls = paths
        .iter()
        .map(|path| super::native::Pidl::parse(path))
        .collect::<Result<Vec<_>, _>>()?;
    let pointers: Vec<_> = pidls
        .iter()
        .map(|pidl| pidl.0 as *const Common::ITEMIDLIST)
        .collect();
    unsafe { SHCreateShellItemArrayFromIDLists(&pointers) }.map_err(|error| error.to_string())
}

fn create(clsid: GUID) -> windows::core::Result<IExplorerCommand> {
    unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }
}

#[derive(Clone, PartialEq, Eq)]
struct Signature {
    title: String,
    canonical: Option<GUID>,
}

fn signature(command: &IExplorerCommand, items: &IShellItemArray) -> Option<Signature> {
    let raw = unsafe { command.GetTitle(items) }.ok()?;
    let title = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    let title = title.ok()?.trim().to_owned();
    if title.is_empty() || title.len() > 512 || title.chars().any(char::is_control) {
        return None;
    }
    let canonical = unsafe { command.GetCanonicalName() }
        .ok()
        .filter(|id| id.to_u128() != 0);
    Some(Signature { title, canonical })
}

struct Entry {
    signature: Signature,
    state: u32,
    children: Vec<Entry>,
}

fn children(command: &IExplorerCommand) -> impl Iterator<Item = IExplorerCommand> {
    let enumeration = unsafe { command.EnumSubCommands() }.ok();
    std::iter::from_fn(move || {
        let mut item = [None];
        if unsafe { enumeration.as_ref()?.Next(&mut item, None) }.is_err() {
            return None;
        }
        item[0].take()
    })
    .take(MAX_CHILDREN)
}

fn describe(
    command: &IExplorerCommand,
    items: &IShellItemArray,
    depth: usize,
    deadline: Instant,
    remaining: &mut usize,
) -> Option<Entry> {
    if Instant::now() >= deadline || *remaining == 0 {
        return None;
    }
    *remaining -= 1;
    let flags = unsafe { command.GetFlags() }.ok()?;
    if flags & ECF_ISSEPARATOR.0 as u32 != 0 {
        return None;
    }
    let state = unsafe { command.GetState(items, true) }.ok()?;
    if state & ECS_HIDDEN.0 as u32 != 0 {
        return None;
    }
    let signature = signature(command, items)?;
    let mut entries = Vec::new();
    if flags & ECF_HASSUBCOMMANDS.0 as u32 != 0 {
        if depth == MAX_DEPTH {
            return None;
        }
        for child in children(command) {
            if Instant::now() >= deadline || *remaining == 0 {
                break;
            }
            if let Some(entry) = describe(&child, items, depth + 1, deadline, remaining) {
                entries.push(entry);
            }
        }
        if entries.is_empty() {
            return None;
        }
    }
    Some(Entry {
        signature,
        state,
        children: entries,
    })
}

#[derive(Default)]
pub(super) struct Commands {
    links: BTreeMap<u32, Command>,
    pub(super) submenus: BTreeMap<usize, (GUID, Option<GUID>)>,
}

pub(super) struct Command {
    clsid: GUID,
    route: Vec<Signature>,
}

impl Commands {
    fn insert(
        &mut self,
        menu: HMENU,
        clsid: GUID,
        entry: &Entry,
        route: &mut Vec<Signature>,
        allocated: &mut u32,
    ) {
        if *allocated >= ID_LAST {
            return;
        }
        let title: Vec<_> = entry
            .signature
            .title
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut flags = MF_STRING;
        if entry.state & ECS_DISABLED.0 as u32 != 0 {
            flags |= MF_GRAYED;
        }
        if entry.state & ECS_CHECKED.0 as u32 != 0 {
            flags |= MF_CHECKED;
        }
        route.push(entry.signature.clone());
        if entry.children.is_empty() {
            let id = ID_FIRST + *allocated;
            if unsafe { AppendMenuW(menu, flags, id as usize, PCWSTR(title.as_ptr())) }.is_ok() {
                *allocated += 1;
                self.links.insert(
                    id,
                    Command {
                        clsid,
                        route: route.clone(),
                    },
                );
            }
        } else if let Ok(submenu) = unsafe { CreatePopupMenu() } {
            if unsafe {
                AppendMenuW(
                    menu,
                    flags | MF_POPUP,
                    submenu.0 as usize,
                    PCWSTR(title.as_ptr()),
                )
            }
            .is_ok()
            {
                let canonical = entry.signature.canonical.or_else(|| (route.len() == 1).then_some(clsid));
                self.submenus.insert(submenu.0 as usize, (clsid, canonical));
                for child in &entry.children {
                    self.insert(submenu, clsid, child, route, allocated);
                }
            } else {
                let _ = unsafe { DestroyMenu(submenu) };
            }
        }
        route.pop();
    }

    pub(super) fn get(&self, id: u32) -> Option<&Command> {
        self.links.get(&id)
    }

    pub(super) fn submenu_identity(&self, submenu: HMENU) -> Option<(u128, String)> {
        let &(class, canonical) = self.submenus.get(&(submenu.0 as usize))?;
        Some((class.to_u128(), canonical_verb(canonical.unwrap_or(class))))
    }
}

fn canonical_verb(id: GUID) -> String {
    format!("packaged:{:032x}", id.to_u128())
}

impl Command {
    pub(super) fn class(&self) -> u128 {
        self.clsid.to_u128()
    }
    pub(super) fn verb(&self) -> Option<String> {
        self.route.last()
            .and_then(|step| step.canonical)
            .or_else(|| (self.route.len() == 1).then_some(self.clsid))
            .map(canonical_verb)
    }

    pub(super) fn invoke(&self, paths: &[PathBuf]) -> Result<(), String> {
        let items = item_array(paths)?;
        let mut command = create(self.clsid).map_err(|error| error.to_string())?;
        let mut route = self.route.iter();
        let root = route.next().ok_or("Empty packaged command route")?;
        if signature(&command, &items).as_ref() != Some(root) {
            return Err("Packaged menu command changed".into());
        }
        for expected in route {
            let next = {
                let mut matches = children(&command)
                    .filter(|child| signature(child, &items).as_ref() == Some(expected));
                let next = matches.next().ok_or("Packaged submenu command changed")?;
                if matches.next().is_some() {
                    return Err("Packaged submenu command is ambiguous".into());
                }
                next
            };
            command = next;
        }
        let state = unsafe { command.GetState(&items, true) }.map_err(|error| error.to_string())?;
        if state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 != 0 {
            return Err("Packaged menu command is no longer available".into());
        }
        unsafe { command.Invoke(&items, None::<&IBindCtx>) }.map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_sta_can_finish_the_queue_while_an_earlier_provider_is_still_busy() {
        let (tx, work) = work_queue();
        let worker = work.clone();
        let open = AtomicBool::new(false);
        let until = Instant::now() + Duration::from_secs(5);
        for id in 1..=9 {
            tx.send(GUID::from_u128(id)).unwrap();
        }
        drop(tx);
        // Keep the first worker occupied. Its items 5 and 9 must not be stranded.
        let first = worker.next(until, &open).unwrap();
        let rest: Vec<_> = std::iter::from_fn(|| work.next(until, &open))
            .map(|id| id.to_u128())
            .collect();
        assert_eq!(first.to_u128(), 1);
        assert_eq!(rest, (2..=9).collect::<Vec<_>>());
        assert!(worker.next(until, &open).is_none());
    }

    #[test]
    fn abandoned_or_expired_requests_do_not_begin_another_provider() {
        let (tx, work) = work_queue();
        tx.send(GUID::from_u128(10)).unwrap();
        drop(tx);
        assert!(work.next(Instant::now(), &AtomicBool::new(false)).is_none());
        let until = Instant::now() + Duration::from_secs(5);
        assert!(work.next(until, &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn package_verb_requires_every_selected_item_to_match() {
        let manifest = r#"<Package xmlns:d="urn:desktop"><d:Extension Category="windows.fileExplorerContextMenus">
            <d:FileExplorerContextMenus>
            <d:ItemType Type=".png"><d:Verb Clsid="f1000000-0000-0000-0000-000000000000"/></d:ItemType>
            <d:ItemType Type=".WEBP"><d:Verb Clsid="f1000000-0000-0000-0000-000000000000"/></d:ItemType>
            <d:ItemType Type="Directory\Background"><d:Verb Clsid="f2000000-0000-0000-0000-000000000000"/></d:ItemType>
            </d:FileExplorerContextMenus></d:Extension></Package>"#;
        let files =
            |a: &str, b: &str| [SelectionKind::File(a.into()), SelectionKind::File(b.into())];
        let catalog = manifest_classes(manifest);
        let matches = |selection: &[SelectionKind]| catalog.iter().filter(|entry| entry.applies_to(selection)).count();
        assert_eq!(matches(&files("png", "webp")), 1);
        assert_eq!(matches(&files("png", "zip")), 0);
        assert_eq!(matches(&[SelectionKind::Directory]), 0);
        assert_eq!(matches(&[SelectionKind::Background]), 1);
    }
}
impl Entry {
    fn header(&self, clsid: GUID) -> super::early::Header {
        super::early::Header {
            class: clsid.to_u128(),
            children: self
                .children
                .iter()
                .map(|row| row.display_item(None))
                .collect(),
            row: self.display_item(Some(clsid)),
        }
    }

    fn display_item(&self, class: Option<GUID>) -> super::Item {
        super::Item {
            id: 0,
            label: self.signature.title.clone(),
            enabled: self.state & ECS_DISABLED.0 as u32 == 0,
            checked: self.state & ECS_CHECKED.0 as u32 != 0,
            submenu: !self.children.is_empty(),
            canonical_verb: class.map(|id| canonical_verb(self.signature.canonical.unwrap_or(id))),
            package_class: class.map(|id| id.to_u128().to_be_bytes()),
            separator: false,
            owner_drawn: false,
            owner_drawn_text: false,
            icon: None,
        }
    }
}
fn publish_batch(
    first: super::early::PreviewSender,
    token: u64,
    rows: mpsc::Receiver<super::early::Header>,
    closed: &AtomicBool,
    deadline: Instant,
) {
    let Ok(header) = rows.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
        return;
    };
    // A single fast provider should not wait for the slowest registration.
    // Allow the other warm providers a short interval to join it, then
    // consolidate a cold start into at most two more strictly additive frames.
    let mut batch = vec![header];
    let until = (Instant::now() + Duration::from_millis(14)).min(deadline);
    while let Ok(row) = rows.recv_timeout(until.saturating_duration_since(Instant::now())) {
        batch.push(row);
    }
    first.publish(token, batch, closed);
    let until = (Instant::now() + Duration::from_millis(230)).min(deadline);
    for coalesce in [Duration::from_millis(28), Duration::from_millis(230)] {
        if closed.load(Ordering::Acquire) {
            return;
        }
        let Ok(row) = rows.recv_timeout(until.saturating_duration_since(Instant::now())) else {
            return;
        };
        let mut rest = vec![row];
        let flush = (Instant::now() + coalesce).min(until);
        while let Ok(row) = rows.recv_timeout(flush.saturating_duration_since(Instant::now())) {
            rest.push(row);
        }
        first.publish(token, rest, closed);
    }
}
