//! File-backed PDF source; never allocates the complete document.
use std::{collections::VecDeque, io::{self, Read, Seek, SeekFrom}, time::Instant};
pub(crate) const BLOCK_BYTES: usize = 64 * 1024;
pub(crate) const CACHE_BLOCKS: usize = 16;
pub(crate) const CACHE_BYTES: usize = BLOCK_BYTES * CACHE_BLOCKS;
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Stats {
    pub source_length:u64, pub requests:u64, pub disk_bytes:u64, pub cache_hits:u64,
    pub cached_bytes:usize, pub peak_cached_bytes:usize,
}
struct Block {start:u64,bytes:Vec<u8>}
pub(crate) struct Source<R> {
    input:R,length:u64,cache:VecDeque<Block>,stats:Stats,deadline:Option<Instant>,
}
pub(crate) fn file_length(length:u64)->io::Result<u32> {
    // FPDF_FILEACCESS uses Windows unsigned long (32 bit). Do not truncate it.
    u32::try_from(length).ok().filter(|n|*n>0)
        .ok_or_else(||io::Error::new(io::ErrorKind::InvalidInput,"PDF file length outside native file-access address range (1..=4294967295 bytes)"))
}
impl<R:Read+Seek> Source<R> {
    pub(crate) fn new(input:R,length:u64,deadline:Option<Instant>)->io::Result<Self> {
        file_length(length)?;
        Ok(Self{input,length,cache:VecDeque::new(),stats:Stats{source_length:length,..Default::default()},deadline})
    }
    pub(crate) fn stats(&self)->Stats {self.stats}
    fn check(&self)->io::Result<()> {
        if self.deadline.is_some_and(|end|Instant::now()>=end) {
            return Err(io::Error::new(io::ErrorKind::Interrupted,"PDF source read deadline reached"));
        }Ok(())
    }
    pub(crate) fn read_at(&mut self,position:u64,output:&mut[u8])->io::Result<()> {
        self.check()?;
        let end=position.checked_add(output.len()as u64).filter(|end|*end<=self.length)
            .ok_or_else(||io::Error::new(io::ErrorKind::UnexpectedEof,"PDF source read outside file"))?;
        self.stats.requests=self.stats.requests.saturating_add(1);
        if output.len() >= CACHE_BYTES {
            // Bulk image or object streams already have a PDFium-owned destination.
            // Read into it directly and keep the small, frequently revisited ranges hot.
            self.input.seek(SeekFrom::Start(position))?;
            for chunk in output.chunks_mut(BLOCK_BYTES) {
                self.fill(chunk)?;
            }
            return Ok(());
        }
        let mut offset=position;let mut destination=0;
        while offset<end {
            self.check()?;
            let start=offset/BLOCK_BYTES as u64*BLOCK_BYTES as u64;
            let block=if let Some(index)=self.cache.iter().position(|b|b.start==start) {
                self.stats.cache_hits=self.stats.cache_hits.saturating_add(1);
                self.cache.remove(index).expect("bounded cache index")
            }else{
                // Retire before allocating; the cache never temporarily holds 17 blocks.
                if self.cache.len()==CACHE_BLOCKS {
                    self.stats.cached_bytes-=self.cache.pop_back().unwrap().bytes.len();
                }
                let length=(self.length-start).min(BLOCK_BYTES as u64)as usize;
                let mut bytes=vec![0;length];self.input.seek(SeekFrom::Start(start))?;
                self.fill(&mut bytes)?;
                self.stats.cached_bytes+=length;
                self.stats.peak_cached_bytes=self.stats.peak_cached_bytes.max(self.stats.cached_bytes);
                debug_assert!(self.stats.peak_cached_bytes<=CACHE_BYTES);
                Block{start,bytes}
            };
            let local=(offset-start)as usize;let length=(end-offset).min((block.bytes.len()-local)as u64)as usize;
            output[destination..destination+length].copy_from_slice(&block.bytes[local..local+length]);
            offset+=length as u64;destination+=length;self.cache.push_front(block);
        }
        Ok(())
    }

    fn fill(&mut self, output: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < output.len() {
            self.check()?;
            match self.input.read(&mut output[done..]) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "PDF source short read")),
                Ok(n) => {
                    done += n;
                    self.stats.disk_bytes = self.stats.disk_bytes.saturating_add(n as u64);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
#[cfg(test)]mod tests {
 use super::*;use std::{io::Cursor,cell::Cell,rc::Rc,time::Duration};
 fn source(bytes:Vec<u8>)->Source<Cursor<Vec<u8>>>{let n=bytes.len()as u64;Source::new(Cursor::new(bytes),n,None).unwrap()}
 #[test]fn exact_cross_block_and_backward_reads(){let b=(0..BLOCK_BYTES*3+17).map(|n|(n%251)as u8).collect::<Vec<_>>();let mut s=source(b.clone());for(pos,len)in[(BLOCK_BYTES-5,39),(7,21),(BLOCK_BYTES*2,17),(0,1)]{let mut out=vec![0;len];s.read_at(pos as u64,&mut out).unwrap();assert_eq!(out,&b[pos..pos+len]);}}
 #[test]fn eof_boundary_and_empty_slice(){let mut s=source(vec![1,2,3]);s.read_at(3,&mut[]).unwrap();assert!(s.read_at(3,&mut[0]).is_err());assert!(s.read_at(u64::MAX,&mut[0;2]).is_err());}
 #[test]fn repeated_ranges_hit_cache_without_disk_read(){let mut s=source(vec![7;BLOCK_BYTES*2]);let mut out=[0;32];s.read_at(9,&mut out).unwrap();let disk=s.stats().disk_bytes;s.read_at(27,&mut out).unwrap();assert_eq!(s.stats().disk_bytes,disk);assert_eq!(s.stats().cache_hits,1);}
 #[test]fn whole_large_request_keeps_only_one_megabyte(){let bytes=vec![3;BLOCK_BYTES*41+9];let mut out=vec![0;bytes.len()];let mut s=source(bytes.clone());s.read_at(0,&mut out).unwrap();assert_eq!(out,bytes);assert!(s.stats().peak_cached_bytes<=CACHE_BYTES);assert!(s.stats().cached_bytes<=CACHE_BYTES);assert_eq!(s.stats().disk_bytes,out.len()as u64);}
 #[test]
 fn sequential_stream_does_not_evict_document_metadata() {
     let mut source = source(vec![7; CACHE_BYTES * 2]);
     source.read_at(0, &mut [0; 20]).unwrap();
     let mut image = vec![0; CACHE_BYTES];
     source.read_at(BLOCK_BYTES as u64, &mut image).unwrap();
     assert!(image.iter().all(|&byte| byte == 7));
     assert_eq!(source.stats().cached_bytes, BLOCK_BYTES);
     let bytes = source.stats().disk_bytes;
     source.read_at(8, &mut [0; 20]).unwrap();
     assert_eq!(source.stats().disk_bytes, bytes);
 }
 #[test]fn lru_retires_oldest_not_recent(){let mut s=source(vec![4;BLOCK_BYTES*18]);for n in 0..16{s.read_at((n*BLOCK_BYTES)as u64,&mut[0]).unwrap();}s.read_at(0,&mut[0]).unwrap();s.read_at((16*BLOCK_BYTES)as u64,&mut[0]).unwrap();assert!(s.cache.iter().any(|b|b.start==0));assert!(!s.cache.iter().any(|b|b.start==BLOCK_BYTES as u64));}
 #[test]fn real_short_read_is_not_zero_filled_success(){let mut s=Source::new(Cursor::new(vec![9;5]),100,None).unwrap();assert_eq!(s.read_at(0,&mut[0;8]).unwrap_err().kind(),io::ErrorKind::UnexpectedEof);assert_eq!(s.stats().cached_bytes,0);}
 struct Partial(Cursor<Vec<u8>>);impl Read for Partial{fn read(&mut self,b:&mut[u8])->io::Result<usize>{let n=b.len().min(3);self.0.read(&mut b[..n])}}impl Seek for Partial{fn seek(&mut self,p:SeekFrom)->io::Result<u64>{self.0.seek(p)}}
 #[test]fn partial_reads_are_completed(){let mut s=Source::new(Partial(Cursor::new(vec![8;17])),17,None).unwrap();let mut out=[0;17];s.read_at(0,&mut out).unwrap();assert_eq!(out,[8;17]);assert_eq!(s.stats().disk_bytes,17);}
 struct Broken;impl Read for Broken{fn read(&mut self,_:&mut[u8])->io::Result<usize>{Err(io::Error::from_raw_os_error(5))}}impl Seek for Broken{fn seek(&mut self,_:SeekFrom)->io::Result<u64>{Ok(0)}}
 #[test]fn io_error_retains_raw_os_code(){let mut s=Source::new(Broken,80,None).unwrap();assert_eq!(s.read_at(0,&mut[0]).unwrap_err().raw_os_error(),Some(5));}
 #[test]fn expired_budget_stops_before_io(){let mut s=Source::new(Cursor::new(vec![0;8]),8,Some(Instant::now()-Duration::from_secs(1))).unwrap();assert_eq!(s.read_at(0,&mut[0]).unwrap_err().kind(),io::ErrorKind::Interrupted);assert_eq!(s.stats().disk_bytes,0);}
 #[test]fn address_range_is_checked_not_truncated(){assert!(file_length(0).is_err());assert_eq!(file_length(20*1024*1024).unwrap(),20*1024*1024);assert_eq!(file_length(u32::MAX as u64).unwrap(),u32::MAX);assert!(file_length(u32::MAX as u64+1).is_err());}
 struct Tracked{input:Cursor<Vec<u8>>,dropped:Rc<Cell<bool>>}impl Drop for Tracked{fn drop(&mut self){self.dropped.set(true);}}impl Read for Tracked{fn read(&mut self,b:&mut[u8])->io::Result<usize>{self.input.read(b)}}impl Seek for Tracked{fn seek(&mut self,p:SeekFrom)->io::Result<u64>{self.input.seek(p)}}
 #[test]fn input_is_owned_until_source_drop(){let dropped=Rc::new(Cell::new(false));let mut s=Source::new(Tracked{input:Cursor::new(vec![1;3]),dropped:dropped.clone()},3,None).unwrap();s.read_at(0,&mut[0]).unwrap();assert!(!dropped.get());drop(s);assert!(dropped.get());}
 #[test]fn zero_and_small_files_never_allocate_a_full_block(){let mut s=source(vec![3;7]);s.read_at(2,&mut[0;3]).unwrap();assert_eq!(s.stats().peak_cached_bytes,7);assert_eq!(s.stats().source_length,7);}
}
