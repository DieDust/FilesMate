//! Bounded local usage values; only the shared Settings Store performs writes.
use super::SearchPreferences;
use fm_contracts::{FileId, SearchRanking, SearchUsageScore, SEARCH_USAGE_LIMIT};
use fm_query::{conditions::SearchQuery, ranking::{literal_query, OpenContext, SuccessfulSearchOpen}};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchUsageRecord {
    pub query_key: String,
    pub file: FileId,
    pub opens: u32,
    pub last_opened_ms: u64,
}
impl SearchPreferences {
    pub fn set_primary_sort(&mut self, id: &str, descending: bool) -> Result<(), String> {
        if !fm_contracts::SEARCH_SORT_IDS.contains(&id) { return Err("Unsupported primary search sort".into()); }
        self.sort = id.into(); self.descending = descending; Ok(())
    }
    pub fn apply_ranking(&self, query: &SearchQuery, snapshot: &mut fm_contracts::SearchSnapshot) {
        snapshot.ranking = self.ranking.clone();
        snapshot.usage = self.usage_scores(query);
    }
    pub fn validate_ranking(&self) -> Result<(), String> {
        self.ranking.validate()?;
        if self.usage.len() > SEARCH_USAGE_LIMIT || self.usage.iter().any(|u|
            u.opens == 0 || u.query_key.is_empty() || u.query_key.chars().count() > 144
            || u.query_key.chars().any(char::is_control))
            || self.usage.iter().map(|u| (&u.query_key, u.file)).collect::<std::collections::HashSet<_>>().len() != self.usage.len() {
            return Err("Invalid search usage records".into());
        }
        Ok(())
    }
    /// Binding for the settings page: validate first; toggling invalidates pending receipts.
    pub fn set_ranking(&mut self, ranking: SearchRanking) -> Result<(), String> {
        ranking.validate()?;
        if ranking.smart_enabled != self.ranking.smart_enabled {
            self.usage_generation = self.usage_generation.checked_add(1).ok_or("Usage generation exhausted")?;
        }
        self.ranking = ranking;
        Ok(())
    }
    pub fn set_smart_ranking_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let mut ranking = self.ranking.clone(); ranking.smart_enabled = enabled;
        self.set_ranking(ranking)
    }
    pub fn clear_usage(&mut self) -> Result<(), String> {
        self.usage_generation = self.usage_generation.checked_add(1).ok_or("Usage generation exhausted")?;
        self.usage.clear();
        Ok(())
    }
    pub fn open_context(&self, query: &SearchQuery) -> Option<OpenContext> {
        self.ranking.smart_enabled.then_some(())?;
        Some(OpenContext {query_key: literal_query(query)?.key, generation: self.usage_generation})
    }
    pub fn record_successful_open(&mut self, opened: SuccessfulSearchOpen, now_ms: u64) -> Result<bool, String> {
        if !self.ranking.smart_enabled || opened.generation != self.usage_generation { return Ok(false); }
        if opened.query_key.is_empty() || opened.query_key.chars().count() > 144
            || opened.query_key.chars().any(char::is_control) { return Err("Invalid usage query key".into()); }
        if let Some(existing) = self.usage.iter_mut().find(|u| u.file == opened.file && u.query_key == opened.query_key) {
            existing.opens = existing.opens.saturating_add(1);
            existing.last_opened_ms = existing.last_opened_ms.max(now_ms);
        } else {
            if self.usage.len() >= SEARCH_USAGE_LIMIT {
                let oldest = self.usage.iter().enumerate().min_by_key(|(_, u)|
                    (u.last_opened_ms, u.file.volume, u.file.object, &u.query_key)).unwrap().0;
                self.usage.remove(oldest);
            }
            self.usage.push(SearchUsageRecord {query_key: opened.query_key, file: opened.file,
                opens: 1, last_opened_ms: now_ms});
        }
        Ok(true)
    }
    /// Send only scores for this query across IPC; no historical query strings or paths.
    pub fn usage_scores(&self, query: &SearchQuery) -> Vec<SearchUsageScore> {
        if !self.ranking.smart_enabled { return vec![]; }
        let Some(literal) = literal_query(query) else { return vec![]; };
        let mut scores: Vec<_> = self.usage.iter().filter(|u| u.query_key == literal.key)
            .map(|u| SearchUsageScore {file: u.file, opens: u.opens}).collect();
        scores.sort_by_key(|u| (u.file.volume, u.file.object));
        scores
    }
}
