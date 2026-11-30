use super::selection::*;
use std::{collections::BTreeMap, sync::Arc};

pub const MAX_PINNED_CARDS: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus { FileList, FileRow, SearchResults, PreviewCard, TextInput, Other }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Space, Escape, Other }
#[derive(Clone, Copy, Debug)]
pub struct Input { pub key: Key, pub focus: Focus, pub held: bool, pub modified: bool, pub composing: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction { ToggleCard, CloseCard }
pub fn key_action(input: Input) -> Option<KeyAction> {
    if input.held || input.modified || input.composing || matches!(input.focus, Focus::TextInput | Focus::Other) { return None; }
    match (input.key, input.focus) {
        (Key::Space, Focus::FileList | Focus::FileRow | Focus::SearchResults | Focus::PreviewCard) => Some(KeyAction::ToggleCard),
        (Key::Escape, Focus::PreviewCard) => Some(KeyAction::CloseCard), _ => None,
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardEffect {
    Open { id: u64, selection: Selection },
    Retarget { id: u64, selection: Selection },
    Close { id: u64, return_focus: Option<Owner> },
    Pin { id: u64 },
}
#[derive(Clone, Debug)]
pub struct Card { pub id: u64, pub selection: Selection }
/// Store this once on the native host owner, shared by all embedded Browser peers.
/// Pinned cards retain immutable captured data. Their independent load lanes belong to
/// the native card actor and must be cancelled on release using the same Store gate.
#[derive(Default)]
pub struct Host {
    pub data: Store,
    current: Option<Card>,
    pinned: BTreeMap<u64, Arc<SelectedFile>>,
    next_id: u64,
    native: BTreeMap<u64, (bool, usize)>,
}
impl Host {
    pub fn card(&self) -> Option<&Card> { self.current.as_ref() }
    pub fn pinned(&self, id: u64) -> Option<Arc<SelectedFile>> { self.pinned.get(&id).cloned() }
    pub fn pinned_count(&self) -> usize { self.pinned.len() + self.native.values().filter(|(pinned, _)| *pinned).count() }
    pub fn native_count(&self) -> usize { self.native.len() }
    fn pinned_bytes(&self) -> usize {
        self.pinned.values().map(|s| s.retained_bytes()).sum::<usize>()
            + self.native.values().map(|(_, bytes)| *bytes).sum::<usize>()
    }
    pub fn retained_bytes(&self) -> usize {
        self.data.current().map_or(0, |s| s.retained_bytes()) + self.pinned_bytes()
    }
    /// Native cards own decoded payloads outside SelectedFile. Admit those bytes before
    /// publication, using the same host shared by every embedded pane. Raster bytes are
    /// included here; this is a retained-content budget, not a process/GPU memory limit.
    pub fn can_retain_native(&self, id: u64, pinned: bool, bytes: usize) -> bool {
        let previous = self.native.get(&id).copied().unwrap_or_default();
        let pins = self.pinned_count() - usize::from(previous.0) + usize::from(pinned);
        pins <= MAX_PINNED_CARDS
            && self.retained_bytes().saturating_sub(previous.1).saturating_add(bytes) <= MAX_HOST_BYTES
    }
    pub fn retain_native(&mut self, id: u64, pinned: bool, bytes: usize) -> Result<(), Error> {
        if !self.can_retain_native(id, pinned, bytes) { return Err(Error::Budget); }
        self.native.insert(id, (pinned, bytes));
        Ok(())
    }
    pub fn release_native(&mut self, id: u64) { self.native.remove(&id); }
    pub fn select(&mut self, selected: Option<SelectedFile>) -> Result<Vec<CardEffect>, Error> {
        let incoming = selected.as_ref().map_or(0, |new| {
            if let Some(old) = self.data.current().filter(|old| old.selection == new.selection) {
                old.rebound_bytes(new)
            } else { new.retained_bytes() }
        });
        let pinned = self.pinned_bytes();
        if incoming.saturating_add(pinned) > MAX_HOST_BYTES { return Err(Error::Budget); }
        if !self.data.bind(selected)? { return Ok(Vec::new()); }
        let mut effects = Vec::new();
        if let Some(card) = self.current.as_mut() {
            if let Some(selected) = self.data.current() {
                card.selection = selected.selection.clone();
                effects.push(CardEffect::Retarget { id: card.id, selection: card.selection.clone() });
            } else {
                effects.push(CardEffect::Close { id: card.id, return_focus: None }); self.current = None;
            }
        }
        Ok(effects)
    }
    /// Call on pane/tab/navigation invalidation even if the detail surface is hidden.
    pub fn invalidate(&mut self) -> Vec<CardEffect> {
        let _ = self.data.bind(None);
        self.current.take().map(|card| vec![CardEffect::Close { id: card.id, return_focus: None }]).unwrap_or_default()
    }
    pub fn key(&mut self, input: Input, focused_card: Option<u64>) -> Result<Vec<CardEffect>, Error> {
        let Some(action) = key_action(input) else { return Ok(Vec::new()); };
        let return_focus = self.data.current().map(|s| s.selection.owner);
        if input.focus == Focus::PreviewCard {
            let Some(id) = focused_card else { return Ok(Vec::new()); };
            if self.pinned.remove(&id).is_some() {
                return Ok(vec![CardEffect::Close { id, return_focus }]);
            }
            if self.current.as_ref().is_none_or(|c| c.id != id) { return Ok(Vec::new()); }
        }
        if let Some(card) = self.current.take() {
            // Inspector can still be visible: only its view owner decides set_live().
            return Ok(vec![CardEffect::Close { id: card.id, return_focus }]);
        }
        if action == KeyAction::CloseCard { return Ok(Vec::new()); }
        let selected = self.data.current().ok_or(Error::NoSelection)?;
        let id = self.next_id.checked_add(1).ok_or(Error::Exhausted)?; self.next_id = id;
        let selection = selected.selection.clone(); self.current = Some(Card { id, selection: selection.clone() });
        Ok(vec![CardEffect::Open { id, selection }])
    }
    pub fn pin(&mut self, id: u64) -> Result<Vec<CardEffect>, Error> {
        if self.current.as_ref().is_none_or(|c| c.id != id) { return Ok(Vec::new()); }
        let selected = self.data.current().ok_or(Error::NoSelection)?;
        if self.pinned_count() >= MAX_PINNED_CARDS || self.retained_bytes().saturating_add(selected.retained_bytes()) > MAX_HOST_BYTES {
            return Err(Error::Budget);
        }
        self.pinned.insert(id, selected); self.current = None; Ok(vec![CardEffect::Pin { id }])
    }
    /// Native close/release is idempotent and must not close a replacement card.
    pub fn released(&mut self, id: u64) {
        if self.current.as_ref().is_some_and(|c| c.id == id) { self.current = None; }
        self.pinned.remove(&id);
    }
    pub fn complete(&mut self, request: &Request, update: Update) -> Result<bool, Error> {
        let pinned_bytes = self.pinned_bytes();
        if !self.data.accepts(request) { return Ok(false); }
        // Validate combined host retention without publishing an over-budget update.
        let candidate_bytes = self.data.current().ok_or(Error::NoSelection)?.updated_bytes(&update);
        if candidate_bytes.saturating_add(pinned_bytes) > MAX_HOST_BYTES { return Err(Error::Budget); }
        self.data.complete(request, update)
    }
}
