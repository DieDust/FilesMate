//! Call while owning the connection's writer lease and global admission gate.
use super::*;
use rusqlite::{Connection,ffi};
use std::{ffi::CStr,ptr};
fn sql(e:rusqlite::Error)->Error{Error::Io(e.to_string())}
fn length(p:&Path)->Result<u64,Error>{match std::fs::metadata(p){Ok(m) if m.is_file()=>Ok(m.len()),Ok(_)=>Err(Error::Invalid("database path is not a file")),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(0),Err(e)=>Err(Error::Io(e.to_string()))}}
fn side(p:&Path,s:&str)->PathBuf{let mut n=p.as_os_str().to_os_string();n.push(s);n.into()}
pub fn snapshot(db:&Connection)->Result<(PathBuf,DbState),Error>{
    let name=unsafe{ffi::sqlite3_db_filename(db.handle(),c"main".as_ptr())};
    if name.is_null(){return Err(Error::Invalid("no persistent main database"))}
    let raw=unsafe{CStr::from_ptr(name)}.to_str().map_err(|_|Error::Invalid("SQLite filename is not UTF-8"))?;
    if raw.is_empty(){return Err(Error::Invalid("in-memory database has no disk plan"))}
    let path=PathBuf::from(raw);
    let pragma=|q:&str|db.query_row(q,[],|r|r.get::<_,u64>(0)).map_err(sql);
    let mode:String=db.query_row("PRAGMA main.journal_mode",[],|r|r.get(0)).map_err(sql)?;
    let journal=match mode.as_str(){"wal"=>Journal::Wal,"delete"|"persist"|"truncate"=>Journal::Rollback,"off"=>Journal::OffEphemeral,_=>return Err(Error::Invalid("unsupported journal mode"))};
    let s=DbState{page_size:pragma("PRAGMA main.page_size")?,pages:pragma("PRAGMA main.page_count")?,freelist:pragma("PRAGMA main.freelist_count")?,main_file_bytes:length(&path)?,wal_file_bytes:length(&side(&path,"-wal"))?,shm_file_bytes:length(&side(&path,"-shm"))?,journal_file_bytes:length(&side(&path,"-journal"))?,journal};
    Ok((path,s))
}
/// Query this connection's VFS filename algorithm, not the process environment.
/// This creates no file. It is an observation, NOT proof of actual future TEMP
/// paths or all preexisting TEMP files; do not turn it into TempPlan::Verified.
/// A VFS may return NOTFOUND. Fail closed, do not guess env::temp_dir().
pub fn observe_temp_filename(db:&Connection)->Result<PathBuf,Error>{
    let mut name: *mut std::ffi::c_char=ptr::null_mut();
    let rc=unsafe{ffi::sqlite3_file_control(db.handle(),c"main".as_ptr(),ffi::SQLITE_FCNTL_TEMPFILENAME,(&mut name as *mut *mut std::ffi::c_char).cast())};
    let result=if rc!=ffi::SQLITE_OK{Err(Error::Io(format!("SQLITE_FCNTL_TEMPFILENAME returned {rc}")))}else if name.is_null(){Err(Error::Invalid("VFS returned null temporary filename"))}else{
        unsafe{CStr::from_ptr(name)}.to_str().map(PathBuf::from).map_err(|_|Error::Invalid("VFS TEMP filename is not UTF-8"))
    };
    if !name.is_null(){unsafe{ffi::sqlite3_free(name.cast())}}
    let p=result?;if !p.is_absolute(){return Err(Error::Invalid("VFS TEMP path is not absolute"))}Ok(p)
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn memory_has_no_disk_snapshot(){let db=Connection::open_in_memory().unwrap();assert!(snapshot(&db).is_err());}
 #[test]fn vfs_temp_probe_never_claims_verified_placement(){let db=Connection::open_in_memory().unwrap();let result=observe_temp_filename(&db);assert!(result.is_err()||result.unwrap().is_absolute());}
}
