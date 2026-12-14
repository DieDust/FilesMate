//! One background owner for non-serializable migration reviews and their leases.
use super::{compat, Display};
use fm_settings::Preferences;
use std::{path::PathBuf, sync::mpsc::{self, Receiver, SyncSender}, time::{Duration, Instant}};

pub enum Command {
    Load(Preferences, u64),
    Begin(Preferences, compat::Subject, PathBuf, u64),
    Confirm(Preferences, String, u64, fm_contracts::Cancel),
    Cancel,
    Group(Preferences, String, u64),
    Open(Preferences, String, u64),
}
pub enum Event {
    Loaded(Option<compat::State>),
    Proposal(Display),
    Prepared(compat::Prepared, compat::State),
    Opened(compat::Witness),
    Expired,
}
pub struct Worker { pub tx: SyncSender<Command>, pub rx: Receiver<(u64, Result<Event,String>)> }
fn state(root:&std::path::Path,prefs:&Preferences)->Result<compat::State,String> {
    compat::Repository::new(root.to_owned())?.load(prefs)?.ok_or(fm_settings::localization::tr("没有准备好的旧数据状态").into())
}
impl Worker {
    pub fn start(root:PathBuf)->Result<Self,String> {
        let (tx,commands)=mpsc::sync_channel(8);let (events,rx)=mpsc::channel();
        std::thread::Builder::new().name("fm-legacy-review".into()).spawn(move || {
            let mut review:Option<(u64,Instant,compat::Review)>=None;
            let mut opened:Option<compat::IdentityLease>=None;
            loop {
                if review.as_ref().is_some_and(|(_,at,_)|at.elapsed()>=Duration::from_secs(300)) {
                    let epoch=review.take().unwrap().0;let _=events.send((epoch,Ok(Event::Expired)));
                }
                let command=match commands.recv_timeout(Duration::from_millis(250)) {
                    Ok(c)=>c,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>break,
                };
                let epoch=match &command {Command::Load(_,e)|Command::Begin(_,_,_,e)|Command::Confirm(_,_,e,_)|Command::Group(_,_,e)|Command::Open(_,_,e)=>*e,Command::Cancel=>{review=None;opened=None;continue;}};
                let result=(||->Result<Event,String>{match command {
                    Command::Load(prefs,_)=>{review=None;opened=None;Ok(Event::Loaded(compat::Repository::new(root.clone())?.load(&prefs)?))},
                    Command::Begin(prefs,subject,path,_)=>{
                        review=None;opened=None;let current=state(&root,&prefs)?;
                        let selected=fm_platform_windows::locate(&path).map_err(|e|e.to_string())?;
                        let catalog=if matches!(subject,compat::Subject::Tag(_)) {Some(fm_application::tag_metadata::Store::open_existing(&root)?.snapshot()?)}else{None};
                        let captured=compat::Review::capture(&current,subject,&selected,catalog.as_ref(),epoch)?;
                        let display=Display {summary:captured.summary().clone(),digest:captured.confirmation_digest().to_owned()};
                        review=Some((epoch,Instant::now(),captured));Ok(Event::Proposal(display))
                    },
                    Command::Confirm(prefs,digest,_,cancel)=>{
                        if cancel.is_cancelled(){return Err(fm_settings::localization::tr("确认所属页面已关闭").into());}
                        let (owner,_,captured)=review.take().ok_or(fm_settings::localization::tr("确认已取消或到期，请重新选择目标"))?;
                        if owner!=epoch {return Err(fm_settings::localization::tr("确认所属窗口已改变").into());}
                        let current=state(&root,&prefs)?;
                        let kind=captured.summary().get("subject").and_then(|s|s.get("kind")).and_then(|v|v.as_str()).unwrap_or("").to_owned();
                        let confirmed=captured.confirm(&digest,epoch)?;
                        let next=if kind=="tag" {
                            let mut tags=fm_application::tag_metadata::Store::open_existing(&root)?;
                            confirmed.apply_tags(&current,&mut tags,epoch,&cancel)?.complete(&current)?
                        }else{confirmed.bind_bookmark(&current,epoch)?};
                        let expected=compat::Reference::from_preferences(&prefs)?.ok_or(fm_settings::localization::tr("兼容引用已失效"))?;
                        let prepared=compat::Repository::new(root.clone())?.prepare_update(&next,&prefs,&expected)?;
                        Ok(Event::Prepared(prepared,next))
                    },
                    Command::Group(prefs,id,_)=>{
                        let current=state(&root,&prefs)?;let next=current.set_collapsed(&id,!current.collapsed_groups.contains(&id))?;
                        let expected=compat::Reference::from_preferences(&prefs)?.ok_or(fm_settings::localization::tr("兼容引用已失效"))?;
                        Ok(Event::Prepared(compat::Repository::new(root.clone())?.prepare_update(&next,&prefs,&expected)?,next))
                    },
                    Command::Open(prefs,id,_)=>{
                        let current=state(&root,&prefs)?;let lease=current.open_bookmark(&id)?;let witness=lease.captured().clone();
                        // The existing system request verifies this FileId again; release the probe lease so an associated editor can write.
                        drop(lease);Ok(Event::Opened(witness))
                    },
                    Command::Cancel=>unreachable!(),
                }})();
                if events.send((epoch,result)).is_err(){break;}
            }
            drop(opened);drop(review);
        }).map_err(|e|e.to_string())?;
        Ok(Self {tx,rx})
    }
}
