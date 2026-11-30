use fm_contracts::*;
pub mod categories;
pub mod conditions;
pub mod filter_facets;
pub mod ordering;
pub mod sort_menu;
pub mod ranking;
pub mod suggestions;
pub mod syntax;
pub mod wildcard;
pub fn format_modified(ms: u64) -> String {
    let days = (ms / 86400000) as i64;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yo = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yo + era * 400;
    let doy = doe - (365 * yo + yo / 4 - yo / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    y += i64::from(m <= 2);
    let minutes = ms / 60000;
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}Z",
        minutes / 60 % 24,
        minutes % 60
    )
}
#[derive(Clone, Debug)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub total: usize,
    pub offset: usize,
    pub cancelled: bool,
}
// In-memory reference helper for unit fixtures; production queries use the bounded index actor.
pub fn search(entries: &[Entry], query: &str, offset: usize, cancel: &Cancel) -> Page {
    let q = query.to_lowercase();
    let mut page = Page {
        entries: vec![],
        total: 0,
        offset,
        cancelled: false,
    };
    for e in entries {
        if cancel.is_cancelled() {
            page.cancelled = true;
            return page;
        }
        if e.name.to_lowercase().contains(&q) {
            if page.total >= offset && page.entries.len() < MAX_PAGE {
                page.entries.push(e.clone());
            }
            page.total += 1;
        }
    }
    page
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_is_bounded_and_total_is_exact() {
        let es: Vec<_> = (0..451)
            .map(|i| Entry {
                details: Default::default(),
                file: LocatedFile {
                    id: FileId {
                        volume: 1,
                        object: i,
                    },
                    path: format!("{i}").into(),
                },
                name: format!("中文-{i}"),
                is_dir: false,
                is_link: false,
                size: 1,
                modified_ms: 0,
            })
            .collect();
        let p = search(&es, "中文", 200, &Cancel::default());
        assert_eq!(p.total, 451);
        assert_eq!(p.entries.len(), 200);
        assert_eq!(p.entries[0].file.id.object, 200);
    }
}
