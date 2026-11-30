//! Compatibility for the exact legacy registered Shell command, not general CLI cleanup.
//! Keep the registration/journal unchanged. Authorize/inspect the recovered path normally.
use std::path::{Component, Path, Prefix};

pub(crate) fn normalize_registered_open(args: &mut [String]) -> bool {
    let Some(raw) = raw_command_line() else { return false; };
    let Some(path) = recover_registered_open(args, &raw) else { return false; };
    args[3] = path;
    true
}

/// Exact registered command syntax carries a literal filesystem name, not an
/// address-bar expression. This grants no access; callers must still authorize it.
pub(crate) fn registered_open_literal(args:&[String])->Option<std::path::PathBuf>{
    literal_registered_open(args,&raw_command_line()?).map(std::path::PathBuf::from)
}
fn literal_registered_open(args:&[String],raw:&str)->Option<String>{
    if args.len()!=4||args[1]!="--installed"||args[2]!="--open"
        ||args[0].contains(['"','\0','\r','\n']) {return None;}
    let prefix=format!("\"{}\" --installed --open \"",args[0]);
    let literal=raw.strip_prefix(&prefix)?.strip_suffix('"')?;
    if literal.contains(['"','\0','\r','\n'])||!filesystem_absolute(literal){return None;}
    if args[3]!=literal&&recover_registered_open(args,raw).as_deref()!=Some(literal){return None;}
    Some(literal.to_owned())
}

fn filesystem_absolute(path: &str) -> bool {
    Path::new(path).is_absolute() && matches!(Path::new(path).components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(_, _)
            | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_, _)))
}

pub(crate) fn recover_registered_open(args: &[String], raw: &str) -> Option<String> {
    // Both existing registration producers use this precise four-argument contract.
    // Private/profile flags, extra arguments, aliases, and unquoted commands stay untouched.
    if args.len() != 4 || args[1] != "--installed" || args[2] != "--open"
        || !args[3].ends_with('"') || args[0].contains(['"', '\0', '\r', '\n']) {
        return None;
    }
    let prefix = format!("\"{}\" --installed --open \"", args[0]);
    let literal = raw.strip_prefix(&prefix)?.strip_suffix('"')?;
    if literal.contains(['"', '\0', '\r', '\n']) || !filesystem_absolute(literal) {
        return None;
    }
    let slashes = literal.bytes().rev().take_while(|b| *b == b'\\').count();
    if slashes == 0 || slashes % 2 == 0 { return None; }
    // Match the actual Windows/Rust decoding, rather than trimming a suspicious value.
    let decoded = format!("{}{}\"", &literal[..literal.len()-slashes], "\\".repeat(slashes/2));
    if args[3] != decoded { return None; }
    Some(literal.to_owned())
}

#[cfg(windows)]
fn raw_command_line() -> Option<String> {
    #[link(name="kernel32")]
    unsafe extern "system" { fn GetCommandLineW() -> *const u16; }
    let ptr = unsafe { GetCommandLineW() };
    if ptr.is_null() { return None; }
    let mut len = 0;
    while len < 32768 && unsafe { *ptr.add(len) } != 0 { len += 1; }
    if len == 32768 { return None; }
    String::from_utf16(unsafe { std::slice::from_raw_parts(ptr, len) }).ok()
}
#[cfg(not(windows))]
fn raw_command_line() -> Option<String> { None }

#[cfg(test)]
mod tests {
    use super::*;
    fn pair(path: &str) -> (Vec<String>, String) {
        let exe = r"C:\Program Files\FilesMate\filesmate_rust.exe";
        let n=path.bytes().rev().take_while(|b|*b==b'\\').count();
        let decoded=if n%2==1 {format!("{}{}\"",&path[..path.len()-n],"\\".repeat(n/2))} else {path.into()};
        (vec![exe.into(),"--installed".into(),"--open".into(),decoded],format!("\"{exe}\" --installed --open \"{path}\""))
    }
    #[test] fn root_legacy_literal_is_recovered_exactly(){let(a,r)=pair(r"C:\");assert_eq!(recover_registered_open(&a,&r).as_deref(),Some(r"C:\"));}
    #[test] fn spaces_unicode_and_symbols_preserved(){for p in [r"C:\folder with spaces\",r"C:\目录 & 100% [1]\",r"C:\a+b;=\"]{let(a,r)=pair(p);assert_eq!(recover_registered_open(&a,&r).as_deref(),Some(p));}}
    #[test] fn unc_and_extended_parse_only(){for p in [r"\\server\share\",r"\\server\share\folder with spaces\",r"\\?\C:\",r"\\?\UNC\server\share\"]{let(a,r)=pair(p);assert_eq!(recover_registered_open(&a,&r).as_deref(),Some(p));}}
    #[test] fn odd_multiple_trailing_slashes_preserved(){let p=r"C:\test\\\";let(a,r)=pair(p);assert_eq!(recover_registered_open(&a,&r).as_deref(),Some(p));}
    #[test] fn ordinary_nontrailing_path_untouched(){let(a,r)=pair(r"C:\folder with spaces");assert_eq!(recover_registered_open(&a,&r),None);}
    #[test] fn correct_cli_escaping_untouched(){let(mut a,r)=pair(r"C:\\");a[3]=r"C:\".into();assert_eq!(recover_registered_open(&a,&r),None);}
    #[test] fn namespace_relative_device_not_reinterpreted(){for p in [r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\",r"shell:Downloads\",r"relative\",r"C:relative\",r"\\.\PhysicalDrive0\",r"\\?\GLOBALROOT\Device\x\"]{let(a,r)=pair(p);assert_eq!(recover_registered_open(&a,&r),None,"{p}");}}
    #[test] fn private_or_extra_arguments_untouched(){let(mut a,r)=pair(r"C:\");a.push("--sample-root".into());a.push(r"C:\private".into());assert_eq!(recover_registered_open(&a,&r),None);}
    #[test] fn wrong_mode_or_order_untouched(){let(a,r)=pair(r"C:\");for (i,v) in [(1,"--portable"),(2,"--data-dir")]{let mut b=a.clone();b[i]=v.into();assert_eq!(recover_registered_open(&b,&r),None);}}
    #[test] fn internal_quote_controls_untouched(){for p in ["C:\\bad\"quote\\","C:\\bad\rname\\","C:\\bad\nname\\","C:\\bad\0name\\"]{let(a,r)=pair(p);assert_eq!(recover_registered_open(&a,&r),None);}}
    #[test] fn raw_mismatch_or_unquoted_executable_untouched(){let(a,r)=pair(r"C:\");for b in [r.replacen("C:","D:",1),r.trim_start_matches('"').to_owned(),format!("{r} extra"),format!("{r} ")]{assert_eq!(recover_registered_open(&a,&b),None);}}
    #[test] fn fabricated_decoded_argument_untouched(){let(mut a,r)=pair(r"C:\");a[3]="D:\"".into();assert_eq!(recover_registered_open(&a,&r),None);}
    #[test] fn no_argument_is_never_synthesized(){assert_eq!(recover_registered_open(&[],""),None);}
    #[test] fn registered_percent_environment_names_are_literal(){
        for path in [r"C:\%APPDATA%\report.txt",r"C:\%NOT_DEFINED%\",r"C:\100% ready\%TEMP%\item.txt",r"C:\中文 %PATH% [1]\"] {
            let(a,r)=pair(path);assert_eq!(literal_registered_open(&a,&r).as_deref(),Some(path));
        }
    }
    #[test] fn plain_cli_and_private_flags_keep_the_existing_expansion_route(){
        let (a,r)=pair(r"C:\%APPDATA%\");let plain=vec![a[0].clone(),"--open".into(),"%APPDATA%".into()];
        assert!(literal_registered_open(&plain,&r).is_none());
        let mut private=a;private.extend(["--settings-dir".into(),r"C:\owned".into()]);assert!(literal_registered_open(&private,&r).is_none());
    }
    #[test] fn literal_route_requires_exact_command_and_decoded_path(){
        let(a,r)=pair(r"C:\%TEMP%\file.txt");
        for wrong in [format!("{r} extra"),r.trim_start_matches('"').to_owned(),r.replace("--installed","--portable")]{assert!(literal_registered_open(&a,&wrong).is_none());}
        let mut a=a;a[3]=r"C:\different".into();assert!(literal_registered_open(&a,&r).is_none());
    }

}
