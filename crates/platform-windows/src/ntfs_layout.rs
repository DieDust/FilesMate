//! Names-only pages from the Windows SDK's FSCTL_QUERY_FILE_LAYOUT.
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;

#[derive(Clone, Debug)]
pub struct LayoutName {
    pub file: u64,
    pub parent: u64,
    pub attributes: u32,
    pub name: OsString,
}

const OUTPUT_SIZE: usize = 16;
const FILE_SIZE: usize = 40;
const NAME_SIZE: usize = 24;
const DOS_ONLY: u32 = 2;

pub(super) fn decode_page(page: &[u8], include: impl Fn(u32) -> bool,
    mut visit: impl FnMut(LayoutName) -> io::Result<()>) -> io::Result<usize>
{
    let output = page.get(..OUTPUT_SIZE).ok_or_else(invalid)?;
    let count = u32_at(output, 0) as usize;
    let mut offset = u32_at(output, 4) as usize;
    for index in 0..count {
        if offset < OUTPUT_SIZE { return Err(invalid()); }
        let remaining = page.get(offset..).ok_or_else(invalid)?;
        let file = remaining.get(..FILE_SIZE).ok_or_else(invalid)?;
        if u32_at(file, 0) != 1 { return Err(invalid()); }
        let next = u32_at(file, 4) as usize;
        if (next == 0) != (index + 1 == count) || (next != 0 && next < FILE_SIZE) { return Err(invalid()); }
        let extent = if next == 0 { remaining.len() } else { next };
        let entry = remaining.get(..extent).ok_or_else(invalid)?;
        let attrs = u32_at(file, 12);
        if include(attrs) {
            let file_id = u64_at(file, 16);
            let first_name = u32_at(file, 24) as usize;
            visit_names(entry, first_name, file_id, attrs, &mut visit)?;
        }
        offset = offset.checked_add(next).ok_or_else(invalid)?;
    }
    Ok(count)
}

fn visit_names(entry: &[u8], mut offset: usize, file: u64, attributes: u32,
    visit: &mut impl FnMut(LayoutName) -> io::Result<()>) -> io::Result<()>
{
    while offset != 0 {
        if offset < FILE_SIZE { return Err(invalid()); }
        let tail = entry.get(offset..).ok_or_else(invalid)?;
        let header = tail.get(..NAME_SIZE).ok_or_else(invalid)?;
        let next = u32_at(header, 0) as usize;
        let flags = u32_at(header, 4);
        let parent = u64_at(header, 8);
        let length = u32_at(header, 16) as usize;
        if length % 2 != 0 || length == 0 || length > 510 { return Err(invalid()); }
        if next != 0 && (next < NAME_SIZE + length || next > tail.len()) { return Err(invalid()); }
        let name = tail.get(NAME_SIZE..NAME_SIZE + length).ok_or_else(invalid)?;
        if flags & 3 != DOS_ONLY {
            let mut units = [0u16; 255];
            for (out, input) in units.iter_mut().zip(name.chunks_exact(2)) {
                *out = u16::from_le_bytes([input[0], input[1]]);
            }
            visit(LayoutName { file, parent, attributes, name: OsString::from_wide(&units[..length / 2]) })?;
        }
        offset = if next == 0 { 0 } else { offset.checked_add(next).ok_or_else(invalid)? };
    }
    Ok(())
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "Invalid NTFS file layout page") }

fn u32_at(bytes: &[u8], at: usize) -> u32 { u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) }

fn u64_at(bytes: &[u8], at: usize) -> u64 { u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) }

#[cfg(test)]
mod tests {
    use super::*;

    fn names_page() -> Vec<u8> {
        let mut page = vec![0u8; OUTPUT_SIZE + FILE_SIZE + 3 * 40];
        page[..4].copy_from_slice(&1u32.to_le_bytes());
        page[4..8].copy_from_slice(&(OUTPUT_SIZE as u32).to_le_bytes());
        let file = &mut page[OUTPUT_SIZE..];
        file[..4].copy_from_slice(&1u32.to_le_bytes());
        file[12..16].copy_from_slice(&32u32.to_le_bytes());
        file[16..24].copy_from_slice(&90u64.to_le_bytes());
        file[24..28].copy_from_slice(&(FILE_SIZE as u32).to_le_bytes());
        for (index, (name, flags, parent)) in [("Word", 1u32, 7u64), ("DOC~1", 2, 7), ("副本", 0, 12)].into_iter().enumerate() {
            let start = FILE_SIZE + index * 40;
            let item = &mut file[start..start + 40];
            item[..4].copy_from_slice(&(if index == 2 { 0u32 } else { 40u32 }).to_le_bytes());
            item[4..8].copy_from_slice(&flags.to_le_bytes());
            item[8..16].copy_from_slice(&parent.to_le_bytes());
            let names: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            item[16..20].copy_from_slice(&(names.len() as u32).to_le_bytes());
            item[NAME_SIZE..NAME_SIZE + names.len()].copy_from_slice(&names);
        }
        page
    }

    #[test]
    fn keeps_distinct_real_links_and_drops_only_dos_alias() {
        let mut names = Vec::new();
        let count = decode_page(&names_page(), |_| true, |name| { names.push(name); Ok(()) }).unwrap();
        assert_eq!(count, 1);
        assert_eq!(names.len(), 2);
        assert_eq!(names[0].file, names[1].file);
        assert_eq!(names[0].attributes, 32);
        assert_eq!((names[0].parent, names[0].name.to_str()), (7, Some("Word")));
        assert_eq!((names[1].parent, names[1].name.to_str()), (12, Some("副本")));
    }

    #[test]
    fn malformed_offsets_do_not_escape_the_page() {
        let mut page = names_page();
        page[OUTPUT_SIZE + FILE_SIZE..OUTPUT_SIZE + FILE_SIZE + 4].copy_from_slice(&1u32.to_le_bytes());
        assert!(decode_page(&page, |_| true, |_| Ok(())).is_err());
        assert!(decode_page(&names_page()[..48], |_| true, |_| Ok(())).is_err());
    }
}
