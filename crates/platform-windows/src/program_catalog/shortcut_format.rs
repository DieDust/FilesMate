//! A deliberately narrow extension of the ordinary link byte filter.
//! Folder translations and an uninterpreted scalar property never establish
//! launch equivalence. They may only expose current, verified fields EntryOnly.
use super::*;
const PROGRAM_FILES: [u8; 16] = [0xb6,0x63,0x5e,0x90,0xbf,0xc1,0x4e,0x49,0xb2,0x9c,0x65,0xb7,0x32,0xd3,0xd2,0x1a];
const PROGRAM_FILES_X86: [u8; 16] = [0xef,0x40,0x5a,0x7c,0xfb,0xa0,0xfc,0x4b,0x87,0x4a,0xc0,0xf2,0xe0,0xb9,0xfa,0x8e];
const HAS_EXP_ICON: u32 = 0x4000;
const DOCUMENTS:[u8;16]=[0xd0,0x9a,0xd3,0xfd,0x8f,0x23,0xaf,0x46,0xad,0xb4,0x6c,0x85,0x48,0x03,0x69,0xc7];
const VOLUME:[u8;16]=[0xb1,0x16,0x6d,0x44,0xad,0x8d,0x70,0x48,0xa7,0x48,0x40,0x2e,0xa4,0x3d,0x78,0x8c];
const SCALAR:[u8;16]=[0xe2,0x8a,0x58,0x46,0xbc,0x4c,0x38,0x43,0xbb,0xfc,0x13,0x93,0x26,0x98,0x6d,0xce];
const APP_MODEL:[u8;16]=[0x55,0x28,0x4c,0x9f,0x79,0x9f,0x39,0x4b,0xa8,0xd0,0xe1,0xd4,0x2d,0xe1,0xd5,0xf3];
const USER_FILES:[u8;16]=[0x7c,0x0f,0xce,0xf3,0x01,0x49,0xcc,0x4a,0x86,0x48,0xd5,0xd4,0x4b,0x04,0xef,0x8f];
const USER_FILES_ITEM:[u8;18]=[0x1f,0x49,0x47,0x1a,0x03,0x59,0x72,0x3f,0xa7,0x44,0x89,0xc5,0x55,0x95,0xfe,0x6b,0x30,0xee];
pub(super) struct Parsed<'a> {
    pub header:(i32,u16,Option<[u8;16]>),
    pub folder:Option<(&'a [u8],usize)>,
    pub folder_id: u32,
    pub raw_path:Option<PathBuf>,
    pub user_files: bool,
    pub entry_only: bool,
}
fn u16_at(b:&[u8],at:usize)->Option<u16> {Some(u16::from_le_bytes(b.get(at..at+2)?.try_into().ok()?))}
fn items(b:&[u8])->Option<Vec<usize>> {
    let mut at=0usize;let mut result=Vec::new();
    loop {
        let size=u16_at(b,at)? as usize;
        if size==0 {return (at+2==b.len()).then_some(result);}
        if size<3 {return None;}
        b.get(at..at.checked_add(size)?)?;result.push(at);at+=size;
    }
}
fn string_property(payload: &[u8], padded: bool, bstr: bool) -> Option<String> {
    let mut count = u32_at(payload, 0)? as usize;
    if bstr {
        if count % 2 != 0 { return None; }
        count /= 2;
    }
    if !(1..=1024).contains(&count) { return None; }
    let end = 4 + count * 2;
    let padding = payload.get(end..)?;
    if !(padding.is_empty() || padded && count % 2 == 1 && padding == [0; 2]) { return None; }
    let units: Vec<_> = payload[4..end].chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0],p[1]])).collect();
    if units.last() != Some(&0) || units[..count-1].contains(&0) { return None; }
    String::from_utf16(&units[..count-1]).ok()
}

// AppUserModel metadata from installed browsers and Office. Never interpret
// these values as a command or a launch identity. Require a unique AppID.
fn app_model_properties(storage: &[u8]) -> Option<()> {
    let mut at = 24;
    let mut seen = 0u64;
    loop {
        let length = u32_at(storage, at)? as usize;
        if length == 0 {
            return (at + 4 == storage.len() && seen & (1 << 5) != 0).then_some(());
        }
        let item = storage.get(at..at.checked_add(length)?)?;
        let id = u32_at(item, 4)?;
        let mask = 1u64.checked_shl(id)?;
        if seen & mask != 0 || item.get(8) != Some(&0) { return None; }
        seen |= mask;
        let value = item.get(13..)?;
        match (id, u32_at(item, 9)?) {
            (5 | 26 | 34, 31) | (5, 8) => {
                let text = string_property(value, true, u32_at(item, 9)? == 8)?;
                if id == 5 && (text.is_empty() || text.encode_utf16().count() > 128
                    || text.chars().any(|c| c.is_whitespace() || c.is_control())) { return None; }
            }
            (26, 72) if value.len() == 16 => (),
            (8 | 35 | 40, 11) if value == [0,0,0,0] || value == [255,255,0,0] => (),
            (12 | 18, 19) if value.len() == 4 => (),
            _ => return None,
        }
        at += length;
    }
}
fn property_store(b: &[u8], registered: bool) -> Option<(Option<[u8; 16]>, bool, bool)> {
    let mut at=8;let mut volume=None;let mut scalar=false;let mut application_id=false;
    loop {
        let size=u32_at(b,at)? as usize;
        if size == 0 {
            let valid = at + 4 == b.len() && (volume.is_some() || registered && application_id && !scalar);
            return valid.then_some((volume, scalar, application_id));
        }
        let s=b.get(at..at.checked_add(size)?)?;
        if size<28 || u32_at(s,4)?!=0x53505331 {return None;}
        if s.get(8..24)?==VOLUME && volume.is_none() {
            // Reuse the exact, previously supported VolumeId shape validator.
            let mut block=Vec::from(&[69,0,0,0,9,0,0,160][..]);
            block.extend_from_slice(s);block.extend_from_slice(&[0;4]);
            volume=Some(volume_property(&block)?);
        } else if registered && s.get(8..24)? == APP_MODEL && !application_id {
            app_model_properties(s)?;
            application_id = true;
        } else if s.get(8..24)?==SCALAR && !scalar {
            if u32_at(s,24)? as usize!=size-28 || u32_at(s,28)?!=4
                || s.get(32..37)?!=[0,31,0,0,0] || s.get(size-4..)?!=[0;4] {return None;}
            string_property(s.get(37..size-4)?, registered, false)?;
            scalar = true;
        } else {return None;}
        at+=size;
    }
}
#[cfg(test)]
fn property(b: &[u8]) -> Option<([u8; 16], bool)> {
    let (volume, scalar, _) = property_store(b, false)?;
    Some((volume?, scalar))
}
fn ansi_string(bytes: &[u8]) -> Option<String> {
    if bytes.is_ascii() { return String::from_utf8(bytes.to_vec()).ok(); }
    // Shell Link ANSI fields use the current Windows code page (e.g. CP936).
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(cp: u32, flags: u32, src: *const u8, len: i32, dst: *mut u16, cap: i32) -> i32;
    }
    let len = i32::try_from(bytes.len()).ok()?;
    let mut wide = vec![0u16; bytes.len()];
    let n = unsafe { MultiByteToWideChar(0, 8, bytes.as_ptr(), len, wide.as_mut_ptr(), len) };
    if n <= 0 { return None; }
    String::from_utf16(&wide[..n as usize]).ok()
}

fn local_info(b:&[u8])->Option<PathBuf> {
    let header=u32_at(b,4)? as usize;
    if ![28,36].contains(&header) || u32_at(b,8)?!=1 || u32_at(b,20)?!=0 {return None;}
    let volume=u32_at(b,12)? as usize;let size=u32_at(b,volume)? as usize;
    if volume<header || size<=16 || volume.checked_add(size)?>b.len() || u32_at(b,volume+4)?!=3 {return None;}
    let v=b.get(volume..volume+size)?;let label=u32_at(v,12)? as usize;
    if label==20 {
        let offset=u32_at(v,16)? as usize;if offset<20 || offset>=size {return None;}
        let mut units=Vec::new();let mut terminated=false;
        for p in v.get(offset..)?.chunks_exact(2) {let c=u16::from_le_bytes([p[0],p[1]]);if c==0 {terminated=true;break;}units.push(c);}
        if !terminated || String::from_utf16(&units).is_err() {return None;}
    } else if label<16 || label>=size || !v.get(label..)?.contains(&0) {return None;}
    let path_floor=volume+size;
    let ansi=|offset:usize|->Option<String> {
        if offset<path_floor {return None;}
        let data=b.get(offset..)?;let end=data.iter().position(|c|*c==0)?;
        ansi_string(&data[..end])
    };
    let wide=|offset:usize|->Option<String> {
        if offset<path_floor {return None;}
        let mut text=Vec::new();
        for p in b.get(offset..)?.chunks_exact(2) {let c=u16::from_le_bytes([p[0],p[1]]);if c==0 {return String::from_utf16(&text).ok();}text.push(c);}
        None
    };
    let path=if header==36 {
        if !wide(u32_at(b,32)? as usize)?.is_empty() {return None;}
        let path=wide(u32_at(b,28)? as usize)?;
        if ansi(u32_at(b,16)? as usize)?!=path || !ansi(u32_at(b,24)? as usize)?.is_empty() {return None;}
        path
    } else {
        if !ansi(u32_at(b,24)? as usize)?.is_empty() {return None;}
        ansi(u32_at(b,16)? as usize)?
    };
    let path=PathBuf::from(path);
    (native::local_path(&path) && !path.as_os_str().is_empty()).then_some(path)
}

/// Only the IconLocation string. Never ask the shell to resolve the shortcut.
pub(super) fn icon_location(bytes: &[u8]) -> Option<(String, i32)> {
    let (path, _) = string_field(bytes, 64)?;
    // Built-in shortcuts often specify -1. ExtractIconExW treats that as
    // a count query. Request the default frame and preserve other resource IDs.
    let index = u32_at(bytes, 56)? as i32;
    Some((path, if index == -1 { 0 } else { index }))
}

// Some installers omit LinkInfo but include a relative path beside the PIDL.
// This hint can supply artwork only, never a launch target.
pub(super) fn relative_icon_target(source: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let (path, flags) = string_field(bytes, 8)?;
    if flags & !0x2ff != 0 || path.contains(':') { return None; }
    let path = Path::new(&path);
    if !path.extension()?.eq_ignore_ascii_case("exe") { return None; }
    let mut resolved = source.parent()?.to_owned();
    for part in path.components() {
        match part {
            std::path::Component::Normal(name) => resolved.push(name),
            std::path::Component::CurDir => (),
            std::path::Component::ParentDir if resolved.pop() => (),
            _ => return None,
        }
    }
    match flags & 0x202 {
        0 => Some(resolved),
        // Environment-based targets must carry two matching local paths.
        // Do not expand any target variables or inspect command arguments.
        0x202 => {
            let explicit = local_icon_path(bytes, flags)?;
            resolved.as_os_str().eq_ignore_ascii_case(explicit.as_os_str()).then_some(explicit)
        }
        _ => None,
    }
}

fn string_field(bytes: &[u8], field_flag: u32) -> Option<(String, u32)> {
    if bytes.len() > MAX_BYTES || u32_at(bytes, 0)? != 76
        || bytes.get(4..20)? != [1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70] { return None; }
    let flags = u32_at(bytes, 20)?;
    if flags & field_flag == 0 { return None; }
    let mut at = if flags & 1 != 0 { 78 + usize::from(u16_at(bytes, 76)?) } else { 76 };
    if flags & 2 != 0 {
        let size = u32_at(bytes, at)? as usize;
        if size < 28 { return None; }
        at = at.checked_add(size)?;
    }
    let wide = flags & 128 != 0;
    for bit in [4,8,16,32,64] {
        if flags & bit == 0 { continue; }
        let size = usize::from(u16_at(bytes, at)?) * if wide { 2 } else { 1 };
        at += 2;
        let field = bytes.get(at..at+size)?;
        at += size;
        if bit == field_flag {
            let path = if wide {
                let units: Vec<_> = field.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
                String::from_utf16(&units).ok()?
            } else { ansi_string(field)? };
            return (!path.is_empty() && !path.chars().any(char::is_control))
                .then_some((path, flags));
        }
    }
    None
}

/// Extract only the explicit local LinkInfo target for a data-only icon read.
/// PIDLs, commands, shell properties and custom icon locations are never used.
pub(super) fn icon_target(bytes: &[u8]) -> Option<PathBuf> {
    if bytes.len() > MAX_BYTES || u32_at(bytes, 0)? != 76
        || bytes.get(4..20)? != [1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70]
    {
        return None;
    }
    let flags = u32_at(bytes, 20)?;
    if flags & 2 == 0 || flags & (0x100 | 0x200 | 0x1000 | 0x02000000) != 0 {
        return None; // No explicit LinkInfo target, environment indirection, or installer shortcut.
    }
    local_icon_path(bytes, flags)
}

fn local_icon_path(bytes: &[u8], flags: u32) -> Option<PathBuf> {
    let offset = if flags & 1 != 0 { 78 + usize::from(u16_at(bytes, 76)?) } else { 76 };
    let length = u32_at(bytes, offset)? as usize;
    if length < 28 {
        return None;
    }
    let path = local_info(bytes.get(offset..offset.checked_add(length)?)?)?;
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        .then_some(path)
}

#[cfg(test)]
pub(super) fn parse(bytes: &[u8]) -> Option<Parsed<'_>> {
    parse_shortcut(bytes, false)
}

pub(super) fn parse_shortcut(bytes:&[u8], registered: bool)->Option<Parsed<'_>> {
    if bytes.len()<76 || bytes.len()>MAX_BYTES || u32_at(bytes,0)?!=76
        || bytes.get(4..20)?!=[1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70] {return None;}
    let flags=u32_at(bytes,20)?;
    let expanded_icon = flags & HAS_EXP_ICON != 0;
    let no_known_tracking = flags & 0x00200000 != 0;
    if flags & !(0xff | HAS_EXP_ICON | 0x00200000) != 0
        || no_known_tracking && !expanded_icon
        || expanded_icon && (!registered || flags & 0x42 != 0x42) {return None;}
    let mut at=76usize;let mut idlist=None;let mut boundaries=Vec::new();let mut info=None;
    if flags&1!=0 {
        let size=u16_at(bytes,at)? as usize;at+=2;
        let data=bytes.get(at..at.checked_add(size)?)?;boundaries=items(data)?;idlist=Some(data);at+=size;
    }
    if flags&2!=0 {
        let size=u32_at(bytes,at)? as usize;if size<28 {return None;}
        info=Some(bytes.get(at..at.checked_add(size)?)?);at+=size;
    }
    for bit in [4,8,16,32,64] {
        if flags&bit!=0 {let size=u16_at(bytes,at)? as usize;at=at.checked_add(2+size*if flags&128!=0 {2}else{1})?;bytes.get(..at)?;}
    }
    let mut volume=None;let mut tracker=false;let mut scalar=false;let mut app_id=false;
    let mut properties_seen = false;
    let mut icon_seen = false;
    let mut special=None;let mut known=None;
    loop {
        let size=u32_at(bytes,at)? as usize;
        if size==0 {if at+4!=bytes.len() {return None;}break;}
        let b=bytes.get(at..at.checked_add(size)?)?;
        match u32_at(b,4)? {
            0xa0000007 if expanded_icon && !icon_seen && size == 788
                && b[8..268].contains(&0) && b[268..].chunks_exact(2).any(|p| p == [0,0]) => icon_seen = true,
            0xa0000003 if size==96 && !tracker => tracker=true,
            0xa0000009 if !properties_seen => {
                let (v, s, a) = property_store(b, registered)?;
                volume = v;
                scalar = s;
                app_id = a;
                properties_seen = true;
            },
            0xa0000005 if size==16 && special.is_none() => {
                let id=u32_at(b,8)?;
                if id!=5 && !(registered && matches!(id,38|42|u32::MAX)) { return None; }
                special=Some((u32_at(b,12)? as usize,id));
            },
            0xa000000b if size==28 && known.is_none() => {
                let id = match <[u8;16]>::try_from(b.get(8..24)?).ok()? {
                    DOCUMENTS => 5,
                    USER_FILES if registered => u32::MAX,
                    PROGRAM_FILES if registered => 38,
                    PROGRAM_FILES_X86 if registered => 42,
                    _ => return None,
                };
                known=Some((u32_at(b,24)? as usize,id));
            },
            _=>return None,
        }
        at+=size;
    }
    if special.is_some() && known.is_some() && special!=known {return None;}
    if expanded_icon != icon_seen { return None; }
    if no_known_tracking && (special.is_some() || known.is_some()) { return None; }
    let folder_id = special.or(known).map_or(0, |(_, id)| id);
    let user_files = folder_id == u32::MAX;
    if folder_id != 5 && special.is_some() && known.is_none() {return None;}
    let folder=if let Some((offset,_))=special.or(known) {
        let data=idlist?;
        if offset==0 || !boundaries.contains(&offset) {return None;}
        if user_files {
            if data.get(2) != Some(&USER_FILES_ITEM[0]) || !matches!(data.get(3), Some(0x46|0x49))
                || data.get(4..20)? != &USER_FILES_ITEM[2..] || boundaries.get(1)!=Some(&offset)
                || data.get(offset+2)!=Some(&0x74) || boundaries.iter().skip(2)
                .any(|v| !matches!(data.get(v+2),Some(0x31|0x32))) { return None; }
            None
        } else if matches!(folder_id, 38|42) {
            // This PC, drive, Program Files, then ordinary filesystem items.
            if data.get(2..4)? != [0x1f,0x50] || boundaries.get(1) != Some(&20)
                || data.get(22) != Some(&0x2f) || boundaries.get(3) != Some(&offset)
                || boundaries.iter().skip(2).any(|v| !matches!(data.get(v+2), Some(0x31|0x32))) {
                return None;
            }
            Some((data, offset))
        } else {
        // Only the built-in root item followed by filesystem items. Shell APIs
        // must still validate all three path interpretations before Load.
        if u16_at(data,0)?<20 || data.get(2..4)?!=[0x1f,0x48] || boundaries.iter().skip(1)
            .any(|v| !matches!(data.get(v+2),Some(0x31|0x32))) {return None;}
            Some((data,offset))
        }
    } else {None};
    // Do not admit the uninterpreted scalar in arbitrary non-folder links.
    if scalar && folder.is_none() && !user_files {return None;}
    let entry_only = folder.is_some() || user_files || app_id || expanded_icon;
    let raw_path=if entry_only {Some(local_info(info?)?)} else {None};
    Some(Parsed {header:(u32_at(bytes,60)? as i32,u16_at(bytes,64)?,volume),folder,folder_id,raw_path,user_files,entry_only})
}
#[cfg(test)]
mod tests {
    use super::*;
    fn put(b:&mut [u8],at:usize,v:u32) {b[at..at+4].copy_from_slice(&v.to_le_bytes());}

    #[test]
    fn registered_app_id_can_be_read_without_a_volume_property() {
        let text: Vec<u16> = "com.squirrel.Discord.Discord".encode_utf16().chain(Some(0)).collect();
        let size = 45 + text.len() * 2;
        let mut app = vec![0u8; size];
        put(&mut app, 0, size as u32);
        put(&mut app, 4, 0x53505331);
        app[8..24].copy_from_slice(&APP_MODEL);
        put(&mut app, 24, size as u32 - 28);
        put(&mut app, 28, 5);
        app[33] = 31;
        put(&mut app, 37, text.len() as u32);
        for (i, ch) in text.iter().enumerate() {
            app[41 + 2 * i..43 + 2 * i].copy_from_slice(&ch.to_le_bytes());
        }
        let block = store(&[app]);
        assert_eq!(property_store(&block, true), Some((None, false, true)));
        assert!(property_store(&block, false).is_none());
    }
    fn volume()->Vec<u8> {
        let mut b=vec![0;57];put(&mut b,0,57);put(&mut b,4,0x53505331);
        b[8..24].copy_from_slice(&VOLUME);put(&mut b,24,29);put(&mut b,28,104);b[33]=72;b
    }
    fn scalar()->Vec<u8> {
        let mut b=vec![0;51];put(&mut b,0,51);put(&mut b,4,0x53505331);
        b[8..24].copy_from_slice(&SCALAR);put(&mut b,24,23);put(&mut b,28,4);b[33]=31;
        put(&mut b,37,3);b[41]=b'o';b[43]=b'k';b
    }
    fn store(storages:&[Vec<u8>])->Vec<u8> {
        let mut b=vec![0;8];for s in storages {b.extend_from_slice(s);}b.extend_from_slice(&[0;4]);
        let size=b.len() as u32;put(&mut b,0,size);put(&mut b,4,0xa0000009);b
    }
    fn link()->Vec<u8> {
        let mut b=vec![0;76];put(&mut b,0,76);put(&mut b,20,3);put(&mut b,60,1);
        b[4..20].copy_from_slice(&[1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70]);
        let mut pidl=vec![0;28];pidl[0]=22;pidl[2]=0x1f;pidl[3]=0x48;pidl[22]=4;pidl[24]=0x32;
        b.extend_from_slice(&(pidl.len() as u16).to_le_bytes());b.extend_from_slice(&pidl);
        let mut info=vec![0;45];put(&mut info,4,28);put(&mut info,8,1);put(&mut info,12,28);put(&mut info,16,45);
        put(&mut info,28,17);put(&mut info,32,3);put(&mut info,40,16);
        info.extend_from_slice(b"C:\\Programs\\Tool.exe\0");let suffix=info.len() as u32;info.push(0);
        let size=info.len() as u32;put(&mut info,0,size);put(&mut info,24,suffix);b.extend_from_slice(&info);
        let mut special=vec![0;16];put(&mut special,0,16);put(&mut special,4,0xa0000005);put(&mut special,8,5);put(&mut special,12,22);b.extend_from_slice(&special);
        let mut known=vec![0;28];put(&mut known,0,28);put(&mut known,4,0xa000000b);known[8..24].copy_from_slice(&DOCUMENTS);put(&mut known,24,22);b.extend_from_slice(&known);
        b.extend_from_slice(&store(&[scalar(),volume()]));b.extend_from_slice(&[0;4]);b
    }
    #[test] fn bounded_multi_storage_requires_exact_formats_keys_and_scalar_types() {
        assert_eq!(property(&store(&[scalar(),volume()])),Some(([0;16],true)));
        assert_eq!(property(&store(&[volume(),scalar()])),Some(([0;16],true)));
        for s in [store(&[scalar(),scalar(),volume()]),store(&[volume(),volume()]),store(&[scalar()])] {assert!(property(&s).is_none());}
        for at in [0,4,8,24,28,32,33,34,37,41,45,47] {
            let mut s=scalar();s[at]^=if at==41 {0x80}else{1};
            if at==41 {s[42]=0xd8;} // Unpaired surrogate, not just a changed valid string.
            assert!(property(&store(&[s,volume()])).is_none(),"offset {at}");
        }
        let s=store(&[scalar(),volume()]);for end in 0..s.len() {assert!(property(&s[..end]).is_none());}
    }
    #[test]
    fn app_id_storage_is_limited_to_registered_shortcuts_and_accepts_shell_padding() {
        let mut application_id = scalar();
        application_id[8..24].copy_from_slice(&APP_MODEL);
        put(&mut application_id, 28, 5);
        application_id.extend_from_slice(&[0; 2]);
        put(&mut application_id, 0, 53);
        put(&mut application_id, 24, 25);
        let store_data = store(&[application_id.clone(), volume()]);
        assert!(property_store(&store_data, false).is_none());
        assert_eq!(property_store(&store_data, true), Some((Some([0;16]), false, true)));
        application_id[47] = 1;
        assert!(property_store(&store(&[application_id,volume()]), true).is_none());
    }
    #[test] fn documents_references_require_consistent_ids_item_boundaries_and_local_info() {
        let b=link();let p=parse(&b).unwrap();assert_eq!(p.folder.unwrap().1,22);assert!(p.raw_path.is_some());
        let special=b.windows(4).position(|v|v==0xa0000005u32.to_le_bytes()).unwrap()-4;
        let known=special+16;
        for offset in [0,1,2,21,23,26,27,28,u32::MAX] {
            let mut altered=b.clone();put(&mut altered,special+12,offset);put(&mut altered,known+24,offset);assert!(parse(&altered).is_none());
        }
        for at in [special+8,known+8,known+24,78,80,102,104] {let mut altered=b.clone();altered[at]^=1;assert!(parse(&altered).is_none(),"byte {at}");}
        let mut network=b.clone();put(&mut network,106+8,3);assert!(parse(&network).is_none());
        for (at,value) in [(106+28,16),(106+40,u32::MAX),(106+40,15),(106+40,17),(106+16,106)] {
            let mut bad=b.clone();put(&mut bad,at,value);assert!(parse(&bad).is_none());
        }
        // A non-filesystem item before Offset must be rejected before any Shell
        // conversion, even though the child tail itself remains filesystem-only.
        let mut prefix=b.clone();prefix.splice(100..100,[4,0,0x2f,0]);prefix[76..78].copy_from_slice(&32u16.to_le_bytes());
        put(&mut prefix,special+4+12,26);put(&mut prefix,known+4+24,26);assert!(parse(&prefix).is_none());
        let mut duplicate=b.clone();duplicate.splice(special..special,b[special..special+16].iter().copied());assert!(parse(&duplicate).is_none());
        let mut unknown=b.clone();put(&mut unknown,known+4,0xa000000c);assert!(parse(&unknown).is_none());
        for end in 0..b.len() {assert!(parse(&b[..end]).is_none());}
    }

    #[test]
    fn browser_app_id_with_metadata_is_bounded_and_never_used_for_general_links() {
        let mut app = scalar();
        app[8..24].copy_from_slice(&APP_MODEL);
        put(&mut app, 28, 5);
        let mut metadata = vec![0; 29];
        put(&mut metadata, 0, 29);
        put(&mut metadata, 4, 26);
        metadata[9] = 72;
        app.splice(24..24, metadata);
        put(&mut app, 0, 80);
        let valid = store(&[app.clone(), volume()]);
        assert_eq!(property_store(&valid, true), Some((Some([0;16]), false, true)));
        assert!(property_store(&valid, false).is_none());
        for (offset, value) in [(24,0), (24,255), (28,5), (33,66), (33,31), (57,26)] {
            let mut bad = app.clone();
            bad[offset] = value;
            assert!(property_store(&store(&[bad, volume()]), true).is_none());
        }
    }

    #[test]
    fn expanded_icon_is_registered_only_and_preserves_explicit_target() {
        let mut bytes = link();
        let end = 106 + u32_at(&bytes,106).unwrap() as usize;
        let literal = r"C:\Programs\图标.ico";
        let mut icon = vec![];
        icon.extend((literal.encode_utf16().count() as u16).to_le_bytes());
        for c in literal.encode_utf16() { icon.extend(c.to_le_bytes()); }
        let mut expansion = vec![0;788];
        put(&mut expansion,0,788);
        put(&mut expansion,4,0xa0000007);
        put(&mut bytes,20,0x40c3);
        put(&mut bytes,56,(-12i32) as u32);
        bytes.splice(end..end,icon.iter().copied());
        assert!(parse_shortcut(&bytes, true).is_none());
        bytes.splice(end+icon.len()..end+icon.len(),expansion);
        assert_eq!(icon_location(&bytes),Some((literal.to_owned(),-12)));
        put(&mut bytes,56,u32::MAX);
        assert_eq!(icon_location(&bytes),Some((literal.to_owned(),0)));
        assert!(parse(&bytes).is_none());
        let parsed = parse_shortcut(&bytes, true).unwrap();
        assert!(parsed.entry_only);
        assert_eq!(parsed.raw_path,icon_target(&bytes));
        for n in 0..end+icon.len() { assert!(icon_location(&bytes[..n]).is_none()); }
        bytes[end+icon.len()+4] = 1;
        assert!(parse_shortcut(&bytes, true).is_none());
    }

    #[test]
    fn relative_art_hint_cannot_become_a_launch_target() {
        for path in [r"..\app\test.exe", r"\\server\app.exe", r"D:\app.exe", "test.cmd", "foo.exe:stream.exe"] {
            let mut bytes = link();
            bytes.truncate(76);
            put(&mut bytes,20,8);
            bytes.extend((path.len() as u16).to_le_bytes());
            bytes.extend(path.as_bytes());
            assert_eq!(relative_icon_target(Path::new(r"C:\Menu\Item.lnk"),&bytes).is_some(),path.starts_with(".."));
            assert!(icon_target(&bytes).is_none());
        }
    }

    #[test]
    fn expandable_artwork_requires_agreeing_local_paths_without_expansion() {
        let source = Path::new(r"C:\Menu\Item.lnk");
        for path in [r"..\Programs\Tool.exe", r"..\Other\Tool.exe", r"..\..\Programs\Tool.exe", r"%ComSpec%"] {
            let mut bytes = link();
            put(&mut bytes,20,0x20b);
            let at = 106 + u32_at(&bytes,106).unwrap() as usize;
            bytes.splice(at..at,(path.len() as u16).to_le_bytes().into_iter().chain(path.bytes()));
            assert_eq!(relative_icon_target(source,&bytes).is_some(), path == r"..\Programs\Tool.exe");
            assert!(icon_target(&bytes).is_none());
            assert!(parse_shortcut(&bytes,true).is_none());
        }
    }

    #[test]
    fn icon_target_uses_only_explicit_local_executable() {
        let mut bytes = link();
        put(&mut bytes, 20, 3 | 0x4000);
        let expected = PathBuf::from(r"C:\Programs\Tool.exe");
        assert_eq!(icon_target(&bytes), Some(expected));
        assert!(parse(&bytes).is_none(), "icon parsing grants no launch authority");
        for flag in [0x100, 0x200, 0x1000, 0x02000000] {
            let mut indirect = bytes.clone();
            put(&mut indirect, 20, 3 | flag);
            assert!(icon_target(&indirect).is_none());
        }
        let mut network = bytes.clone();
        put(&mut network, 106 + 8, 3);
        assert!(icon_target(&network).is_none());
        let suffix = bytes.windows(4).position(|part| part == b".exe").unwrap();
        bytes[suffix..suffix + 4].copy_from_slice(b".lnk");
        assert!(icon_target(&bytes).is_none());
        assert!(icon_target(&bytes[..110]).is_none());
    }
}
