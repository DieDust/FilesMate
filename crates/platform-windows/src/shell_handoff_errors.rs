//! Bounded failure-only receipt. No EOF wait, background readers or file contents.
use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
const MAGIC: &[u8] = b"FMHANDOFF1:";
const MESSAGE_LIMIT: usize = 2048;
const BUFFER_LIMIT: usize = 8192;
#[link(name="kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(handle:*mut std::ffi::c_void,buffer:*mut std::ffi::c_void,
        size:u32,read:*mut u32,available:*mut u32,left:*mut u32)->i32;
}
fn receipt(id:u64,message:&str)->Vec<u8> {
    let mut end=message.len().min(MESSAGE_LIMIT);
    while !message.is_char_boundary(end){end-=1;}
    let message=&message[..end];
    let mut bytes=format!("FMHANDOFF1:{id:016x}:{:04x}:",message.len()).into_bytes();
    bytes.extend_from_slice(message.as_bytes());bytes
}
pub(super) fn emit(id:u64,message:&str) {
    let _=std::io::stderr().write_all(&receipt(id,message));
}
#[derive(Default)]
pub(super) struct Buffer(Vec<u8>);
impl Buffer {
    fn append(&mut self,bytes:&[u8]) {
        if bytes.len()>=BUFFER_LIMIT {self.0.clear();self.0.extend_from_slice(&bytes[bytes.len()-BUFFER_LIMIT..]);return;}
        let excess=(self.0.len()+bytes.len()).saturating_sub(BUFFER_LIMIT);
        self.0.drain(..excess);self.0.extend_from_slice(bytes);
    }
    pub(super) fn drain(&mut self,pipe:&mut std::process::ChildStderr) {
        // At most 8 KiB per poll even if an extension writes continuously.
        let mut budget=BUFFER_LIMIT;
        while budget>0 {
            let mut available=0;
            let ok=unsafe{PeekNamedPipe(pipe.as_raw_handle(),std::ptr::null_mut(),0,
                std::ptr::null_mut(),&mut available,std::ptr::null_mut())};
            if ok==0 || available==0 {break;}
            let mut bytes=[0u8;4096];
            let count=(available as usize).min(bytes.len()).min(budget);
            match pipe.read(&mut bytes[..count]) {
                Ok(0)|Err(_)=>break,
                Ok(n)=>{self.append(&bytes[..n]);budget-=n;}
            }
        }
    }
    pub(super) fn message(&self,id:u64)->Option<String> {
        for start in (0..self.0.len()).rev() {
            let tail=&self.0[start..];
            if !tail.starts_with(MAGIC){continue;}
            let data=&tail[MAGIC.len()..];
            if data.len()<22 || data[16]!=b':' || data[21]!=b':' {continue;}
            let Some(actual)=std::str::from_utf8(&data[..16]).ok().and_then(|s|u64::from_str_radix(s,16).ok()) else{continue};
            let Some(length)=std::str::from_utf8(&data[17..21]).ok().and_then(|s|usize::from_str_radix(s,16).ok()) else{continue};
            if actual!=id || length==0 || length>MESSAGE_LIMIT || data.len()<22+length {continue;}
            let Some(message)=std::str::from_utf8(&data[22..22+length]).ok() else{continue};
            // Do not inject control characters into the status line.
            return Some(message.chars().map(|c|if c.is_control(){' '}else{c}).collect());
        }
        None
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn exact_request_failure_survives_noise() {
        let mut b=Buffer::default();b.append(b"unrelated extension diagnostic\n");
        b.append(&receipt(42,"Windows error 0x80070005: access denied"));
        assert!(b.message(42).unwrap().contains("0x80070005"));assert_eq!(b.message(43),None);
    }
    #[test] fn malformed_and_truncated_frames_do_not_become_errors() {
        let mut b=Buffer::default();b.append(b"FMHANDOFF1:000000000000002a:ffff:bad");assert_eq!(b.message(42),None);
        let full=receipt(42,"longer message");let mut b=Buffer::default();b.append(&full[..full.len()-2]);assert_eq!(b.message(42),None);
    }
    #[test] fn utf8_is_bounded_without_broken_codepoints() {
        let mut b=Buffer::default();b.append(&receipt(42,&"无法打开".repeat(3000)));
        let message=b.message(42).unwrap();assert!(message.len()<=MESSAGE_LIMIT);assert!(!message.contains('\u{fffd}'));
    }
    #[test] fn memory_and_control_characters_bounded() {
        let mut b=Buffer::default();b.append(&vec![b'x';100_000]);assert_eq!(b.0.len(),BUFFER_LIMIT);
        b.append(&receipt(42,"denied\nnext\u{1b}"));assert_eq!(b.message(42).unwrap(),"denied next ");assert!(b.0.len()<=BUFFER_LIMIT);
    }
    #[test] fn receipt_writer_child() {
        if std::env::var_os("FM_P98_RECEIPT_CHILD").is_some(){emit(42,"mock Windows failure 0x80070483");}
    }
    #[test] fn real_child_pipe_drains_without_eof_wait() {
        let module=module_path!().split_once("::").map(|(_,m)|m).unwrap_or(module_path!());
        let test_name=format!("{module}::receipt_writer_child");
        let mut child=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact",test_name.as_str(),"--nocapture"])
            .env("FM_P98_RECEIPT_CHILD","1").stderr(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let mut pipe=child.stderr.take().unwrap();let mut b=Buffer::default();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        loop{b.drain(&mut pipe);if child.try_wait().unwrap().is_some(){b.drain(&mut pipe);break;}
            assert!(std::time::Instant::now()<deadline);std::thread::sleep(std::time::Duration::from_millis(10));}
        assert_eq!(b.message(42).unwrap(),"mock Windows failure 0x80070483");
    }
    #[test] fn slow_receipt_writer_child() {
        if std::env::var_os("FM_P98_RECEIPT_CHILD").is_some(){
            emit(42,"writer still open");
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }
    #[test] fn live_child_writer_does_not_block_drain() {
        let module=module_path!().split_once("::").map(|(_,m)|m).unwrap_or(module_path!());
        let test_name=format!("{module}::slow_receipt_writer_child");
        let mut child=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact",test_name.as_str(),"--nocapture"])
            .env("FM_P98_RECEIPT_CHILD","1").stderr(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let mut pipe=child.stderr.take().unwrap();let mut b=Buffer::default();
        let start=std::time::Instant::now();
        while b.message(42).is_none() && start.elapsed()<std::time::Duration::from_secs(3) {
            b.drain(&mut pipe);std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let elapsed=start.elapsed();let still_running=child.try_wait().unwrap().is_none();
        child.wait().unwrap();
        assert_eq!(b.message(42).unwrap(),"writer still open");
        assert!(still_running,"drain waited for child exit");
        assert!(elapsed<std::time::Duration::from_secs(1));
    }
}
