//! Explicit index read capability. This is not inferred from cache/profile paths.
//! Private mode is local-disk and enumeration-only. Reads consume single-component
//! no-follow handles. Idle roots deny deletion, not every external write-open.
//! It is not an OS security sandbox.
use crate::{Command, DirectoryCommand, Scope, management};
use fm_contracts::LocatedFile;
use serde::{Deserialize, Serialize};
use std::{fs::File, path::{Component, Path, PathBuf}, sync::Arc};
#[cfg(windows)]
#[path="relative_native.rs"]
mod relative_native;
/// Fixed, path-free diagnostic identity. Never grants permission to continue.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum PolicyRefusal{Reparse,Hardlink}
impl std::fmt::Display for PolicyRefusal{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str(match self{Self::Reparse=>"Private read rejects reparse components",Self::Hardlink=>"Private read rejects hard-link aliases"})}}
impl std::error::Error for PolicyRefusal{}
const BINDING_VERSION:u32=1;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ReadBinding {
    Ordinary,
    Private { version:u32, roots:Vec<LocatedFile> },
    /// Explicit persistent metadata inspection only; never a directory/volume capability.
    InspectStore { version:u32, cache:LocatedFile },
}
#[derive(Clone, Debug)]
pub struct ReadScope {
    binding:ReadBinding,
    _anchors:Arc<Vec<File>>,
    chains:Arc<Vec<Vec<LocatedFile>>>,
}
/// Keeps every traversed component from being renamed/replaced until the read ends.
#[derive(Debug, Default)]
pub struct ReadLease { _pins:Vec<File>, paths:Vec<PathBuf> }
impl ReadLease {
    /// Snapshot the exact full name/identity chain already held by this lease.
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    pub(crate) fn compact_chain(&self)->Result<Vec<LocatedFile>,String>{
        self.check()?;
        chain(self.paths.last().ok_or("Missing compact chain target")?,self)
    }
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    pub(crate) fn compact_read_header(&self)->std::io::Result<[u8;100]>{
        use std::os::windows::fs::FileExt;
        self.check().map_err(std::io::Error::other)?;
        let file=self._pins.last().ok_or_else(||std::io::Error::other("Missing compact header pin"))?;
        let mut head=[0u8;100];let mut offset=0;
        while offset<head.len(){
            let n=file.seek_read(&mut head[offset..],offset as u64)?;
            if n==0{return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof,"Incomplete compact header"));}
            offset+=n;
        }
        Ok(head)
    }
    fn append(&mut self,mut other:Self){self._pins.append(&mut other._pins);self.paths.append(&mut other.paths);}
    fn check(&self)->Result<(),String>{
        if self._pins.len()!=self.paths.len(){return Err("Private lease path/handle mismatch".into());}
        for (file,path) in self._pins.iter().zip(&self.paths){check_handle(file,path,false)?;}
        Ok(())
    }
    pub(crate) fn inspect(&self,path:&Path)->std::io::Result<fm_contracts::Entry>{
        if self._pins.is_empty(){return fm_platform_windows::inspect(path);}
        self.check().map_err(std::io::Error::other)?;
        if !same_spelling(self.paths.last().ok_or_else(||std::io::Error::other("Private lease has no path"))?,path){return Err(std::io::Error::other("Private lease target mismatch"));}
        #[cfg(windows)] {relative_native::inspect(self._pins.last().unwrap(),path)}
        #[cfg(not(windows))] {Err(std::io::Error::other("Private handle reads require Windows"))}
    }
    pub(crate) fn verify(&self,file:&LocatedFile)->std::io::Result<()>{
        if self.inspect(&file.path)?.file.id!=file.id{return Err(std::io::Error::other("Private captured identity changed"));}
        Ok(())
    }
}
pub(crate) struct ScopeDirEntry {path:PathBuf}
impl ScopeDirEntry {pub(crate) fn path(&self)->PathBuf{self.path.clone()}}
pub(crate) enum ScopeReadDir {
    Ordinary(std::fs::ReadDir),
    Private {lease:ReadLease,path:PathBuf,done:bool},
}
impl Iterator for ScopeReadDir {
    type Item=std::io::Result<ScopeDirEntry>;
    fn next(&mut self)->Option<Self::Item>{
        match self {
            Self::Ordinary(dir)=>dir.next().map(|entry|entry.map(|entry|ScopeDirEntry{path:entry.path()})),
            Self::Private{lease,path,done}=>{
                if *done{return None;}
                #[cfg(windows)]
                loop {
                    let next=(||{
                        lease.check().map_err(std::io::Error::other)?;
                        let name=relative_native::next_name(lease._pins.last().ok_or_else(||std::io::Error::other("Private directory handle missing"))?)?;
                        lease.check().map_err(std::io::Error::other)?;
                        Ok(name)
                    })();
                    match next {
                        Ok(None)=>{*done=true;return None;},
                        Ok(Some(name)) if name=="."||name==".."=>continue,
                        Ok(Some(name))=>return Some(Ok(ScopeDirEntry{path:path.join(name)})),
                        Err(e)=>{*done=true;return Some(Err(e));},
                    }
                }
                #[cfg(not(windows))] {*done=true;Some(Err(std::io::Error::other("Private enumeration requires Windows")))}
            }
        }
    }
}
impl ReadScope {
    pub fn ordinary()->Self {Self{binding:ReadBinding::Ordinary,_anchors:Arc::new(Vec::new()),chains:Arc::new(Vec::new())}}
    pub fn volume_allowed(&self)->bool { matches!(self.binding,ReadBinding::Ordinary) }
    pub fn inspect_only(&self)->bool { matches!(self.binding,ReadBinding::InspectStore{..}) }
    pub(crate) fn store_lease(&self,path:&Path)->Result<Option<ReadLease>,String> {
        match &self.binding {
            ReadBinding::Ordinary=>Ok(Some(ReadLease::default())),
            ReadBinding::Private{..}=>Ok(None),
            ReadBinding::InspectStore{cache,..}=>{
                if !same_spelling(path,&cache.path) {return Err("Inspect Store cache path changed".into());}
                // Keep the cache itself read-shared only, but allow sibling metadata
                // publication below ancestors for other registered sources. No handle
                // shares DELETE: captured directory identities still cannot be moved.
                let lease=pin_components_with_ancestor_share(path,1,3)?;
                if self.chains.len()!=1||chain(path,&lease)?!=self.chains[0]||self._anchors.len()!=1||
                    fm_platform_windows::identity(&self._anchors[0]).map_err(|e|e.to_string())?!=cache.id {
                    return Err("Inspect Store cache identity/name chain changed".into());
                }
                // Retain the full ancestor chain through SQLite close, not just admission.
                Ok(Some(lease))
            }
        }
    }
    /// Experimental fixed-name storage pin. It does not grant scan authority.
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    pub(crate) fn compact_file_lease(&self,name:&str)->Result<ReadLease,String>{
        if !matches!(name,"compact-r6.sqlite"|"compact-r6.sqlite-wal"|"compact-r6.sqlite-shm"){return Err("Unknown compact storage leaf".into());}
        self.compact_leaf_lease(name,3)
    }
    /// Reacquire an existing fixed-name owner lock, never create or adopt one.
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    pub(crate) fn compact_owner_lease(&self)->Result<ReadLease,String>{
        self.compact_leaf_lease("owner.lock",0)
    }
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    fn compact_leaf_lease(&self,name:&str,share:u32)->Result<ReadLease,String>{
        let ReadBinding::InspectStore{cache,..}=&self.binding else{return Err("Compact file requires InspectStore storage binding".into());};
        let mut lease=self.store_lease(&cache.path)?.ok_or("Missing compact storage lease")?;
        let parent=lease._pins.last().ok_or("Missing compact parent handle")?;
        let file=relative_native::open(parent,std::ffi::OsStr::new(name),share).map_err(|e|e.to_string())?;
        let path=cache.path.join(name);
        check_handle(&file,&path,false)?;
        if file.metadata().map_err(|e|e.to_string())?.is_dir(){return Err("Compact leaf must be a file".into());}
        lease._pins.push(file);lease.paths.push(path);Ok(lease)
    }
    pub fn binding(&self)->ReadBinding {self.binding.clone()}
    pub fn from_sample_args(args:&[String])->Result<Self,String> {
        let argument=|flag:&str|->Result<Option<PathBuf>,String>{
            if args.iter().any(|s|s.starts_with(flag)&&s!=flag){return Err("Malformed private sample flag".into());}
            let positions=args.iter().enumerate().filter(|(_,s)|s.as_str()==flag).map(|(i,_)|i).collect::<Vec<_>>();
            if positions.len()>1{return Err("Duplicate private sample flag".into());}
            let Some(i)=positions.first() else {return Ok(None);};
            let value=args.get(i+1).filter(|s|!s.is_empty()&&!s.starts_with("--")).ok_or("Private sample root requires a value")?;
            Ok(Some(PathBuf::from(value)))
        };
        let root=argument("--sample-root")?;let peer=argument("--sample-peer")?;
        match (root,peer) {
            (None,None)=>Ok(Self::ordinary()),
            (None,Some(_))=>Err("Private sample peer requires a root".into()),
            (Some(root),peer)=>{let mut roots=vec![root];if let Some(peer)=peer{roots.push(peer);}Self::private(roots)}
        }
    }
    pub fn private(paths:Vec<PathBuf>)->Result<Self,String> {
        for path in &paths { path_shape(path)?; }
        Self::private_pinned(paths)
    }
    /// Source-only no-follow metadata scope. Never grants native volume authority.
    pub(crate) fn compact_source(path:PathBuf)->Result<Self,String> {
        source_path_shape(&path)?; Self::private_pinned(vec![path])
    }
    fn private_pinned(paths:Vec<PathBuf>)->Result<Self,String> {
        if paths.is_empty()||paths.len()>2{return Err("Private scope needs one or two explicit roots".into());}
        let mut roots=Vec::new();let mut pins=Vec::new();let mut chains=Vec::new();
        for path in paths {
            let mut lease=pin_components(&path,3)?;
            if !lease._pins.last().ok_or("Missing private root handle")?.metadata().map_err(|e|e.to_string())?.is_dir(){return Err("Private root is not a directory".into());}
            let canonical=path.clone();
            let id=fm_platform_windows::identity(lease._pins.last().unwrap()).map_err(|e|e.to_string())?;
            if roots.iter().any(|r:&LocatedFile|r.id==id||canonical.starts_with(&r.path)||r.path.starts_with(&canonical)){return Err("Conflicting private roots".into());}
            roots.push(LocatedFile{id,path:canonical});
            chains.push(chain(&path,&lease)?);
            // Only the configured root stays guarded for the scope's lifetime.
            // Ancestor/list-directory handles belong to this admission read.
            pins.push(lease._pins.pop().ok_or("Missing private root guard")?);
        }
        Ok(Self{binding:ReadBinding::Private{version:BINDING_VERSION,roots},_anchors:Arc::new(pins),chains:Arc::new(chains)})
    }
    pub fn from_binding(binding:ReadBinding)->Result<Self,String> {
        match binding {
            ReadBinding::Ordinary=>Ok(Self::ordinary()),
            ReadBinding::InspectStore{version,cache}=>{
                if version!=BINDING_VERSION {return Err("Invalid Inspect Store binding version".into());}
                let mut scope=Self::private(vec![cache.path.clone()])?;
                let ReadBinding::Private{roots,..}=&scope.binding else {unreachable!()};
                if roots.as_slice()!=[cache.clone()] {return Err("Inspect Store cache identity/spelling changed".into());}
                scope.binding=ReadBinding::InspectStore{version,cache};
                Ok(scope)
            }
            ReadBinding::Private{version,roots}=>{
                if version!=BINDING_VERSION||roots.is_empty()||roots.len()>2{return Err("Invalid private binding version/roots".into());}
                let scope=Self::private(roots.iter().map(|r|r.path.clone()).collect())?;
                let ReadBinding::Private{roots:actual,..}=&scope.binding else {return Err("Private binding lost".into());};
                if actual!=&roots{return Err("Private root identity/spelling changed".into());}
                Ok(scope)
            }
        }
    }
    fn contains(&self,path:&Path)->Result<(),String>{
        if self.inspect_only(){return Err("Inspect Store grants no directory read capability".into());}
        if let ReadBinding::Private{roots,..}=&self.binding {
            source_path_shape(path)?;
            // Path::starts_with compares components, not a raw text prefix.
            if !roots.iter().any(|r|path.starts_with(&r.path)){return Err("Read outside explicit private roots".into());}
        }
        Ok(())
    }
    /// Registry write compatibility for exactly one already captured Private root.
    /// This is not a writable filesystem capability: desired access stays read-only.
    /// Only the final profile shares WRITE; every ancestor stays share READ only,
    /// and no handle shares DELETE. Ordinary reads/InspectStore are unchanged.
    /// No-follow/reparse checks prove admission only: WRITE sharing does not
    /// prevent an uncooperative same-user writer from changing a tag later.
    /// Settings path I/O still relies on the trusted profile and cooperative
    /// ReadInterlock, not an OS sandbox or continuous deny-WRITE protection.
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    pub(crate) fn compact_registry_profile_lease(&self,profile:&LocatedFile)->Result<ReadLease,String>{
        let ReadBinding::Private{version,roots}=&self.binding else {
            return Err("Registry profile lease requires explicit Private root".into());
        };
        if *version!=BINDING_VERSION||roots.as_slice()!=[profile.clone()]
            ||self.chains.len()!=1||self._anchors.len()!=1 {
            return Err("Registry profile lease requires one exact captured root".into());
        }
        let lease=pin_components(&profile.path,3)?;
        if chain(&profile.path,&lease)?!=self.chains[0] {
            return Err("Registry profile ancestor identity/name chain changed".into());
        }
        check_handle(&self._anchors[0],&profile.path,true)?;
        if fm_platform_windows::identity(&self._anchors[0]).map_err(|e|e.to_string())?!=profile.id {
            return Err("Registry profile retained identity changed".into());
        }
        lease.verify(profile).map_err(|e|e.to_string())?;
        Ok(lease)
    }
    /// Long-lived compact namespace parent pin. Keep the captured Private
    /// binding/chain unchanged, but permit sibling publication below ancestors.
    /// This grants no write access and still denies DELETE sharing everywhere.
    #[cfg(all(windows,any(test,feature="experimental-compact-index")))]
    pub(crate) fn compact_parent_lease(&self,path:&Path)->Result<ReadLease,String>{
        let ReadBinding::Private{version,roots}=&self.binding else {
            return Err("Compact parent requires a captured Private root".into());
        };
        if *version!=BINDING_VERSION||roots.len()!=1||roots[0].path!=path
            ||self.chains.len()!=1||self._anchors.len()!=1 {
            return Err("Compact parent requires one exact captured root".into());
        }
        let lease=pin_components_with_ancestor_share(path,1,3)?;
        if chain(path,&lease)?!=self.chains[0]
            ||fm_platform_windows::identity(&self._anchors[0]).map_err(|e|e.to_string())?!=roots[0].id {
            return Err("Compact parent identity/name chain changed".into());
        }
        lease.verify(&roots[0]).map_err(|e|e.to_string())?;
        Ok(lease)
    }
    pub fn authorize(&self,path:&Path)->Result<ReadLease,String>{
        self.authorize_io(path).map_err(|e|e.to_string())
    }
    /// Preserve missing descendant versus denied read without weakening admission.
    pub(crate) fn authorize_io(&self,path:&Path)->std::io::Result<ReadLease>{
        use std::io::Error;
        if self.volume_allowed(){return Ok(ReadLease::default());}
        self.contains(path).map_err(Error::other)?; // Before opening any candidate component.
        let ReadBinding::Private{roots,..}=&self.binding else {unreachable!()};
        let (index,root)=roots.iter().enumerate().find(|(_,root)|path.starts_with(&root.path)).ok_or_else(||Error::other("Private root missing"))?;
        // Reopen the captured name chain one component at a time, and retain it
        // until the real read ends. An idle ancestor identity change is refusal.
        let mut lease=pin_components(&root.path,1).map_err(Error::other)?;
        if chain(&root.path,&lease).map_err(Error::other)?!=self.chains[index] {return Err(Error::other("Private root name chain changed"));}
        if fm_platform_windows::identity(&self._anchors[index]).map_err(Error::other)?!=root.id {return Err(Error::other("Private retained root identity changed"));}
        #[cfg(windows)] {
        let mut built=root.path.clone();
        for part in path.strip_prefix(&root.path).map_err(Error::other)?.components() {
            let Component::Normal(name)=part else {return Err(Error::other("Private relative component required"));};
            // The canonical handle namespace, rather than a path reopen, supplies
            // the parent of this one-component relative open.
            let parent=lease._pins.last().ok_or_else(||Error::other("Missing private parent"))?;
            built.push(name);
            let file=relative_native::open(parent,name,1)?;
            check_handle(&file,&built,false).map_err(Error::other)?;
            lease._pins.push(file);
            lease.paths.push(built.clone());
        }
        }
        Ok(lease)
    }
    /// Inspect through this exact admitted capability and its pinned name chain.
    pub fn inspect(&self,path:&Path)->std::io::Result<fm_contracts::Entry>{
        self.authorize_io(path)?.inspect(path)
    }
    pub(crate) fn locate(&self,path:&Path)->std::io::Result<LocatedFile>{Ok(self.inspect(path)?.file)}
    pub(crate) fn verify(&self,file:&LocatedFile)->std::io::Result<()>{
        self.authorize(&file.path).map_err(std::io::Error::other)?.verify(file)
    }
    pub(crate) fn read_dir(&self,path:&Path)->std::io::Result<ScopeReadDir>{
        if self.volume_allowed(){return std::fs::read_dir(path).map(ScopeReadDir::Ordinary);}
        let lease=self.authorize(path).map_err(std::io::Error::other)?;
        if !lease.inspect(path)?.is_dir{return Err(std::io::Error::other("Private enumeration requires a directory"));}
        Ok(ScopeReadDir::Private{lease,path:path.to_path_buf(),done:false})
    }
    pub fn directory_command(&self,command:&DirectoryCommand)->Result<ReadLease,String>{
        if self.inspect_only(){return Err("Inspect Store refuses directory commands".into());}
        let mut lease=ReadLease::default();
        if self.volume_allowed(){return Ok(lease);}
        match command {
            DirectoryCommand::FolderSizeOrder{publication,..}=>{self.contains(&publication.root.path)?;for value in &publication.values {self.contains(&value.file().path)?;}},
DirectoryCommand::FolderSizeValidatePending{root,target,..}=>{self.contains(&root.path)?;self.contains(&target.path)?;},
            DirectoryCommand::FolderSizeCandidates{root,..}=>{self.contains(&root.path)?;}, // catalog-only, no GPUI native reopen
            DirectoryCommand::Open{path,..}=>{
                // Keep the same authoritative, no-follow read lease. Do not retry or stat a denied path.
                // Capture the actual OS code before String conversion. Policy refusals remain distinct.
                let opened=self.authorize_io(path).map_err(|error|match error.raw_os_error(){
                    Some(_)=>fm_directory::diagnostic_failure::NativeReadFailure::from_io("root.authorize",path,&error).encode(),
                    None=>error.to_string(),
                })?;
                lease.append(opened);
            },
            DirectoryCommand::Rebind{previous,bound,..}=>{self.contains(&previous.path)?;lease.append(self.authorize(&bound.path)?);},
            DirectoryCommand::RestoreSelectionMemory{..}=>return Err("Navigation selection belongs to a live directory, not search".into()),
            DirectoryCommand::FocusFile { focus, .. } => {
                self.contains(&focus.file.path)?;
                for sibling in focus.siblings() { self.contains(&sibling.path)?; }
                if let Some(viewport) = &focus.viewport {
                    self.contains(&viewport.root.path)?;
                    if let Some(anchor) = &viewport.anchor { self.contains(&anchor.path)?; }
                }
            }
            DirectoryCommand::RestoreMemory{memory,..}=>{
                if memory.query_scope==Some(2){return Err("Private memory cannot restore Global scope".into());}
                lease.append(self.authorize(&memory.root.path)?);
                for file in memory.selected.iter().chain(memory.expanded.iter()).chain(memory.parents.iter()).chain(memory.primary.iter()).chain(memory.anchor.iter()) {lease.append(self.authorize(&file.path)?);}
            }
            _=>{}
        }
        Ok(lease)
    }
    pub fn management(&self,action:&management::Action)->Result<ReadLease,String>{
        if self.inspect_only()&&!matches!(action,management::Action::Inspect){return Err("Inspect Store refuses management mutations".into());}
        let mut lease=ReadLease::default();
        if self.volume_allowed(){return Ok(lease);}
        match action {
            management::Action::Register(f)|management::Action::Rebuild(f)|management::Action::Remove(f)|management::Action::CancelBuild(f)=>lease.append(self.authorize(&f.path)?),
            management::Action::Replace{old,new}=>{self.contains(&old.path)?;lease.append(self.authorize(&new.path)?);},
            _=>{}
        }
        Ok(lease)
    }
    pub fn command(&self,command:&Command)->Result<ReadLease,String>{
        if self.inspect_only(){return match command {
            Command::Manage{action:management::Action::Inspect,..}=>Ok(ReadLease::default()),
            _=>Err("Inspect Store admits only metadata Inspect".into()),
        };}
        let mut lease=ReadLease::default();
        if self.volume_allowed(){return Ok(lease);}
        match command {
            Command::Search{path,scope,..}=>{
                if *scope==Scope::Global{return Err("Global search is not a private-root capability".into());}
                lease.append(self.authorize(path)?);
            }
            Command::Register(path)=>lease.append(self.authorize(path)?),
            Command::RegisterMany(paths)|Command::Changed(paths)=>{for p in paths{lease.append(self.authorize(p)?);}},
            Command::Relocate{previous,bound}=>{self.contains(&previous.path)?;lease.append(self.authorize(&bound.path)?);},
            Command::RootChanges(changes)=>{for (old,new) in changes{self.contains(&old.path)?;if let Some(new)=new{lease.append(self.authorize(&new.path)?);}}},
            Command::Manage{action,..}=>lease.append(self.management(action)?),
            Command::Directory(command)=>lease.append(self.directory_command(command)?),
            _=>{}
        }
        Ok(lease)
    }
}
pub(crate) fn path_shape(path:&Path)->Result<(),String>{
    if !path.components().any(|c|matches!(c,Component::Normal(_))){return Err("Private volume roots are not allowed".into());}
    source_path_shape(path)
}
pub(crate) fn source_path_shape(path:&Path)->Result<(),String>{
    let text=path.to_str().ok_or("Private path must be Unicode")?;
    if !path.is_absolute()||text.contains('\0')||text.split(['\\','/']).any(|s|s=="."||s==".."||s.ends_with(' ')||s.ends_with('.')){return Err("Invalid private path components".into());}
    #[cfg(windows)] {
        use std::path::Prefix;
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_))){return Err("Private roots require a local drive path, not a device/UNC alias".into());}
    }

    for part in path.components(){if let Component::Normal(s)=part{
        let name=s.to_str().ok_or("Private component must be Unicode")?;
        if name.contains(':'){return Err("Private path streams are not allowed".into());}
        if reserved_component(name){return Err("Private DOS device components are not allowed".into());}
    }}
    Ok(())
}
fn reserved_component(name:&str)->bool {
    let base=name.split('.').next().unwrap_or("");
    if ["CON","PRN","AUX","NUL","CONIN$","CONOUT$","CLOCK$"].iter().any(|s|base.eq_ignore_ascii_case(s)){return true;}
    let upper=base.to_ascii_uppercase();
    ["COM","LPT"].iter().any(|prefix|upper.strip_prefix(*prefix).is_some_and(|tail|
        !tail.is_empty()&&tail.chars().all(|c|c.is_ascii_digit()||matches!(c,'\u{b9}'|'\u{b2}'|'\u{b3}'))))
}
fn handle_path(file:&File)->Result<PathBuf,String>{
    let p=fm_platform_windows::path_of_handle(file).map_err(|e|e.to_string())?;
    let text=p.to_str().ok_or("Private canonical path must be Unicode")?;
    Ok(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)))
}
pub(crate) fn same_spelling(a:&Path,b:&Path)->bool {
    let a=a.components().collect::<Vec<_>>();let b=b.components().collect::<Vec<_>>();
    a.len()==b.len()&&a.iter().zip(b.iter()).all(|(a,b)|a.as_os_str().to_str().zip(b.as_os_str().to_str()).is_some_and(|(a,b)|a.eq_ignore_ascii_case(b)))
}
fn check_handle(file:&File,path:&Path,directory:bool)->Result<(),String>{
    #[cfg(windows)] {
        let entry=relative_native::inspect(file,path).map_err(|e|e.to_string())?;
        if directory&&!entry.is_dir{return Err("Private intermediate object is not a directory".into());}
        if !same_spelling(path,&handle_path(file)?){return Err("Private handle spelling changed or aliased".into());}
        Ok(())
    }
    #[cfg(not(windows))] {Err("Private handle reads require Windows".into())}
}
fn chain(path:&Path,lease:&ReadLease)->Result<Vec<LocatedFile>,String>{
    if lease.paths.last()!=Some(&path.to_path_buf()) {return Err("Private chain target mismatch".into());}
    lease.paths.iter().zip(&lease._pins).map(|(path,file)|{
        Ok(LocatedFile{path:path.clone(),id:fm_platform_windows::identity(file).map_err(|e|e.to_string())?})
    }).collect()
}
fn pin_components(path:&Path,root_share:u32)->Result<ReadLease,String>{
    pin_components_with_ancestor_share(path,root_share,1)
}
fn pin_components_with_ancestor_share(path:&Path,root_share:u32,ancestor_share:u32)->Result<ReadLease,String>{
    source_path_shape(path)?;
    #[cfg(not(windows))] {return Err("Private no-follow component leases require Windows".into());}
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        let mut built=PathBuf::new();let mut pins=Vec::<File>::new();let mut paths=Vec::new();
        for part in path.components(){
            built.push(part.as_os_str());
            if matches!(part,Component::Prefix(_)){continue;}
            let file=if let Some(parent)=pins.last() {
                let Component::Normal(name)=part else{return Err("Private name component required".into());};
                relative_native::open(parent,name,if built==path{root_share}else{ancestor_share}).map_err(|e|e.to_string())?
            } else {
                // Only a local drive root is absolute. All names below it are
                // opened relative to the preceding actual no-follow disk handle.
                std::fs::OpenOptions::new().access_mode(0x00100081).share_mode(if built==path{root_share}else{ancestor_share})
                    .custom_flags(0x02000000 | 0x00200000)
                    .open(&built).map_err(|e|e.to_string())?
            };
            check_handle(&file,&built,true)?;
            pins.push(file);
            paths.push(built.clone());
        }
        Ok(ReadLease{_pins:pins,paths})
    }
}

#[cfg(all(test,windows))]
mod store_ancestor_publication_tests {
    use super::*;
    fn fixture(label:&str)->PathBuf {
        let parent=std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
            .map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let base=parent.join(format!("fm-store-ancestor-{label}-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        assert!(!base.exists());std::fs::create_dir_all(&base).unwrap();base
    }
    #[test]
    fn live_store_lease_allows_ancestor_catalog_publish_without_allowing_directory_move() {
        let base=fixture("publish");let cache=base.join("source-a").join("namespace").join("store");
        std::fs::create_dir_all(&cache).unwrap();
        let pin=fm_platform_windows::directory_lease(&cache).unwrap();
        let located=LocatedFile{path:cache.clone(),id:fm_platform_windows::identity(&pin).unwrap()};drop(pin);
        let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:BINDING_VERSION,cache:located}).unwrap();
        let lease=scope.store_lease(&cache).unwrap().unwrap();
        let pending=base.join("catalog-00000000000000000002.pending");
        let published=base.join("catalog-00000000000000000002.json");
        std::fs::write(&pending,b"catalog").unwrap();
        std::fs::rename(&pending,&published).unwrap();
        assert_eq!(std::fs::read(&published).unwrap(),b"catalog");
        assert_eq!(std::fs::rename(&cache,cache.with_file_name("moved-store")).unwrap_err().raw_os_error(),Some(32));
        assert_eq!(std::fs::rename(&base,base.with_extension("moved")).unwrap_err().raw_os_error(),Some(32));
        drop(lease);drop(scope);
    }
    #[test]
    fn ordinary_private_pin_keeps_read_only_ancestor_sharing() {
        let base=fixture("private");let root=base.join("private-root");std::fs::create_dir(&root).unwrap();
        let pending=base.join("catalog.pending");std::fs::write(&pending,b"catalog").unwrap();
        let lease=pin_components(&root,1).unwrap();
        assert_eq!(std::fs::rename(&pending,base.join("catalog.json")).unwrap_err().raw_os_error(),Some(32));
        drop(lease);
        std::fs::rename(&pending,base.join("catalog.json")).unwrap();
    }
}

/// Borrowed one-read child admission; parent pins cannot disappear before inspect.
pub(crate) struct ChildRead<'a>{parent:&'a ReadLease,path:PathBuf,leaf:Option<File>}
impl ChildRead<'_>{
 pub(crate) fn inspect(&self)->std::io::Result<fm_contracts::Entry>{
  if let Some(file)=&self.leaf {
   self.parent.check().map_err(std::io::Error::other)?;
   check_handle(file,&self.path,false).map_err(std::io::Error::other)?;
   #[cfg(windows)] {return relative_native::inspect(file,&self.path)}
   #[cfg(not(windows))] {return Err(std::io::Error::other("Private child reads require Windows"))}
  }
  fm_platform_windows::inspect(&self.path)
 }
}
impl ReadScope{
 pub(crate) fn authorize_enumerated_directory(&self,entry:&fm_contracts::Entry)->std::io::Result<ReadLease>{
  if !entry.is_dir||entry.is_link{return Err(std::io::Error::other("Enumerated directory required"))}
  let lease=self.authorize_io(&entry.file.path)?;
  lease.verify(&entry.file)?;
  Ok(lease)
 }
 /// Only the actual parent's retained no-delete chain can admit a direct child.
 /// Does not cache a pathname grant or permit a lease from another captured root.
 pub(crate) fn authorize_direct_child<'a>(&self,parent:&'a ReadLease,path:&Path)->std::io::Result<ChildRead<'a>>{
  use std::io::Error;
  if self.volume_allowed(){return Ok(ChildRead{parent,path:path.to_path_buf(),leaf:None})}
  self.contains(path).map_err(Error::other)?;
  let ReadBinding::Private{roots,..}=&self.binding else{return Err(Error::other("Private child scope required"))};
  let parent_path=parent.paths.last().ok_or_else(||Error::other("Private parent lease missing"))?;
  if path.parent()!=Some(parent_path.as_path()){return Err(Error::other("Direct child required"))}
  let name=path.file_name().ok_or_else(||Error::other("Child name missing"))?;
  parent.check().map_err(Error::other)?;
  let(index,root)=roots.iter().enumerate().find(|(_,r)|parent_path.starts_with(&r.path)).ok_or_else(||Error::other("Parent outside captured scope"))?;
  let expected=&self.chains[index];
  if parent.paths.len()<expected.len(){return Err(Error::other("Private parent chain incomplete"))}
  for ((path,file),captured) in parent.paths.iter().zip(&parent._pins).zip(expected){
   if path!=&captured.path||fm_platform_windows::identity(file)?!=captured.id{return Err(Error::other("Private parent chain identity changed"))}
  }
  if fm_platform_windows::identity(&self._anchors[index])?!=root.id{return Err(Error::other("Private root anchor changed"))}
  let handle=parent._pins.last().ok_or_else(||Error::other("Private parent handle missing"))?;
  check_handle(handle,parent_path,true).map_err(Error::other)?;
  #[cfg(windows)] {
   let leaf=relative_native::open(handle,name,1)?;
   check_handle(&leaf,path,false).map_err(Error::other)?;
   Ok(ChildRead{parent,path:path.to_path_buf(),leaf:Some(leaf)})
  }
  #[cfg(not(windows))] {let _=name;Err(Error::other("Private child reads require Windows"))}
 }
}

#[cfg(all(test,windows))]
mod direct_child_tests{
 use super::*;
 fn fixture()->PathBuf{
  let p=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
  let b=p.join(format!("direct-child-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  std::fs::create_dir_all(b.join("root/sub")).unwrap();std::fs::create_dir(b.join("other")).unwrap();
  std::fs::write(b.join("root/file.txt"),b"owned").unwrap();b
 }
 #[test]fn direct_child_matches_existing_identity_and_pins_names(){
  let b=fixture();let root=b.join("root");let scope=ReadScope::private(vec![root.clone()]).unwrap();let parent=scope.authorize(&root).unwrap();
  let path=root.join("file.txt");let expected=scope.inspect(&path).unwrap();let child=scope.authorize_direct_child(&parent,&path).unwrap();
  assert_eq!(child.inspect().unwrap().file.id,expected.file.id);
  assert_eq!(std::fs::rename(&path,root.join("moved.txt")).unwrap_err().raw_os_error(),Some(32));
  assert_eq!(std::fs::rename(&root,b.join("moved-root")).unwrap_err().raw_os_error(),Some(32));
  assert_eq!(std::fs::rename(&b,b.with_extension("moved")).unwrap_err().raw_os_error(),Some(32));
  drop(child);assert_eq!(scope.authorize_direct_child(&parent,&path).unwrap().inspect().unwrap().file.id,expected.file.id);
 }
 #[test]fn direct_child_rejects_wrong_scope_empty_lease_and_nonchild(){
  let b=fixture();let root=b.join("root");let scope=ReadScope::private(vec![root.clone()]).unwrap();let parent=scope.authorize(&root).unwrap();
  let other=ReadScope::private(vec![b.join("other")]).unwrap();let wrong=other.authorize(&b.join("other")).unwrap();
  for path in [root.join("sub/missing"),root.join("../other/file"),root.join("file.txt:stream"),b.join("other/file")]{assert!(scope.authorize_direct_child(&parent,&path).is_err());}
  assert!(scope.authorize_direct_child(&wrong,&root.join("file.txt")).is_err());
  assert!(scope.authorize_direct_child(&ReadLease::default(),&root.join("file.txt")).is_err());
  let mut mismatched=scope.clone();if let ReadBinding::Private{roots,..}=&mut mismatched.binding{roots[0].id=fm_platform_windows::locate(&b.join("other")).unwrap().id;}
  assert!(mismatched.authorize_direct_child(&parent,&root.join("file.txt")).is_err());
 }
 #[test]fn direct_child_hardlink_and_child_replacement_are_refused(){
  let b=fixture();let root=b.join("root");std::fs::hard_link(root.join("file.txt"),root.join("alias.txt")).unwrap();
  let scope=ReadScope::private(vec![root.clone()]).unwrap();let parent=scope.authorize(&root).unwrap();
  assert!(scope.authorize_direct_child(&parent,&root.join("file.txt")).is_err());
  let directory=scope.authorize_direct_child(&parent,&root.join("sub")).unwrap();assert!(directory.inspect().unwrap().is_dir);
  assert_eq!(std::fs::rename(root.join("sub"),root.join("replacement")).unwrap_err().raw_os_error(),Some(32));
 }
}

#[cfg(all(test,windows))]
mod direct_child_replacement_tests{
 use super::*;
 #[test]fn directory_reacquisition_rejects_same_name_replacement(){
  let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap()).join(format!("direct-replace-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  let root=base.join("root");let sub=root.join("sub");std::fs::create_dir_all(&sub).unwrap();
  let scope=ReadScope::private(vec![root.clone()]).unwrap();let parent=scope.authorize(&root).unwrap();
  let child=scope.authorize_direct_child(&parent,&sub).unwrap();let old=child.inspect().unwrap();drop(child);
  let exact=scope.authorize_enumerated_directory(&old).unwrap();drop(exact);
  // Active parent sharing correctly denies child namespace mutation. Release
  // every active read pin before the adversarial replacement, as a real pause does.
  drop(parent);
  std::fs::rename(&sub,root.join("old-sub")).unwrap();std::fs::create_dir(&sub).unwrap();
  let parent=scope.authorize(&root).unwrap();
  assert!(scope.authorize_enumerated_directory(&old).is_err());
  let current=scope.authorize_direct_child(&parent,&sub).unwrap().inspect().unwrap();assert_ne!(current.file.id,old.file.id);
  assert!(scope.authorize_enumerated_directory(&current).is_ok());
 }
}

#[cfg(all(windows,test))]
mod open_scope_error_evidence_tests {
 use super::*;
 use fm_contracts::{Lane,Ticket,Cancel};
 use fm_directory::diagnostic_failure::NativeReadFailure;
 #[test]
 fn actual_private_open_keeps_native_missing_evidence_and_preserves_the_scope_boundary(){
  let root=std::env::temp_dir().join(format!("filesmate-dir-open12-{}-{}",std::process::id(),
   std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  std::fs::create_dir(&root).unwrap();
  let valid=root.join("exists");std::fs::create_dir(&valid).unwrap();
  let scope=ReadScope::private(vec![root.clone()]).unwrap();
  let (reply,_rx)=std::sync::mpsc::sync_channel(4);
  let cmd=|path:PathBuf|DirectoryCommand::Open{ticket:Ticket{session:2,lane:Lane::Directory,generation:1},
   path,expected:None,cancel:Cancel::default(),reply:reply.clone()};
  assert!(scope.directory_command(&cmd(valid)).is_ok());
  for name in ["inbox","target"]{
   let path=root.join(name); let msg=scope.directory_command(&cmd(path.clone())).err().expect("missing must fail");
   let e=NativeReadFailure::decode(&msg).expect("structured on the actual admission path");
   assert_eq!(e.phase,"root.authorize");assert_eq!(e.path,path);assert!(matches!(e.raw_os_error,Some(2|3)));
   assert!(!path.exists(),"diagnostic must not create a missing folder");
  }
  let msg=scope.directory_command(&cmd(root.parent().unwrap().to_owned())).err().expect("outside must fail");
  assert_eq!(msg,"Read outside explicit private roots");assert!(NativeReadFailure::decode(&msg).is_none());
 }
}
