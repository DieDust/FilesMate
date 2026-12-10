//! Explicit experimental desktop pane ownership. No Global exists on the default
//! path. The desktop supervisor must poll even when all Browser handles vanished.
use crate::{Browser,pane_commands::{CapturePort,PaneId,PaneRegistry,RegistryError}};
use fm_application::{DirectoryCommand,compact_desktop_owner::Handle,compact_pane::{Intent,Event}};
use gpui::{App,AppContext,Global,WeakEntity};
use std::collections::{BTreeMap,BTreeSet};

struct Dispatch {
    registry:PaneRegistry,
    owners:BTreeMap<PaneId,WeakEntity<Browser>>,
    closing:BTreeSet<PaneId>,
    lifetimes:BTreeMap<PaneId,fm_contracts::Cancel>,
    // One visible last error per active pane, not an unbounded event history.
    errors:BTreeMap<PaneId,String>,
    interactive_last:Option<std::time::Instant>,
    interactive_until:Option<std::time::Instant>,
    fast_poll_active:bool,
    push_wake_installed:bool,
}
impl Global for Dispatch{}
impl Dispatch{
    fn close(&mut self,id:PaneId)->Result<(),String>{
        if !self.owners.contains_key(&id){return Err("unknown desktop pane".into())}
        // Intent remains latched even if the Pane lock is temporarily busy.
        self.closing.insert(id);
        self.registry.begin_close(id).map_err(|e|{let e=e.to_string();self.errors.insert(id,e.clone());e})
    }
    fn active(&self,id:PaneId)->Result<(),String>{
        if !self.owners.contains_key(&id){return Err("unknown desktop pane".into())}
        if self.closing.contains(&id){return Err("desktop pane is closing".into())}Ok(())
    }
}
pub(crate) fn create(owner:WeakEntity<Browser>,handle:Handle,lifetime:fm_contracts::Cancel,cx:&mut App)->Result<PaneId,String>{
    if owner.upgrade().is_none(){return Err("desktop pane owner no longer exists".into())}
    if cx.try_global::<Dispatch>().is_none(){cx.set_global(Dispatch{registry:PaneRegistry::new(),owners:BTreeMap::new(),closing:BTreeSet::new(),lifetimes:BTreeMap::new(),errors:BTreeMap::new(),interactive_last:None,interactive_until:None,fast_poll_active:false,push_wake_installed:false});}
    let install_push_wake = {
        let mut g = cx.global_mut::<Dispatch>();
        if g.push_wake_installed {
            false
        } else {
            g.push_wake_installed = true;
            true
        }
    };
    if install_push_wake {
        // Pure event-driven wake from `compact_desktop_owner`: delivers `Event::Committed`,
        // `View`, `Page`, and `FirstBatch` to GPUI in <0.2ms with zero background polling.
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        handle.set_ui_wake(move || {
            let _ = wake_tx.try_send(());
        });
        cx.spawn(async move |cx| {
            while wake_rx.recv().await.is_ok() {
                if cx.update(|cx| poll(cx)).is_err() {
                    break;
                }
            }
        }).detach();
    }
    let mut g=cx.global_mut::<Dispatch>();let id=g.registry.create(handle).map_err(|e|e.to_string())?;g.owners.insert(id,owner);g.lifetimes.insert(id,lifetime);Ok(id)
}
pub(crate) fn navigate(id:PaneId,intent:Intent,cx:&mut App)->Result<(),String>{
    fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::UiNavigate,Some(fm_contracts::pipeline_timing::Key::new(intent.ticket,0)),0);
    let result={let g=cx.try_global::<Dispatch>().ok_or("desktop pane registry absent")?;g.active(id)?;g.registry.navigate(id,intent).map_err(|e|e.to_string())};
    if result.is_ok(){arm_interactive(cx);}result
}
pub(crate) fn send(id:PaneId,command:DirectoryCommand,cx:&mut App)->Result<(),String>{
    if fm_contracts::pipeline_timing::enabled(){use fm_contracts::pipeline_timing::{mark,Phase,Key};match &command {
      DirectoryCommand::ExpandObserved{ticket,row,..}|DirectoryCommand::Expand{ticket,row,..}=>{let mut k=Key::new(*ticket,0);k.offset=row.0 as u64;mark(Phase::UiExpand,Some(k),0)},
      DirectoryCommand::Page{ticket,revision,start,..}=>{let mut k=Key::new(*ticket,*revision);k.offset=*start as u64;mark(Phase::UiPage,Some(k),0)},_=>{}
    }}
    let result={let g=cx.try_global::<Dispatch>().ok_or("desktop pane registry absent")?;g.active(id)?;g.registry.send(id,command).map_err(|e|e.to_string())};
    if result.is_ok(){arm_interactive(cx);}result
}
pub(crate) fn capture_port(id:PaneId,cx:&App)->Result<CapturePort,String>{
    let g=cx.try_global::<Dispatch>().ok_or("desktop pane registry absent")?;g.active(id)?;g.registry.capture_port(id).map_err(|e|e.to_string())
}
pub(crate) fn begin_close(id:PaneId,cx:&mut App)->Result<(),String>{
    if cx.try_global::<Dispatch>().is_none(){return Err("desktop pane registry absent".into())}
    cx.global_mut::<Dispatch>().close(id)
}
/// Transfer only the UI destination. Pane identity, leases, pending captures and
/// completion credits remain owned by the same registry entry.
pub(crate) fn transfer(id:PaneId,new_owner:WeakEntity<Browser>,cx:&mut App)->Result<(),String>{
    if new_owner.upgrade().is_none(){return Err("destination Browser no longer exists".into())}
    if cx.try_global::<Dispatch>().is_none(){return Err("desktop pane registry absent".into())}
    let mut g=cx.global_mut::<Dispatch>();g.active(id)?;g.owners.insert(id,new_owner);Ok(())
}
pub(crate) fn is_empty(cx:&App)->bool{cx.try_global::<Dispatch>().is_none_or(|g|g.registry.is_empty())}
pub(crate) fn begin_close_all(cx:&mut App)->Vec<(PaneId,String)>{
    if cx.try_global::<Dispatch>().is_none(){return Vec::new()}
    let mut g=cx.global_mut::<Dispatch>();let ids=g.owners.keys().copied().collect::<Vec<_>>();
    ids.into_iter().filter_map(|id|g.close(id).err().map(|e|(id,e))).collect()
}
/// Includes errors for orphan panes, so losing the window cannot hide a failed
/// close or turn it into a successful drain. Entries remain owned until Closed.
pub(crate) fn errors(cx:&App)->Vec<(PaneId,String)>{cx.try_global::<Dispatch>().map(|g|g.errors.iter().map(|(id,e)|(*id,e.clone())).collect()).unwrap_or_default()}

// Every Browser already has a 25 ms update wake. Coalesce simultaneous windows
// globally, without adding timers or changing the 100 ms orphan/shutdown path.
const INTERACTIVE_POLL_FLOOR:std::time::Duration=std::time::Duration::from_millis(16);
const INTERACTIVE_BURST:std::time::Duration=std::time::Duration::from_secs(2);
fn arm_interactive(cx:&mut App){
    let should_burst = {
        let g = cx.global_mut::<Dispatch>();
        g.interactive_until=Some(std::time::Instant::now()+INTERACTIVE_BURST);
        if g.fast_poll_active {
            false
        } else {
            g.fast_poll_active = true;
            true
        }
    };
    if should_burst {
        // Low-latency micro-burst after interactive navigation/commands so fast local
        // NTFS folders (<3ms I/O) render immediately instead of waiting on a 25ms/100ms poll tick.
        cx.spawn(async move |cx| {
            for delay_ms in [1u64, 2, 4, 8, 12] {
                cx.background_executor().timer(std::time::Duration::from_millis(delay_ms)).await;
                let keep = cx.update(|cx| {
                    poll(cx);
                    is_interactive(cx)
                }).unwrap_or(false);
                if !keep {
                    break;
                }
            }
            let _ = cx.update(|cx| {
                if cx.try_global::<Dispatch>().is_some() {
                    cx.global_mut::<Dispatch>().fast_poll_active = false;
                }
            });
        }).detach();
    }
}
pub(crate) fn is_interactive(cx:&App)->bool {
    cx.try_global::<Dispatch>().is_some_and(|g| {
        !g.registry.is_empty() && g.interactive_until.is_some_and(|until| std::time::Instant::now() < until)
    })
}
fn interactive_due(last:Option<std::time::Instant>,until:Option<std::time::Instant>,now:std::time::Instant)->bool {
    until.is_some_and(|until|now<until) &&
        last.is_none_or(|last|now.saturating_duration_since(last)>=INTERACTIVE_POLL_FLOOR)
}
pub(crate) fn poll_interactive(cx:&mut App) {
    let now=std::time::Instant::now();
    let Some(g)=cx.try_global::<Dispatch>()else{return};
    if g.registry.is_empty() || !interactive_due(g.interactive_last,g.interactive_until,now) {return;}
    fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::InteractivePoll,None,g.interactive_last.map_or(0,|last|now.saturating_duration_since(last).as_micros().min(u64::MAX as u128)as u64));
    cx.global_mut::<Dispatch>().interactive_last=Some(now);
    // Same bounded registry.poll + ACK ordering + owner-delivery implementation.
    // No direct mailbox steal, shortcut around admission or synchronous waiting.
    poll(cx);
}

pub(crate) fn poll(cx:&mut App){
    if cx.try_global::<Dispatch>().is_none(){return}
    let deliveries={
        let mut g=cx.global_mut::<Dispatch>();
        let lost=g.owners.iter().filter_map(|(id,owner)|(owner.upgrade().is_none()||g.lifetimes.get(id).is_some_and(|c|c.is_cancelled())).then_some(*id)).collect::<Vec<_>>();
        for id in lost{g.closing.insert(id);}
        let closing=g.closing.iter().copied().collect::<Vec<_>>();
        for id in closing{let _=g.close(id);}
        let events=g.registry.poll();
        if !events.is_empty(){fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::RegistryDrain,None,events.len()as u64);}
        let mut out=Vec::with_capacity(events.len());
        for item in events{
            if let Err(error)=&item.event{g.errors.insert(item.pane,error.to_string());}
            let closed=matches!(&item.event,Ok(Event::Closed));
            let owner=g.owners.get(&item.pane).cloned();
            out.push((item.pane,owner,item.event));
            if closed{g.owners.remove(&item.pane);g.lifetimes.remove(&item.pane);g.closing.remove(&item.pane);g.errors.remove(&item.pane);}
        }
        out
    }; // release the GPUI Global borrow before any Browser callback
    for (id,owner,event) in deliveries{
        // A preceding callback may transfer this pane. Resolve its current UI
        // destination again; a Closed batch has already removed its entry, so
        // its captured owner still receives the final logical completions.
        let owner=cx.try_global::<Dispatch>().and_then(|g|g.owners.get(&id).cloned()).or(owner);
        let Some(owner)=owner else{continue};
        // Direct private reply results have already been delivered by Pane. A
        // dead UI's MemoryRestored event can be discarded, never applied to a
        // replacement pane or counted as a successful UI restore.
        if owner.update(cx,|browser,cx|browser.apply_experimental_pane_event(id,event,cx)).is_err(){
            if cx.try_global::<Dispatch>().is_some(){let mut g=cx.global_mut::<Dispatch>();if g.owners.contains_key(&id){let _=g.close(id);}}
        }
    }
}

/// Validate the complete batch before changing any UI destination. No native
/// ownership moves, no new panel is created, and no partial transfer on refusal.
pub(crate) fn transfer_many(ids:&[PaneId],new_owner:WeakEntity<Browser>,cx:&mut App)->Result<(),String>{
 if new_owner.upgrade().is_none(){return Err("destination Browser no longer exists".into())}
 if cx.try_global::<Dispatch>().is_none(){return Err("desktop pane registry absent".into())}
 let mut g=cx.global_mut::<Dispatch>();let mut seen=BTreeSet::new();
 for id in ids{if !seen.insert(*id){return Err("duplicate pane in transfer".into())}g.active(*id)?;}
 for id in ids{g.owners.insert(*id,new_owner.clone());}Ok(())
}

#[cfg(test)]
mod interactive_poll_tests {
    use super::*;
    use std::time::{Duration,Instant};
    #[test]
    fn first_and_normal_browser_wakes_do_not_wait_for_lifecycle_tick() {
        let now=Instant::now();assert!(interactive_due(None,Some(now+INTERACTIVE_BURST),now));
        assert!(interactive_due(Some(now),Some(now+INTERACTIVE_BURST),now+Duration::from_millis(25)));
        assert!(interactive_due(Some(now),Some(now+INTERACTIVE_BURST),now+Duration::from_millis(16)));
    }
    #[test]
    fn idle_or_expired_burst_does_not_add_fast_background_polling() {
        let now=Instant::now();assert!(!interactive_due(None,None,now));
        assert!(!interactive_due(None,Some(now),now));
        assert!(!interactive_due(None,Some(now+INTERACTIVE_BURST),now+INTERACTIVE_BURST));
    }
    #[test]
    fn concurrent_windows_are_globally_coalesced_not_one_poll_per_window() {
        let now=Instant::now();for ms in [0,1,8,15] {
            assert!(!interactive_due(Some(now),Some(now+INTERACTIVE_BURST),now+Duration::from_millis(ms)));
        }
        assert!(!interactive_due(Some(now+Duration::from_millis(1)),Some(now+INTERACTIVE_BURST),now));
    }
}
