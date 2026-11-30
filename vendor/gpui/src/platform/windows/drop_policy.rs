//! Default COPY stays synchronous. Explicit MOVE needs the async target-owned
//! completion path; LINK and unnegotiated MOVE remain rejected.
pub(super) fn queued_copy(allowed: u32, keys: u32) -> u32 {
    let control = keys & 8 != 0;
    let shift = keys & 4 != 0;
    let alt = keys & 32 != 0;
    if alt || shift {
        return 0;
    }
    let _ = control; // Ctrl COPY and the existing default COPY have identical safe semantics.
    allowed & 1
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Transition { Enter, Pending, Exit, None }
#[derive(Default)]
pub(super) struct CopyState {allowed:u32,valid:bool,published:bool,move_ready:bool,reset_on_delivery:bool}
impl CopyState {
    #[cfg(test)]
    pub fn new(allowed:u32,valid:bool)->Self {Self::with_move(allowed,valid,false)}
    pub fn with_move(allowed:u32,valid:bool,move_ready:bool)->Self {Self {allowed,valid,published:false,move_ready,reset_on_delivery:false}}
    fn effect(&self,keys:u32)->u32 {
        if !self.valid {0} else if keys&4!=0 && keys&(8|32)==0 && self.move_ready {self.allowed&2} else {queued_copy(self.allowed,keys)}
    }
    pub fn update(&mut self,keys:u32)->(u32,Transition) {
        let effect=self.effect(keys);
        let transition=match (effect!=0,self.published) {(true,false)=>Transition::Enter,(true,true)=>Transition::Pending,(false,true)=>Transition::Exit,(false,false)=>Transition::None};
        self.published=effect!=0;(effect,transition)
    }
    /// A reentrant OLE call can arrive while the GPUI input callback is on the stack.
    /// Pending cannot initialize an ExternalPaths drag. Replay a clean Enter only
    /// once input is back; never advertise an action on an undeliverable frame.
    pub fn update_for_input(&mut self, keys: u32, available: bool) -> (bool, u32, Transition) {
        if !available {
            self.published = false;
            self.reset_on_delivery = true;
            return (false, 0, Transition::None);
        }
        let reset = std::mem::take(&mut self.reset_on_delivery);
        let (effect, transition) = self.update(keys);
        (reset, effect, transition)
    }
    pub fn finish(&mut self,keys:u32)->u32 {let effect=self.effect(keys);*self=Self::default();effect}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m15_effect_intersection_never_invents_copy_or_downgrades_requested_move_link() {
        for allowed in 0..8 {
            assert_eq!(queued_copy(allowed, 0), allowed & 1);
            assert_eq!(queued_copy(allowed, 8), allowed & 1);
            for keys in [4, 12, 32, 40, 36] {
                assert_eq!(queued_copy(allowed, keys), 0);
            }
        }
    }
    #[test]
    fn rejected_modifiers_do_not_destroy_a_valid_native_payload() {
        let mut state=CopyState::new(3,true);
        assert_eq!(state.update(4),(0,Transition::None));
        assert_eq!(state.update(8),(1,Transition::Enter));
        assert_eq!(state.update(0),(1,Transition::Pending));
        assert_eq!(state.update(32),(0,Transition::Exit));
        assert_eq!(state.update(0),(1,Transition::Enter));
        assert_eq!(state.finish(0),1);
        assert_eq!(state.update(0),(0,Transition::None));
    }
    #[test]
    fn invalid_payload_and_move_only_sources_are_never_acknowledged() {
        for (allowed,valid) in [(3,false),(2,true),(4,true)] {
            let mut state=CopyState::new(allowed,valid);
            assert_eq!(state.update(0),(0,Transition::None));assert_eq!(state.finish(0),0);
        }
    }
    #[test]
    fn async_move_requires_shift_offered_move_and_verified_capability() {
        for allowed in 0..8 {
            for ready in [false,true] {
                assert_eq!(CopyState::with_move(allowed,true,ready).finish(4),if ready{allowed&2}else{0});
                assert_eq!(CopyState::with_move(allowed,true,ready).finish(0),allowed&1);
                assert_eq!(CopyState::with_move(allowed,true,ready).finish(8),allowed&1);
                for keys in [12,32,36,40] {assert_eq!(CopyState::with_move(allowed,true,ready).finish(keys),0);}
            }
        }
    }
    #[test]
    fn async_move_modifier_transitions_preserve_payload_and_reset_after_drop() {
        let mut state=CopyState::with_move(3,true,true);
        assert_eq!(state.update(0),(1,Transition::Enter));assert_eq!(state.update(4),(2,Transition::Pending));
        assert_eq!(state.update(32),(0,Transition::Exit));assert_eq!(state.update(4),(2,Transition::Enter));
        assert_eq!(state.finish(4),2);assert_eq!(state.update(4),(0,Transition::None));
    }
}
