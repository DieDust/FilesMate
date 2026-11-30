//! ZIP name decoding only. No extraction, content access, or locale mutation.
//! EFS UTF-8 is strict; a version1 Unicode Path needs its raw-name CRC.
//! An untagged legacy name has no universally recoverable encoding. The local
//! Chinese ACP936/54936 is an explicit compatibility policy, not auto-detection;
//! it must decode and round-trip exactly. Other names retain ZIP's CP437 default.
use std::io;

fn invalid(message: &'static str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }

pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 { crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1)); }
    }
    !crc
}

pub(super) fn unicode_field(field: &[u8], raw_crc: u32) -> io::Result<Option<&str>> {
    if field.is_empty() { return Err(invalid("ZIP Unicode Path field is incomplete")); }
    if field[0] != 1 { return Ok(None); }
    if field.len() < 5 { return Err(invalid("ZIP Unicode Path field is incomplete")); }
    if u32::from_le_bytes(field[1..5].try_into().unwrap()) != raw_crc { return Ok(None); }
    let name = std::str::from_utf8(&field[5..]).map_err(|_| invalid("ZIP Unicode Path field is not valid UTF-8"))?;
    validate(name)?;
    Ok(Some(name))
}

pub(super) fn validate(name: &str) -> io::Result<()> {
    if name.is_empty() || name.len() > 4096 || name.chars().any(char::is_control)
        || name.starts_with('/') || name.contains(['\\', ':'])
        || name.split('/').any(|component| component == "..") {
        return Err(invalid("ZIP entry path is invalid"));
    }
    Ok(())
}

const CP437: [u32; 128] = [0xc7,0xfc,0xe9,0xe2,0xe4,0xe0,0xe5,0xe7,0xea,0xeb,0xe8,0xef,0xee,0xec,0xc4,0xc5,0xc9,0xe6,0xc6,0xf4,0xf6,0xf2,0xfb,0xf9,0xff,0xd6,0xdc,0xa2,0xa3,0xa5,0x20a7,0x192,0xe1,0xed,0xf3,0xfa,0xf1,0xd1,0xaa,0xba,0xbf,0x2310,0xac,0xbd,0xbc,0xa1,0xab,0xbb,0x2591,0x2592,0x2593,0x2502,0x2524,0x2561,0x2562,0x2556,0x2555,0x2563,0x2551,0x2557,0x255d,0x255c,0x255b,0x2510,0x2514,0x2534,0x252c,0x251c,0x2500,0x253c,0x255e,0x255f,0x255a,0x2554,0x2569,0x2566,0x2560,0x2550,0x256c,0x2567,0x2568,0x2564,0x2565,0x2559,0x2558,0x2552,0x2553,0x256b,0x256a,0x2518,0x250c,0x2588,0x2584,0x258c,0x2590,0x2580,0x3b1,0xdf,0x393,0x3c0,0x3a3,0x3c3,0xb5,0x3c4,0x3a6,0x398,0x3a9,0x3b4,0x221e,0x3c6,0x3b5,0x2229,0x2261,0xb1,0x2265,0x2264,0x2320,0x2321,0xf7,0x2248,0xb0,0x2219,0xb7,0x221a,0x207f,0xb2,0x25a0,0xa0];
fn cp437(raw: &[u8]) -> String {
    raw.iter().map(|&byte| if byte < 128 { char::from(byte) } else { char::from_u32(CP437[(byte-128) as usize]).unwrap() }).collect()
}

#[cfg(windows)]
#[link(name="kernel32")]
unsafe extern "system" {
    fn GetACP() -> u32;
    fn MultiByteToWideChar(code: u32, flags: u32, input: *const u8, input_len: i32, output: *mut u16, output_len: i32) -> i32;
    fn WideCharToMultiByte(code: u32, flags: u32, input: *const u16, input_len: i32, output: *mut u8, output_len: i32, default_char: *const u8, used_default: *mut i32) -> i32;
}

pub(super) fn local_code_page() -> u32 {
    #[cfg(windows)] { unsafe { GetACP() } }
    #[cfg(not(windows))] { 437 }
}

fn chinese_legacy(raw: &[u8], code: u32) -> Option<String> {
    if !matches!(code, 936 | 54936) { return None; }
    #[cfg(windows)] {
        let length = i32::try_from(raw.len()).ok()?;
        // All buffers have explicit lengths; no NUL-terminated untrusted paths.
        let size = unsafe { MultiByteToWideChar(code, 8, raw.as_ptr(), length, std::ptr::null_mut(), 0) };
        if size <= 0 || size as usize > raw.len()*2 { return None; }
        let mut wide = vec![0; size as usize];
        if unsafe { MultiByteToWideChar(code, 8, raw.as_ptr(), length, wide.as_mut_ptr(), size) } != size { return None; }
        let name = String::from_utf16(&wide).ok()?;
        let mut encoded = vec![0; raw.len()];
        let mut used_default = 0;
        // No best-fit substitution; lossless round-trip is required.
        let flags = if code == 54936 { 0 } else { 0x400 };
        let default_ptr = if code == 54936 { std::ptr::null_mut() } else { &mut used_default };
        let count = unsafe { WideCharToMultiByte(code, flags, wide.as_ptr(), size, encoded.as_mut_ptr(), length, std::ptr::null(), default_ptr) };
        if count != length || used_default != 0 || encoded != raw { return None; }
        Some(name)
    }
    #[cfg(not(windows))] { let _ = raw; None }
}

pub(super) fn decode(raw: &[u8], flags: u16, unicode: Option<&str>, local: u32) -> io::Result<String> {
    let name = if flags & 0x0800 != 0 {
        let name = std::str::from_utf8(raw).map_err(|_| invalid("ZIP UTF-8 flag has an invalid UTF-8 file name"))?;
        if unicode.is_some_and(|other| other != name) { return Err(invalid("ZIP Unicode and UTF-8 file names conflict")); }
        name.to_owned()
    } else if let Some(name) = unicode {
        name.to_owned()
    } else if raw.is_ascii() {
        String::from_utf8(raw.to_vec()).unwrap()
    } else {
        chinese_legacy(raw, local).unwrap_or_else(|| cp437(raw))
    };
    validate(&name)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn standard_crc_vector() { assert_eq!(crc32(b"123456789"),0xcbf43926); }
    #[test] fn utf8_flag_never_falls_back() {
        assert_eq!(decode("中文.txt".as_bytes(),0x800,None,437).unwrap(),"中文.txt");
        assert!(decode(b"\xff.txt",0x800,None,936).is_err());
    }
    #[test] fn cp437_has_no_ansi_guess() {
        assert_eq!(decode(b"caf\x82.txt",0,None,437).unwrap(),"café.txt");
        assert_eq!(decode(b"\x82\x82.txt",0,None,437).unwrap(),"éé.txt");
        assert_eq!(decode(b"caf\x82.txt",0,None,936).unwrap(),"café.txt");
    }
    #[cfg(windows)]
    #[test] fn explicit_chinese_codepage_round_trip() {
        assert_eq!(decode(b"\xd6\xd0\xce\xc4.txt",0,None,936).unwrap(),"中文.txt");
        assert_ne!(decode(b"\xd6\xd0\xce\xc4.txt",0,None,437).unwrap(),"中文.txt");
    }
    #[test] fn unicode_extra_crc_and_version_are_not_guessed() {
        let raw=b"old.txt";let mut extra=vec![1];extra.extend(crc32(raw).to_le_bytes());extra.extend("中文.txt".as_bytes());
        assert_eq!(unicode_field(&extra,crc32(raw)).unwrap(),Some("中文.txt"));
        assert_eq!(unicode_field(&extra,crc32(b"renamed")).unwrap(),None);
        extra[0]=2;assert_eq!(unicode_field(&extra,crc32(raw)).unwrap(),None);
        extra[0]=1;extra.truncate(4);assert!(unicode_field(&extra,crc32(raw)).is_err());
    }
    #[test] fn invalid_unicode_utf8_is_not_replaced() {
        let mut field=vec![1];field.extend(crc32(b"x").to_le_bytes());field.push(255);
        assert!(unicode_field(&field,crc32(b"x")).is_err());
    }
    #[test] fn authoritative_unicode_is_checked_for_paths_and_conflicts() {
        for name in ["../escape","C:/escape","x:y","/absolute","\\\\host\\x","a/../x","a\0x","a\nx"] {
            assert!(decode(b"safe",0,Some(name),936).is_err(),"{name:?}");
        }
        assert!(decode(b"safe",0x800,Some("different"),437).is_err());
        assert_eq!(decode(b"safe",0x800,Some("safe"),437).unwrap(),"safe");
    }
    #[test] fn valid_unicode_can_override_non_utf8_raw_name() {
        assert_eq!(decode(b"\xff.txt",0,Some("文件.txt"),437).unwrap(),"文件.txt");
    }
}
