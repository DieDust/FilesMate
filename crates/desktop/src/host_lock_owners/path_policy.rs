//! Lexical validation before native I/O. UNC/device/relative paths never probe a server.
use std::path::{Path,PathBuf};
pub fn normalize(path:&Path)->Result<(PathBuf,bool),String>{
 let text=path.to_str().ok_or("Owner path is not valid Unicode")?;
 if text.encode_utf16().count()>32767 || text.chars().any(|c|c.is_control()||matches!(c,'*'|'?'|'"'|'<'|'>'|'|')) && !text.starts_with(r"\\?\") {return Err("Invalid owner-query path".into())}
 let plain=text.strip_prefix(r"\\?\").unwrap_or(text);let b=plain.as_bytes();
 if b.len()<3||!b[0].is_ascii_alphabetic()||b[1]!=b':'||!matches!(b[2],b'\\'|b'/'){return Err("Owner queries support explicit local drive paths; UNC/device/relative paths are unsupported".into())}
 let value=plain.replace('/',"\\");let tail=&value[3..];
 if tail.chars().any(|c|c.is_control()||matches!(c,':'|'*'|'?'|'"'|'<'|'>'|'|')){return Err("Invalid owner-query path component".into())}
 if !tail.is_empty() && tail.trim_end_matches('\\').split('\\').any(|s|s.is_empty()||s=="."||s==".."||s.ends_with(['.',' '])){return Err("Ambiguous owner-query path component".into())}
 let root=tail.is_empty();let mut value=value;if value.ends_with('\\')&&!root{value.pop();}
 Ok((PathBuf::from(value),root))
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn roots_are_explicit_local_and_normalized(){for input in [r"C:\",r"E:\","E:/",r"\\?\E:\"]{let(p,root)=normalize(Path::new(input)).unwrap();assert!(root);assert_eq!(p.to_string_lossy().len(),3)}}
 #[test]fn files_and_directories_keep_their_spelling(){for p in [r"E:\owned\报告.txt",r"C:\folder",r"\\?\E:\folder\file.txt"]{assert!(!normalize(Path::new(p)).unwrap().1)}}
 #[test]fn refuses_nonlocal_and_ambiguous_before_io(){for p in [r"\\server\share",r"\\?\UNC\server\share",r"\\.\PhysicalDrive0",r"\\?\Volume{abc}\",r"E:relative","relative",r"E:\..\other",r"E:\file:stream",r"E:\trailing.",r"E:\folder\\file"]{assert!(normalize(Path::new(p)).is_err(),"{p}")}}
}
