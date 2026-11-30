//! Disclosure feedback only: authoritative membership/selection/scroll stay in Catalog.
use fm_contracts::{Cancel,RowId,Ticket};
use std::sync::mpsc::{Receiver,TryRecvError};
use gpui::{prelude::*,*};
use std::time::{Duration,Instant};

/// One latest intent per tab. Only this request's producer can finish it.
/// `memory_revision` is user-memory dirtiness, never a disclosure ACK.
#[derive(Default)]
pub(crate) struct Pending {
    ticket:Option<Ticket>,
    observed:u64,
    intent:Option<Intent>,
}
struct Intent {row:RowId,expanded:bool,cancel:Cancel,reply:Receiver<u64>,committed:Option<u64>}
impl Pending {
    pub fn queued(&mut self,ticket:Ticket,revision:u64,row:RowId,expanded:bool,cancel:Cancel,reply:Receiver<u64>) {
        self.ticket=Some(ticket);self.observed=revision;
        // Projection exhaustion cannot safely order a later committed View.
        self.intent=(revision!=u64::MAX).then_some(Intent{row,expanded,cancel,reply,committed:None});
    }
    pub fn target(&self,ticket:Ticket,row:RowId,observed:bool)->bool {
        self.intent.as_ref().filter(|i|self.ticket==Some(ticket)&&i.row==row&&!i.cancel.is_cancelled())
            .map_or(observed,|i|i.expanded)
    }
    pub fn observe(&mut self,ticket:Ticket,revision:u64) {
        if self.ticket==Some(ticket){self.observed=self.observed.max(revision);}
        self.poll(Some(ticket));
    }
    /// Reuse the host's existing drain; no task, retry timer or animation wake.
    /// Receiver disconnect covers rejected/discarded/failed/superseded commands.
    pub fn poll(&mut self,ticket:Option<Ticket>)->bool {
        let clear=if self.ticket!=ticket {if let Some(old)=self.ticket{crate::interaction_timing::cancel(old);}true} else if let Some(i)=self.intent.as_mut() {
            if i.cancel.is_cancelled(){if let Some(ticket)=self.ticket{crate::interaction_timing::cancel(ticket);}true}else{
                let disconnected=if i.committed.is_none(){match i.reply.try_recv(){
                    Ok(revision)=>{i.committed=Some(revision);if let Some(ticket)=self.ticket{crate::interaction_timing::commit(ticket,revision);}false},
                    Err(TryRecvError::Disconnected)=>true,Err(TryRecvError::Empty)=>false,
                }}else{false};
                if disconnected{if let Some(ticket)=self.ticket{crate::interaction_timing::cancel(ticket);}}
                disconnected||i.committed.is_some_and(|revision|self.observed>=revision)
            }
        }else{false};
        let changed=clear&&self.intent.take().is_some();
        if self.ticket!=ticket {self.ticket=ticket;self.observed=0;}
        changed
    }
}

const DURATION:Duration=Duration::from_millis(160);
pub(crate) struct Motion {value:f32,from:f32,target:f32,started:Option<Instant>}
impl Motion {
    pub fn new(expanded:bool)->Self {let value=if expanded{1.}else{0.};Self{value,from:value,target:value,started:None}}
    pub fn sample(&mut self,expanded:bool,immediate:bool,now:Instant)->(f32,bool) {
        if let Some(start)=self.started {
            let p=(now.saturating_duration_since(start).as_secs_f32()/DURATION.as_secs_f32()).clamp(0.,1.);
            self.value=self.from+(self.target-self.from)*(1.-(1.-p).powi(3));
            if p>=1. {self.started=None;}
        }
        let target=if expanded{1.}else{0.};
        if immediate {self.value=target;self.target=target;self.started=None;}
        else if target!=self.target {self.from=self.value;self.target=target;self.started=Some(now);}
        (self.value,self.started.is_some())
    }
}

/// A paint-only quarter turn. No row-height tween, delayed task, or idle wake.
/// Element state lives only for rendered rows, scoped by directory ticket + RowId.
pub(crate) fn chevron(key:SharedString,expanded:bool,observed:bool,edge:f32,ink:u32,immediate:bool)->Div {
    div().size(px(edge)).flex_none().child(canvas(|bounds,_,_|bounds,move|_,bounds,w,_| {
        let angle=w.with_global_id(key.clone().into(),|id,w|w.with_element_state(id,|state:Option<Motion>,w| {
            let mut state=state.unwrap_or_else(||Motion::new(observed));
            let (value,active)=state.sample(expanded,immediate,Instant::now());
            if active {w.request_animation_frame();}
            (value*std::f32::consts::FRAC_PI_2,state)
        }));
        let (sin,cos)=angle.sin_cos();let center=bounds.center();
        let point_at=|x:f32,y:f32|point(center.x+px((x*cos-y*sin)*edge),center.y+px((x*sin+y*cos)*edge));
        let mut path=PathBuilder::stroke(px(1.4));
        path.move_to(point_at(-0.18,-0.30));path.line_to(point_at(0.18,0.));path.line_to(point_at(-0.18,0.30));
        if let Ok(path)=path.build(){w.paint_path(path,rgb(ink));}
    }).size_full())
}
#[cfg(test)]
#[path="tree_disclosure_tests.rs"]
mod tests;
