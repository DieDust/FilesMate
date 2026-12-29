//! User-supplied filesystem path resolution. Never evaluates commands or opens content.
use std::{ffi::OsString,path::{Path,PathBuf}};
use fm_contracts::{Entry, LocatedFile, UiText};
use crate::ReadScope;
#[derive(Clone,Debug)]
pub struct Target {pub directory:LocatedFile,pub selected:Option<LocatedFile>}
pub fn expand(path: &Path, base: &Path) -> Result<PathBuf, String> {
    expand_with(path, base, |name| std::env::var_os(name))
        .map_err(|error| fm_settings::localization::render(&error))
}
fn input_text(path: &Path) -> Result<&str, UiText> {
    let raw = path.to_str().ok_or_else(|| UiText::message("输入路径包含无法解析的字符"))?.trim();
    let raw = raw.strip_prefix('"').and_then(|text| text.strip_suffix('"')).unwrap_or(raw);
    if raw.is_empty() { return Err(UiText::message("请输入文件或文件夹路径")); }
    Ok(raw)
}
fn expand_with(path:&Path,base:&Path,mut lookup:impl FnMut(&str)->Option<OsString>)->Result<PathBuf,UiText>{
 let raw = input_text(path)?;
 let mut out=OsString::new();let mut rest=raw;
 while let Some(start)=rest.find('%'){
  out.push(&rest[..start]);let after=&rest[start+1..];
  let Some(end)=after.find('%')else{out.push(&rest[start..]);rest="";break};
  let name=&after[..end];
  if name.is_empty(){out.push("%%")}else{out.push(lookup(name).ok_or_else(||
   UiText::format("环境变量 %{name}% 未定义", &[("name", name.to_owned())]))?);}
  rest=&after[end+1..];
 }
 out.push(rest);let path=PathBuf::from(out);
 // Do not recursively expand percent characters supplied by an environment value.
 if path.is_absolute(){Ok(path)}else{Ok(base.join(path))}
}
pub fn resolve(path: &Path, base: &Path) -> Result<Target, UiText> {
    let scope = crate::INDEX_READ_SCOPE.get().ok_or_else(|| UiText::message("目录读取不可用"))?;
    resolve_typed(scope, path, base, |name| std::env::var_os(name))
}
fn resolve_typed(
    scope: &ReadScope, path: &Path, base: &Path, lookup: impl FnMut(&str) -> Option<OsString>,
) -> Result<Target, UiText> {
    let raw = input_text(path)?;
    let literal = Path::new(raw);
    if literal.is_absolute() && raw.contains('%') {
        match scope.inspect(literal) {
            Ok(entry) => return resolve_entry(scope, entry),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(inspect_error(literal, &error));
            }
            Err(_) => {}
        }
    }
    resolve_expanded(scope, &expand_with(path, base, lookup)?)
}
/// Resolve only immediate children of the already authorized directory.
/// Do not expand environment variables, navigate into subfolders, or let
/// a stale callback rebind a tab whose original directory was replaced.
pub fn shell_selection(parent: &LocatedFile, paths: &[PathBuf]) -> Option<Vec<LocatedFile>> {
    shell_selection_with(crate::INDEX_READ_SCOPE.get()?, parent, paths)
}
fn shell_selection_with(scope: &ReadScope, parent: &LocatedFile, paths: &[PathBuf]) -> Option<Vec<LocatedFile>> {
    if paths.is_empty() || paths.len() > fm_contracts::DIRECTORY_MARQUEE_LIMIT
        || paths.iter().any(|path| path.parent() != Some(parent.path.as_path()) || path.file_name().is_none())
    {
        return None;
    }
    let current = scope.inspect(&parent.path).ok()?;
    if !current.is_dir || current.file != *parent { return None; }
    paths.iter().map(|path| scope.inspect(path).ok().map(|entry| entry.file)).collect()
}

/// For already-expanded IPC/startup paths. Values containing % are literal.
pub fn resolve_normalized(path: &Path) -> Result<Target, String> {
    resolve_literal(path).map_err(|error| fm_settings::localization::render(&error))
}
pub fn resolve_literal(path: &Path) -> Result<Target, UiText> {
    let scope = crate::INDEX_READ_SCOPE.get()
        .ok_or_else(|| UiText::message("目录读取不可用"))?;
    resolve_expanded(scope, path)
}
/// Resolve the parent of an already captured item and retain the item's identity
/// for the directory actor. A same-name replacement cannot become the selection.
pub fn resolve_reveal(file: &LocatedFile) -> Result<Target, String> {
    let target = (|| {
        let scope = crate::INDEX_READ_SCOPE.get()
            .ok_or_else(|| UiText::message("目录读取未就绪"))?;
        let current = scope.inspect(&file.path).map_err(|error| inspect_error(&file.path, &error))?;
        if current.file != *file {
            return Err(UiText::message("文件已移动或不可访问"));
        }
        selected_parent(scope, current.file)
    })();
    target.map_err(|error| fm_settings::localization::render(&error))
}
fn inspect_error(path: &Path, error: &std::io::Error) -> UiText {
    let path = path.display().to_string();
    if error.kind() == std::io::ErrorKind::NotFound {
        UiText::format("路径不存在：{path}", &[("path", path)])
    } else {
        UiText::format("无法读取路径 {path}：{error}", &[("path", path), ("error", error.to_string())])
    }
}
fn resolve_expanded(scope:&ReadScope,path:&Path)->Result<Target,UiText>{
 let entry=scope.inspect(path).map_err(|e|inspect_error(path,&e))?;
  resolve_entry(scope, entry)
}
fn resolve_entry(scope: &ReadScope, entry: Entry) -> Result<Target, UiText> {
 if entry.is_link{return Err(UiText::message("此路径是链接，请使用目标文件或文件夹的实际路径"))}
 if entry.is_dir{return Ok(Target{directory:entry.file,selected:None})}
 selected_parent(scope, entry.file)
}
fn selected_parent(scope:&ReadScope, file:LocatedFile)->Result<Target,UiText>{
 let parent=file.path.parent().ok_or_else(||UiText::message("文件没有可访问的父文件夹"))?;
 let directory=scope.inspect(parent).map_err(|error|UiText::format("无法读取父文件夹 {path}：{error}",
  &[("path", parent.display().to_string()), ("error", error.to_string())]))?;
 if !directory.is_dir||directory.is_link{return Err(UiText::message("文件所在位置不是可访问的普通文件夹"))}
 Ok(Target{directory:directory.file,selected:Some(file)})
}
#[cfg(test)]mod tests{
 use super::*;
 fn chinese(error: &UiText) -> String {
    fm_settings::localization::render_at(fm_settings::localization::Language::ZhCn, error)
 }
 #[test]fn missing_is_not_confused_with_permission_or_identity_refusal(){
  let path=Path::new(r"C:\owned\candidate");
  for code in [2,3]{assert!(chinese(&inspect_error(path,&std::io::Error::from_raw_os_error(code))).contains("路径不存在"));}
  for e in [std::io::Error::from_raw_os_error(5),std::io::Error::from_raw_os_error(32),std::io::Error::other("Private root name chain changed")]{
   let text=chinese(&inspect_error(path,&e));assert!(text.contains("无法读取路径"));assert!(!text.contains("路径不存在"));assert!(text.contains(&e.to_string()));
  }
 }
 #[test]fn expansion_quotes_spaces_unicode_missing_and_single_pass(){
  let base=Path::new(r"C:\owned");let lookup=|n:&str|if n.eq_ignore_ascii_case("APPDATA"){Some(OsString::from(r"C:\owned\中文 空格%literal%"))}else{None};
  let p=expand_with(Path::new(r#" "%appdata%\Kite\logs\main.log" "#),base,lookup).unwrap();
  assert_eq!(p,PathBuf::from(r"C:\owned\中文 空格%literal%\Kite\logs\main.log"));
  assert!(chinese(&expand_with(Path::new("%MISSING%/a"),base,|_|None).unwrap_err()).contains("%MISSING%"));
  assert_eq!(expand_with(Path::new("relative.log"),base,|_|None).unwrap(),base.join("relative.log"));
 }
 #[test]fn fake_appdata_file_directory_missing_and_scope_are_distinct(){
  let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root"));
  let root=base.join(format!("path-routing-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  let logs=root.join("中文 AppData/Kite/logs");std::fs::create_dir_all(&logs).unwrap();let file=logs.join("main.log");std::fs::write(&file,b"owned fixture, never user log").unwrap();
  let scope=ReadScope::private(vec![root.clone()]).unwrap();
  let lookup=|n:&str|n.eq_ignore_ascii_case("APPDATA").then(||root.join("中文 AppData").into_os_string());
  let p=expand_with(Path::new("%APPDATA%/Kite/logs/main.log"),&root,lookup).unwrap();
  let target=resolve_expanded(&scope,&p).unwrap();assert_eq!(target.directory.path,logs);assert_eq!(target.selected.unwrap().path,file);
   let literal = logs.join("report-%APPDATA%.txt");
   std::fs::write(&literal, b"owned literal percent fixture").unwrap();
   let target = resolve_typed(&scope, &literal, &root, |_| panic!("existing absolute path was expanded")).unwrap();
   assert_eq!(target.selected.unwrap().path, literal);
   let dir = target.directory;
   let picked = shell_selection_with(&scope, &dir, &[literal.clone(), file.clone()]).unwrap();
   assert_eq!(picked[0].path, literal);
   assert_eq!(picked[1].path, file);
   assert!(shell_selection_with(&scope, &dir, &[file.clone(), logs.join("gone.txt")]).is_none());
   assert!(shell_selection_with(&scope, &dir, &[root.join("outside.txt")]).is_none());
   let other = LocatedFile { path: logs.clone(), id: picked[0].id };
   assert!(shell_selection_with(&scope, &other, &[file.clone()]).is_none());
   let target = resolve_typed(&scope, &logs.join("%LOGNAME%"), &root, |name| {
       (name == "LOGNAME").then(|| OsString::from("main.log"))
   }).unwrap();
   assert_eq!(target.selected.unwrap().path, file);
  assert!(resolve_expanded(&scope,&logs).unwrap().selected.is_none());
  assert!(chinese(&resolve_expanded(&scope,&logs.join("missing.log")).unwrap_err()).contains("路径不存在"));
  let missing_error=scope.inspect(&logs.join("missing.log")).unwrap_err();
  assert_eq!(missing_error.kind(),std::io::ErrorKind::NotFound);
  assert!(matches!(missing_error.raw_os_error(),Some(2)|Some(3)));
  let outside=base.join("not-authorized");let denied=chinese(&resolve_expanded(&scope,&outside).unwrap_err());
  assert!(denied.contains("Read outside explicit private roots"));assert!(!denied.contains("路径不存在"));
  let missing=expand_with(Path::new("%APPDATA%"),&root,|_|Some(root.join("absent").into_os_string())).unwrap();assert!(chinese(&resolve_expanded(&scope,&missing).unwrap_err()).contains("路径不存在"));
 }
}
