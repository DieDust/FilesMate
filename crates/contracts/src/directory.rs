use crate::*;
/// Directory entry identity. Distinct hard links to the same FileId have distinct RowIds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct RowId(pub i64);
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Type,
    Created,
    Tags,
    Extension,
    Attributes,
    Accessed,
    Location,
    FullPath,
    NameLength,
    ReadOnly,
    Compressed,
    FolderName,
    PathLength,
    Hidden,
    System,
    ArchiveFlag,
    Encrypted,
}
impl SortKey {
    /// Stable field IDs shared with SortColumn and filter_sort_management.
    /// Order here is the default six fields followed by optional fields.
    pub const ALL: [Self; 20] = [Self::Name, Self::Modified, Self::Type, Self::Size,
        Self::Created, Self::Tags, Self::Extension, Self::Attributes,
        Self::Accessed, Self::Location, Self::FullPath, Self::NameLength, Self::ReadOnly, Self::Compressed,
        Self::FolderName, Self::PathLength, Self::Hidden, Self::System, Self::ArchiveFlag, Self::Encrypted];
    pub const fn id(self) -> &'static str {
        match self {
            Self::Name => "name", Self::Modified => "modified", Self::Type => "type",
            Self::Size => "size", Self::Created => "created", Self::Tags => "tags",
            Self::Extension => "extension", Self::Attributes => "attributes",
            Self::Accessed => "accessed", Self::Location => "location", Self::FullPath => "path",
            Self::NameLength => "name_length", Self::ReadOnly => "read_only", Self::Compressed => "compressed",
            Self::FolderName => "folder_name",
            Self::PathLength => "path_length",
            Self::Hidden => "hidden",
            Self::System => "system",
            Self::ArchiveFlag => "archive_flag",
            Self::Encrypted => "encrypted",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> { Self::ALL.into_iter().find(|key| key.id() == id) }
    pub const fn attribute_mask(self) -> Option<u32> {
        match self {
            Self::ReadOnly => Some(0x0001),
            Self::Hidden => Some(0x0002),
            Self::System => Some(0x0004),
            Self::ArchiveFlag => Some(0x0020),
            Self::Compressed => Some(0x0800),
            Self::Encrypted => Some(0x4000),
            _ => None,
        }
    }
    /// Supplemental values share the existing bounded verification/cache path.
    /// A sort change never resets metadata or retries terminal failures.
    pub const fn requires_exact_metadata(self) -> bool {
        matches!(self, Self::Size | Self::Modified | Self::Created | Self::Accessed | Self::Attributes)
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum EntryGrouping {
    #[default]
    FoldersFirst,
    Mixed,
    FilesFirst,
}
/// Transient proof captured from a verified indexed result; never restored from settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDirectoryScope {pub directory:LocatedFile,pub authority_epoch:u64,pub source_key:String,pub source_revision:u64}

pub const DOCUMENT_CANDIDATE_LIMIT: usize = 4_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewOptions {
    /// Windows FILE_ATTRIBUTE_HIDDEN visibility; independent of hidden search identities.
    /// Missing values preserve the legacy all-entry projection.
    #[serde(default = "default_show_hidden")]
    pub show_hidden: bool,
    pub sort: SortKey,
    pub descending: bool,
    #[serde(default)]
    pub grouping: EntryGrouping,
    pub filter: String,
    /// M1 name query remains limited to immediate children, paged by MAX_PAGE.
    pub query: Option<String>,
    /// Explicit root-bounded local traversal, not an index or a global query.
    #[serde(default)]
    pub query_subtree: bool,
    #[serde(skip)] pub index_directory:Option<IndexDirectoryScope>,
    #[serde(default)]
    pub search: Option<SearchSnapshot>,
    /// The on-demand document reader needs candidates for a full result page.
    /// This request option is local to the query actor.
    #[serde(skip)]
    pub document_candidates: bool,
    /// The full filename search tab visits every match in the indexed scope.
    #[serde(skip)]
    pub full_filename_results: bool,
    pub query_offset: usize,
    #[serde(default)]
    pub query_case: bool,
    #[serde(default)]
    pub query_path: bool,
    #[serde(default)]
    pub query_regex: bool,
    #[serde(default)]
    pub query_extended: bool,
    /// Optional picker file-type glob filter (e.g. `["*.pdf"]`, `["*.png", "*.jpg"]`).
    /// Directories always remain visible; empty means show all files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_file_patterns: Vec<String>,
}
fn default_show_hidden() -> bool { true }
impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            show_hidden: true,
            sort: SortKey::Name,
            descending: false,
            grouping: EntryGrouping::FoldersFirst,
            filter: String::new(),
            query: None,
            query_subtree: false,
            index_directory:None,
            search: None,
            document_candidates: false,
            full_filename_results: false,
            query_offset: 0,
            query_case: false,
            query_path: false,
            query_regex: false,
            query_extended: false,
            allowed_file_patterns: Vec::new(),
        }
    }
}

/// Match a filename against Windows file-dialog glob patterns (case-insensitive).
/// Directories (`is_dir == true`) always match so users can browse subfolders.
pub fn matches_allowed_file_patterns(is_dir: bool, name: &str, patterns: &[String]) -> bool {
    if is_dir || patterns.is_empty() {
        return true;
    }
    let lower = name.to_lowercase();
    patterns.iter().any(|raw| glob_match_ci(&lower, raw))
}

/// Match a pre-lowercased filename against a single glob pattern (`*` and `?`).
pub fn glob_match_ci(lower_name: &str, raw_pattern: &str) -> bool {
    let pat = raw_pattern.trim().to_lowercase();
    if pat.is_empty() || pat == "*" || pat == "*.*" {
        return true;
    }
    if let Some(ext) = pat.strip_prefix("*.") {
        if !ext.contains(['*', '?']) {
            return lower_name.ends_with(&format!(".{ext}"));
        }
    }
    let p: Vec<char> = pat.chars().collect();
    let s: Vec<char> = lower_name.chars().collect();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star_p, mut star_s) = (None::<usize>, 0usize);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_s = si;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_s += 1;
            si = star_s;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Expansion {
    One,
    Depth(u16),
    All,
    Collapse,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectoryRow {
    pub id: RowId,
    pub entry: Entry,
    pub depth: u32,
    pub expanded: bool,
    pub selected: bool,
    pub available: bool,
    pub state: LoadState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_lines: Option<TreeLines>,
}

/// Rails that continue below this row, using the depth of their parent folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TreeLines {
    continuations: [u64; 2],
    pub children: bool,
}
impl TreeLines {
    pub const MAX_DEPTH: u32 = 128;

    pub fn new(continuations: u128, children: bool) -> Self {
        Self { continuations: [continuations as u64, (continuations >> 64) as u64], children }
    }

    pub fn continues_at(self, level: u32) -> bool {
        self.continuations.get((level / 64) as usize)
            .is_some_and(|bits| bits & (1 << (level % 64)) != 0)
    }
}
/// Membership completeness and exact metadata completeness are separate.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct MetadataStatus { pub pending: usize, pub failed: usize }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RowMetadata {
    pub row: RowId,
    pub expected: LocatedFile,
    pub entry: Entry,
    pub available: bool,
    pub state: LoadState,
}
/// Actor-owned totals for the complete selection, independent of viewport pages.
/// Folder identities are capped at 64, matching the explicit measurement budget.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SelectionSize {
    pub bytes: u64,
    pub files: usize,
    pub unknown_files: usize,
    pub folders: usize,
    pub folder_ids: Vec<FileId>,
    pub overflow: bool,
}
impl SelectionSize {
    /// The footer may use the same ordinary-file length shown by the list.
    /// This does not give a snapshot identity, permission to measure folders,
    /// or authority for a file operation.
    pub fn has_display_size(details: &EntryDetails, available: bool, is_link: bool) -> bool {
        available && !is_link && (details.verification.verified()
            || (details.verification.pending() && details.attributes.is_some_and(|a| a & 0x410 == 0)))
    }
    pub fn unknown(count: usize) -> Self { Self { unknown_files: count, ..Self::default() } }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ViewSummary {
    /// Nonzero only for one live directory panel; zero disables cross-ticket cache reuse.
    #[serde(default)]
    pub cache_epoch: u64,
    /// Changes only for explicit selection commands, independently of row ordering.
    #[serde(default)]
    pub selection_revision: u64,
    /// User view-state changes; background scans do not require a session save.
    #[serde(default)]
    pub memory_revision: u64,
    /// Bounded actor snapshots of previously requested pages, committed with this view.
    #[serde(default)]
    pub cached_rows: Vec<(usize, DirectoryRow)>,
    #[serde(default)]
    pub metadata: MetadataStatus,
    #[serde(default)]
    pub selection_size: SelectionSize,
    pub ticket: Ticket,
    pub revision: u64,
    pub query_generation: u64,
    pub root: RowId,
    pub root_file: Option<LocatedFile>,
    pub rows: usize,
    pub total: usize,
    pub selected: usize,
    pub state: LoadState,
    pub issues: usize,
    pub unknown: usize,
    pub anchor_index: usize,
    pub preview_changed: bool,
    pub primary: Option<(RowId, Entry)>,
    pub primary_index: Option<usize>,
}
impl ViewSummary {
    /// Commit pages atomically with their projection. Selection-only updates keep
    /// in-flight pages and cached content; a new projection never reuses stale indices.
    pub fn update_cached_rows(&self, previous: Option<&Self>, cache: &mut std::collections::BTreeMap<usize, DirectoryRow>) -> bool {
        let changed = self.prepare_row_cache(previous, cache);
        cache.extend(self.cached_rows.iter().cloned());
        changed
    }

    /// The desktop owns the incoming rows and can move them into its live cache.
    /// Only the delivered indices are needed later for selection freshness.
    pub fn take_cached_rows(&mut self, previous: Option<&Self>, cache: &mut std::collections::BTreeMap<usize, DirectoryRow>) -> (bool, Vec<usize>) {
        let changed = self.prepare_row_cache(previous, cache);
        let mut indices = Vec::with_capacity(self.cached_rows.len());
        for (index, row) in std::mem::take(&mut self.cached_rows) {
            cache.insert(index, row);
            indices.push(index);
        }
        (changed, indices)
    }

    fn prepare_row_cache(&self, previous: Option<&Self>, cache: &mut std::collections::BTreeMap<usize, DirectoryRow>) -> bool {
        let changed = previous.is_none_or(|v| {
            let verified_refresh = self.cache_epoch != 0 && self.cache_epoch == v.cache_epoch
                && self.ticket.session == v.ticket.session && self.ticket.lane == v.ticket.lane
                && self.ticket.generation > v.ticket.generation
                && self.root_file.is_some() && self.root_file == v.root_file;
            (v.ticket != self.ticket && !verified_refresh) || v.cache_epoch != self.cache_epoch
                || v.revision != self.revision || v.query_generation != self.query_generation
                || v.root != self.root || v.root_file != self.root_file
        });
        if changed { cache.clear(); }
        changed
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DirectoryProblemKind { Metadata, Enumeration }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectoryProblem { pub path: std::path::PathBuf, pub kind: DirectoryProblemKind, pub reason: String }
/// Read-only catalog observation; it never authorizes a file operation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectoryDiagnostics {
    pub scope: std::path::PathBuf,
    pub files: usize,
    pub folders: usize,
    pub metadata: MetadataStatus,
    pub enumeration_failures: usize,
    pub problems: Vec<DirectoryProblem>,
    pub truncated: bool,
}
/// Cheap operation progress, bound to the last published exact projection.
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub struct DirectoryScanProgress {
 pub ticket:Ticket,pub revision:u64,pub query_generation:u64,pub memory_revision:u64,
 pub scan_epoch:u64,pub completed_directories:u64,
}
impl DirectoryScanProgress {
 pub fn matches(&self,v:&ViewSummary)->bool{
  self.ticket==v.ticket&&self.revision==v.revision&&self.query_generation==v.query_generation
   &&self.memory_revision==v.memory_revision&&matches!(v.state,LoadState::Loading)
 }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DirectoryUpdate {
    ScanProgress(DirectoryScanProgress),
    Diagnostics { ticket: Ticket, revision: u64, query_generation: u64, request: u64, report: Result<DirectoryDiagnostics, String> },
    OrderingPending { ticket: Ticket, query_generation: u64 },
    /// Same projection: only matching rows/primary information may be patched.
    Metadata {
        ticket: Ticket,
        revision: u64,
        query_generation: u64,
        rows: Vec<RowMetadata>,
        status: MetadataStatus,
        #[serde(default)]
        selection_size: SelectionSize,
    },
    /// A bounded page request was not queued; the UI may retry that page.
    PageDeferred { ticket: Ticket, revision: u64, start: usize },
    IndexBackend {
        ticket: Ticket,
        mode: String,
        reason: String,
        volume: String,
    },
    View(ViewSummary),
    Page {
        ticket: Ticket,
        revision: u64,
        query_generation: u64,
        start: usize,
        rows: Vec<DirectoryRow>,
    },
    /// A bounded, identity-checked first page from the same in-flight native scan.
    /// `total_seen` is provisional until the authoritative Catalog View replaces it.
    ProvisionalRows {
        /// Zero denotes an older sender; it cannot authorize temporary selection.
        #[serde(default)]
        provisional_epoch: u64,
        ticket: Ticket,
        revision: u64,
        query_generation: u64,
        root: LocatedFile,
        rows: Vec<DirectoryRow>,
        total_seen: usize,
    },
    MemoryCaptured {
        ticket: Ticket,
        revision: u64,
        request: u64,
        result: Result<ViewMemory, String>,
    },
    MemoryRestored {
        ticket: Ticket,
        request: u64,
        result: Result<MemoryRestoreSummary, String>,
    },
    Captured {
        ticket: Ticket,
        request: u64,
        result: Result<Vec<LocatedFile>, String>,
    },
    Details {
        ticket: Ticket,
        text: String,
    },
    Rejected {
        ticket: Ticket,
        revision: u64,
        query_generation: u64,
        message: String,
    },
    Error {
        ticket: Ticket,
        message: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionMode { Replace, Add, Toggle }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SelectionCommand {
    One {
        row: RowId,
        toggle: bool,
    },
    Index {
        index: usize,
        toggle: bool,
    },
    Range {
        start: usize,
        end: usize,
        additive: bool,
    },
    RangeFrom {
        anchor: RowId,
        end: usize,
        additive: bool,
    },
    /// Atomic, viewport-bounded rectangle selection; actor checks the captured selection version.
    Indices {indices:Vec<usize>,mode:SelectionMode,expected_selection_revision:u64},
    All,
    Clear,
}
pub const DIRECTORY_MARQUEE_LIMIT:usize=512;
pub const DIRECTORY_PAGE: usize = 128;
pub const DIRECTORY_UI_PAGES: usize = 4;
/// Experimental bounded resident owner ceiling; IO concurrency remains separately 4.
/// NOT release-qualified until global multi-window resource/close matrices pass.
pub const DIRECTORY_PANELS: usize = 32;
pub const DIRECTORY_CAPACITY_ERROR: &str = "directory panel budget exhausted (32)";
/// Eight panels need an Open and Options message each, plus root registration.
pub const DIRECTORY_COMMAND_QUEUE: usize = 32;
pub const DIRECTORY_CACHE_BYTES: u64 = 512 * 1024 * 1024;
pub const DIRECTORY_OPERATION_LIMIT: usize = 1024;

impl Entry {
    /// Enumeration-visible version, excluding verification provenance and read access time.
    pub fn same_file_version(&self, other:&Self)->bool {
        self.file==other.file
            // Native directory enumeration reports zero while a handle may report
            // the directory stream allocation. Neither is a content length.
            && ((self.is_dir && other.is_dir && !self.is_link && !other.is_link) || self.size==other.size)
            && self.modified_ms==other.modified_ms
            && self.is_dir==other.is_dir && self.is_link==other.is_link
            && self.details.created_ms==other.details.created_ms && self.details.attributes==other.details.attributes
    }
}
#[cfg(test)] mod p0_cache_tests {
    use super::*;
    fn view()->ViewSummary {serde_json::from_value(serde_json::json!({
        "ticket":{"session":1,"lane":"Directory","generation":1},"revision":1,"query_generation":0,
        "root":1,"root_file":null,"rows":1,"total":1,"selected":0,"state":"Complete","issues":0,"unknown":0,
        "anchor_index":0,"preview_changed":false,"primary":null,"primary_index":null
    })).unwrap()}
    fn row(id:i64)->DirectoryRow {DirectoryRow{tree_lines: None,id:RowId(id),entry:Entry{file:LocatedFile{id:FileId{volume:1,object:id as u64},path:std::path::PathBuf::from(format!("C:/sample/{id}"))},name:id.to_string(),is_dir:false,is_link:false,size:1,modified_ms:1,details:Default::default()},depth:0,expanded:false,selected:false,available:true,state:LoadState::Unknown}}
    #[test] fn p0_selection_update_keeps_cached_pages_and_pending_revision() {
        let previous=view();let mut next=previous.clone();next.selection_revision+=1;
        let mut r=row(9);r.selected=true;next.cached_rows=vec![(0,r)];
        let mut cache=std::collections::BTreeMap::from([(0,row(9)),(128,row(10))]);
        assert!(!next.update_cached_rows(Some(&previous),&mut cache));
        assert_eq!(cache.len(),2);assert!(cache[&0].selected);
    }
    #[test]
    fn owned_pages_move_without_copying_or_promoting_retained_rows() {
        let previous = view();
        for changed in [false, true] {
            let mut next = previous.clone();
            if changed { next.revision += 1; }
            next.selection_revision += 1;
            next.cached_rows = vec![(2, row(5)), (0, row(10))];
            next.cached_rows[0].1.selected = true;
            let name = next.cached_rows[0].1.entry.name.as_ptr();
            let mut cache = std::collections::BTreeMap::from([(128, row(11))]);
            let mut expected = cache.clone();
            assert_eq!(next.update_cached_rows(Some(&previous), &mut expected), changed);
            assert_eq!(next.take_cached_rows(Some(&previous), &mut cache), (changed, vec![2, 0]));
            assert!(next.cached_rows.is_empty());
            assert_eq!(name, cache[&2].entry.name.as_ptr());
            assert_eq!(serde_json::to_value(&cache).unwrap(), serde_json::to_value(expected).unwrap());
        }
    }
    #[test] fn p0_new_projection_atomically_replaces_indices_without_stale_targets() {
        let previous=view();let mut next=previous.clone();next.revision+=1;next.cached_rows=vec![(0,row(11))];
        let mut cache=std::collections::BTreeMap::from([(0,row(9)),(1,row(10))]);
        assert!(next.update_cached_rows(Some(&previous),&mut cache));
        assert_eq!(cache.len(),1);assert_eq!(cache[&0].id,RowId(11));
    }
}

#[cfg(test)]
mod refresh_cache_tests {
    use super::*;
    fn view() -> ViewSummary {
        serde_json::from_value(serde_json::json!({
            "cache_epoch":77,"ticket":{"session":1,"lane":"Directory","generation":1},
            "revision":5,"query_generation":0,"root":1,"root_file":{"id":{"volume":1,"object":99},"path":"C:/owned"},
            "rows":256,"total":256,"selected":0,"state":"Complete","issues":0,"unknown":0,
            "anchor_index":128,"preview_changed":false,"primary":null,"primary_index":null
        })).unwrap()
    }
    fn row(id:i64) -> DirectoryRow {
        DirectoryRow { tree_lines: None, id:RowId(id),entry:Entry {file:LocatedFile {id:FileId {volume:1,object:id as u64},path:std::path::PathBuf::from(format!("C:/owned/{id}"))},name:id.to_string(),is_dir:false,is_link:false,size:1,modified_ms:1,details:Default::default()},depth:0,expanded:false,selected:false,available:true,state:LoadState::Complete }
    }
    #[test]
    fn verified_unchanged_refresh_retains_pages_outside_the_inline_snapshot() {
        let previous=view();let mut next=previous.clone();next.ticket.generation+=1;next.cached_rows=vec![(0,row(1))];
        let mut cache=std::collections::BTreeMap::from([(0,row(1)),(128,row(129))]);
        assert!(!next.update_cached_rows(Some(&previous),&mut cache));
        assert_eq!(cache[&128].id,RowId(129));assert_eq!(cache.len(),2);
    }
    #[test]
    fn refresh_cache_identity_and_projection_boundaries_never_reuse_stale_indices() {
        for case in 0..9 {
            let previous=view();let mut next=previous.clone();next.ticket.generation+=1;
            match case {
                0=>next.cache_epoch=0,1=>next.cache_epoch+=1,2=>next.revision+=1,
                3=>next.query_generation+=1,4=>next.root=RowId(2),
                5=>next.root_file.as_mut().unwrap().id.object+=1,
                6=>next.root_file.as_mut().unwrap().path=std::path::PathBuf::from("C:/moved"),
                7=>next.ticket.session+=1,_=>next.ticket.generation=0,
            }
            next.cached_rows=vec![(0,row(2))];let mut cache=std::collections::BTreeMap::from([(128,row(129))]);
            assert!(next.update_cached_rows(Some(&previous),&mut cache),"case {case}");
            assert_eq!(cache.len(),1);assert_eq!(cache[&0].id,RowId(2));
        }
    }
}

#[cfg(test)]
mod native_directory_version_tests {
use super::*;

fn entry(dir:bool)->Entry { Entry {file:LocatedFile{id:FileId{volume:1,object:2},path:"C:/isolated/item".into()},name:"item".into(),is_dir:dir,is_link:false,size:0,modified_ms:10,details:EntryDetails {verification:EntryVerification::DirectorySnapshot,created_ms:Some(5),accessed_ms:None,attributes:Some(if dir {16}else{32})}} }
#[test] fn ordinary_directory_provider_sizes_match() {let a=entry(true);let mut b=a.clone();b.size=4096;b.details.verification=EntryVerification::HandleVerified;assert!(a.same_file_version(&b));assert!(b.same_file_version(&a));}
#[test] fn regular_file_size_change_rejected() {let a=entry(false);let mut b=a.clone();b.size=4096;assert!(!a.same_file_version(&b));}
#[test] fn directory_links_keep_size_guard() {let mut a=entry(true);a.is_link=true;let mut b=a.clone();b.size=4096;assert!(!a.same_file_version(&b));}
#[test] fn all_identity_and_version_changes_rejected() {let a=entry(true);for n in 0..8 {let mut b=a.clone();match n {0=>b.file.id.object+=1,1=>b.file.id.volume+=1,2=>b.file.path="C:/isolated/replaced".into(),3=>b.modified_ms+=1,4=>b.details.created_ms=Some(6),5=>b.details.attributes=Some(18),6=>b.is_link=true,_=>b.is_dir=false};assert!(!a.same_file_version(&b),"field {n}");}}

}

#[cfg(test)] mod provisional_epoch_wire_tests {
 use super::*;
 #[test] fn legacy_provisional_frame_decodes_with_zero_epoch(){
  let event=DirectoryUpdate::ProvisionalRows{provisional_epoch:9,ticket:Ticket{session:1,lane:crate::Lane::Directory,generation:1},revision:1,query_generation:0,root:LocatedFile{id:crate::FileId{volume:1,object:2},path:"C:/owned".into()},rows:vec![],total_seen:0};
  let mut wire=serde_json::to_value(&event).unwrap();wire["ProvisionalRows"].as_object_mut().unwrap().remove("provisional_epoch");
  let restored:DirectoryUpdate=serde_json::from_value(wire).unwrap();
  assert!(matches!(restored,DirectoryUpdate::ProvisionalRows{provisional_epoch:0,..}));
  let roundtrip:DirectoryUpdate=serde_json::from_slice(&serde_json::to_vec(&event).unwrap()).unwrap();
  assert!(matches!(roundtrip,DirectoryUpdate::ProvisionalRows{provisional_epoch:9,..}));
 }
 #[test] fn allowed_file_patterns_filter_files_and_keep_directories(){
  let pdf = vec!["*.pdf".to_owned()];
  assert!(matches_allowed_file_patterns(true, "SubFolder", &pdf));
  assert!(matches_allowed_file_patterns(false, "Contract.PDF", &pdf));
  assert!(!matches_allowed_file_patterns(false, "notes.txt", &pdf));
  assert!(!matches_allowed_file_patterns(false, "mypdf", &pdf));
  let multi = vec!["*.png".to_owned(), "*.jpg".to_owned(), "invoice_*.xlsx".to_owned()];
  assert!(matches_allowed_file_patterns(false, "photo.JPG", &multi));
  assert!(matches_allowed_file_patterns(false, "invoice_2026.xlsx", &multi));
  assert!(!matches_allowed_file_patterns(false, "other.xlsx", &multi));
  assert!(matches_allowed_file_patterns(false, "anything.bin", &["*.*".to_owned()]));
  assert!(matches_allowed_file_patterns(false, "anything.bin", &[]));
 }
}
