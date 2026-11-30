//! Small, retained-fixture probe of the production actor; no desktop input.
use fm_contracts::*;
use fm_directory::service::{Client, Command};
use std::{path::PathBuf, sync::mpsc, time::{Duration, Instant}};

#[cfg(windows)]
mod metrics {
    use std::ffi::c_void;
    #[repr(C)] #[derive(Default)] struct FileTime { low: u32, high: u32 }
    #[repr(C)] #[derive(Default)] struct Memory {
        cb: u32, faults: u32, peak_ws: usize, ws: usize, peak_paged: usize,
        paged: usize, peak_nonpaged: usize, nonpaged: usize, pagefile: usize, peak_pagefile: usize,
    }
    #[link(name="kernel32")] unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(h:*mut c_void,c:*mut FileTime,e:*mut FileTime,k:*mut FileTime,u:*mut FileTime)->i32;
        fn K32GetProcessMemoryInfo(h:*mut c_void,m:*mut Memory,size:u32)->i32;
    }
    pub fn sample()->(f64,usize,usize) {
        let (mut c,mut e,mut k,mut u)=(FileTime::default(),FileTime::default(),FileTime::default(),FileTime::default());
        let mut m=Memory::default();m.cb=std::mem::size_of::<Memory>() as u32;
        unsafe {let h=GetCurrentProcess();assert_ne!(GetProcessTimes(h,&mut c,&mut e,&mut k,&mut u),0);assert_ne!(K32GetProcessMemoryInfo(h,&mut m,std::mem::size_of::<Memory>() as u32),0);}
        let value=|t:FileTime|((t.high as u64)<<32)|t.low as u64;
        ((value(k)+value(u)) as f64/10_000.,m.ws,m.peak_ws)
    }
}
#[cfg(not(windows))] mod metrics {pub fn sample()->(f64,usize,usize){(0.,0,0)}}

fn measure(rx:&mpsc::Receiver<DirectoryUpdate>,phase:&str,ticket:Ticket,require_loading:bool,action:impl FnOnce(),accept:impl Fn(&ViewSummary)->bool)->ViewSummary {
    let before=metrics::sample();let began=Instant::now();action();
    let (mut views,mut revisions,mut cached,mut metadata_rows)=(0,0,0,0);
    let mut first=None;let mut last_revision=None;let mut loading_observed=false;
    let deadline=began+Duration::from_secs(45);
    loop {
        let event=rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("probe deadline");
        match event {
            DirectoryUpdate::View(v) if v.ticket==ticket=>{
                loading_observed|=v.state==LoadState::Loading;
                views+=1;cached+=v.cached_rows.len();
                if last_revision!=Some(v.revision){revisions+=1;last_revision=Some(v.revision);}
                if first.is_none() && !v.cached_rows.is_empty(){first=Some(began.elapsed().as_secs_f64()*1000.);}
                if v.state==LoadState::Complete && (!require_loading || loading_observed) && accept(&v) {
                    let after=metrics::sample();
                    println!("{}",serde_json::json!({"phase":phase,"ticket":v.ticket,"loading_observed":loading_observed,"revision":v.revision,"memory_revision":v.memory_revision,"total":v.total,"issues":v.issues,"first_rows_ms":first,"structure_ms":began.elapsed().as_secs_f64()*1000.,"cpu_ms":after.0-before.0,"working_set_bytes":after.1,"process_peak_ws_bytes":after.2,"view_updates":views,"projection_revisions":revisions,"cached_rows_sent":cached,"metadata_rows_sent":metadata_rows,"rows":v.rows,"unknown":v.unknown,"state":v.state}));
                    return v;
                }
            }
            DirectoryUpdate::Metadata{ticket:event_ticket,rows,..} if event_ticket==ticket=>metadata_rows+=rows.len(),
            DirectoryUpdate::Error{ticket:event_ticket,message,..} if event_ticket==ticket=>panic!("directory error: {message}"),
            _=>{}
        }
    }
}
fn main() {
    let args=std::env::args_os().collect::<Vec<_>>();
    let root=PathBuf::from(&args[1]);let cache=PathBuf::from(&args[2]);
    let expected=args[3].to_str().unwrap().parse::<usize>().unwrap();
    let roots=std::fs::read_dir(&root).unwrap().count();
    let client=Client::start(cache).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
    let v=measure(&rx,"open",ticket,false,||client.send(Command::Open{ticket,path:root,expected:None,cancel:Cancel::default(),reply}).unwrap(),|v|v.rows==roots);
    let expand=|how|client.send(Command::Expand{ticket,row:v.root,how,cancel:Cancel::default()}).unwrap();
    measure(&rx,"expand_all",ticket,false,||expand(Expansion::All),|v|v.rows==expected);
    measure(&rx,"collapse",ticket,false,||expand(Expansion::Collapse),|v|v.rows==roots);
    measure(&rx,"reexpand_all",ticket,false,||expand(Expansion::All),|v|v.rows==expected);
    // A new generation excludes queued reexpand snapshots; observe this refresh loading first.
    let refresh_ticket=Ticket{generation:ticket.generation+1,..ticket};
    measure(&rx,"refresh",refresh_ticket,true,||client.send(Command::Refresh{ticket:refresh_ticket,cancel:Cancel::default()}).unwrap(),|v|v.rows==expected);
    client.send(Command::Close(1)).unwrap();
}
