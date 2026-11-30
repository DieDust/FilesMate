//! Bounded snapshots of source-owned Shell helper IStreams, never live foreign streams.
use super::*;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
pub(super) fn snapshot(stream:&IStream)->WResult<Vec<u8>> {
    unsafe {
        let copy=stream.Clone()?;
        let mut stat=STATSTG::default();copy.Stat(&mut stat,STATFLAG_NONAME)?;
        let size=usize::try_from(stat.cbSize).map_err(|_|windows::core::Error::from_hresult(BAD_FORMAT))?;
        if size==0 || size>private_formats::MAX_SINGLE_BYTES {return Err(BAD_FORMAT.into());}
        copy.Seek(0,STREAM_SEEK_SET,None)?;
        let mut bytes=Vec::new();bytes.try_reserve_exact(size).map_err(|_|windows::core::Error::from_hresult(HRESULT(0x8007000eu32 as i32)))?;bytes.resize(size,0);
        let mut offset=0;
        while offset<size {
            let request=(size-offset).min(65536) as u32;let mut got=0;
            copy.Read(bytes[offset..].as_mut_ptr().cast(),request,Some(&mut got)).ok()?;
            if got==0 || got>request {return Err(BAD_FORMAT.into());}offset+=got as usize;
        }
        Ok(bytes)
    }
}
pub(super) fn from_bytes(bytes:&[u8])->WResult<IStream>{
    if bytes.is_empty() || bytes.len()>private_formats::MAX_SINGLE_BYTES{return Err(BAD_FORMAT.into());}
    unsafe {
        let stream=CreateStreamOnHGlobal(HGLOBAL(std::ptr::null_mut()),true)?;
        let mut written=0;stream.Write(bytes.as_ptr().cast(),bytes.len() as u32,Some(&mut written)).ok()?;
        if written as usize!=bytes.len(){return Err(BAD_FORMAT.into());}
        stream.Seek(0,STREAM_SEEK_SET,None)?;Ok(stream)
    }
}
