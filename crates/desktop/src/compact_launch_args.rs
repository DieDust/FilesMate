//! Strict, side-effect-free opt-in. Lexical paths are not filesystem authority.
use std::path::PathBuf;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Mode { Create, Recover }
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct LaunchArgs {
    pub root:PathBuf, pub namespace:PathBuf, pub settings:PathBuf, pub data:PathBuf, pub policy:PathBuf, pub mode:Mode,
}
pub(crate) fn parse(args:&[String])->Result<Option<LaunchArgs>,String>{
    parse_enabled(args,cfg!(feature="experimental-compact-index"))
}
fn path(value:&str,flag:&str)->Result<PathBuf,String>{
    let b=value.as_bytes();
    if b.len()<4 || !b[0].is_ascii_alphabetic() || b[1]!=b':' || b[2]!=b'\\'
        || value.contains('/') || value.chars().any(|c|c.is_control()) {
        return Err(format!("{flag} requires a plain local absolute non-volume-root path"));
    }
    // Reject ambiguous components rather than normalize a different authorization path.
    for part in value[3..].split('\\') {
        let stem=part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved=matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"CONIN$"|"CONOUT$")
            || (stem.len()==4 && (stem.starts_with("COM")||stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3],b'1'..=b'9'));
        if part.is_empty() || part=="." || part==".." || part.ends_with(['.',' '])
            || part.contains([':', '*','?','"','<','>','|']) || reserved {
            return Err(format!("{flag} contains an unsupported plain-path component"));
        }
    }
    Ok(PathBuf::from(value))
}
fn parse_enabled(args:&[String],enabled:bool)->Result<Option<LaunchArgs>,String>{
    const PREFIX:&str="--experimental-compact-";
    if !args.iter().any(|s|s.starts_with(PREFIX)){return Ok(None)}
    if !enabled{return Err("experimental compact flags require the experimental-compact-index feature".into())}
    if args.iter().any(|s|s=="--sample-root"||s=="--sample-peer"||s.starts_with("--sample-root=")||s.starts_with("--sample-peer=")){
        return Err("experimental compact and sample authority flags cannot be combined".into())
    }
    let(mut root,mut namespace,mut settings,mut data)=(None,None,None,None);
    let mut policy=None;
    let mut mode=None;
    let mut i=0;
    while i<args.len(){
        let flag=args[i].as_str();
        let slot=match flag{
            "--experimental-compact-root"=>Some(&mut root),
            "--experimental-compact-policy"=>Some(&mut policy),
            "--experimental-compact-namespace"=>Some(&mut namespace),
            "--settings-dir"=>Some(&mut settings),"--data-dir"=>Some(&mut data),
            "--experimental-compact-create"|"--experimental-compact-recover"=>{
                if mode.is_some(){return Err("exactly one compact create/recover mode is required; duplicate mode refused".into())}
                mode=Some(if flag.ends_with("-create"){Mode::Create}else{Mode::Recover});None
            },
            _ if flag.starts_with(PREFIX)=>return Err(format!("unknown experimental compact flag: {flag}")),
            _ if flag.starts_with("--settings-dir=")||flag.starts_with("--data-dir=")=>return Err("profile paths require separate flag/value arguments".into()),
            _=>None,
        };
        if let Some(slot)=slot{
            if slot.is_some(){return Err(format!("duplicate {flag}"))}
            i+=1;
            let value=args.get(i).filter(|v|!v.starts_with("--")).ok_or_else(||format!("missing value for {flag}"))?;
            *slot=Some(path(value,flag)?);
        }
        i+=1;
    }
    Ok(Some(LaunchArgs{
        root:root.ok_or("missing --experimental-compact-root")?,
        namespace:namespace.ok_or("missing --experimental-compact-namespace")?,
        settings:settings.ok_or("explicit --settings-dir required")?,
        data:data.ok_or("explicit --data-dir required")?,
        policy:policy.ok_or("missing --experimental-compact-policy")?,
        mode:mode.ok_or("exactly one --experimental-compact-create or --experimental-compact-recover required")?,
    }))
}
#[cfg(test)]mod tests{
    use super::*;
    fn args()->Vec<String>{["--experimental-compact-root",r"C:\source","--experimental-compact-namespace",r"D:\owned\namespace","--settings-dir",r"D:\profile","--data-dir",r"D:\data","--experimental-compact-policy",r"D:\policy.json","--experimental-compact-create"].into_iter().map(str::to_owned).collect()}
    #[test]fn absent_flags_keep_legacy_even_without_feature(){
        assert_eq!(parse_enabled(&["--open".into(),r"C:\source".into()],false).unwrap(),None);
        assert_eq!(parse_enabled(&["--settings-dir".into()],true).unwrap(),None);
    }
    #[test]fn explicit_complete_create_and_recover_preserve_paths(){
        let mut a=args();let c=parse_enabled(&a,true).unwrap().unwrap();assert_eq!(c.mode,Mode::Create);assert_eq!(c.policy,PathBuf::from(r"D:\policy.json"));assert_eq!(c.root,PathBuf::from(r"C:\source"));assert_eq!(c.namespace,PathBuf::from(r"D:\owned\namespace"));assert_eq!(c.settings,PathBuf::from(r"D:\profile"));assert_eq!(c.data,PathBuf::from(r"D:\data"));
        *a.last_mut().unwrap()="--experimental-compact-recover".into();assert_eq!(parse_enabled(&a,true).unwrap().unwrap().mode,Mode::Recover);
    }
    #[test]fn missing_duplicate_unknown_and_conflicting_modes_fail_closed(){
        let a=args();for i in 0..a.len(){let mut b=a.clone();b.remove(i);assert!(parse_enabled(&b,true).is_err(),"removed {i}");}
        for extra in [vec!["--experimental-compact-root",r"C:\another"],vec!["--settings-dir",r"D:\other"],vec!["--data-dir",r"D:\other"],vec!["--experimental-compact-create"],vec!["--experimental-compact-recover"],vec!["--experimental-compact-unknown"],vec!["--experimental-compact-root=C:\\x"]]{let mut b=a.clone();b.extend(extra.into_iter().map(str::to_owned));assert!(parse_enabled(&b,true).is_err());}
    }
    #[test]fn feature_off_and_sample_authority_never_fall_back(){
        assert!(parse_enabled(&args(),false).is_err());assert!(parse_enabled(&["--experimental-compact-unknown".into()],false).is_err());
        for sample in ["--sample-root","--sample-peer","--sample-root=C:\\sample"]{let mut a=args();a.push(sample.into());assert!(parse_enabled(&a,true).is_err());}
    }
    #[test]fn path_shape_rejects_ambiguous_or_unsupported_topology(){
        for bad in [r"C:\",r"relative",r"C:relative",r"\\server\share\dir",r"\\?\C:\dir",r"C:\x\..\y",r"C:\x\\y",r"C:\x\",r"C:\NUL",r"C:\COM1.txt",r"C:\x.",r"C:/dir",r"C:\x:stream","C:\\x\ny"]{let mut a=args();a[1]=bad.into();assert!(parse_enabled(&a,true).is_err(),"{bad:?}");}
        let mut a=args();a[1]=r"C:\用户\目录".into();assert!(parse_enabled(&a,true).is_ok());
    }
    #[test]fn open_is_not_root_and_unrelated_arguments_are_not_consumed(){
        let mut a=args();a.extend(["--open".into(),r"C:\different".into(),"--portable".into()]);assert_eq!(parse_enabled(&a,true).unwrap().unwrap().root,PathBuf::from(r"C:\source"));
        a.drain(0..2);assert!(parse_enabled(&a,true).is_err());
    }
}
