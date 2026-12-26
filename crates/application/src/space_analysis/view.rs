//! Queries use only the inventory. Sorting and grouping never walk the disk again.
use super::scan::Tree;
use super::file_names::{by_extension, ext, name_contains};
use fm_contracts::Cancel;
use std::{cmp::Reverse, collections::HashMap};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Folders,
    Types,
    Largest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub dir: u32,
    pub mode: Mode,
    pub extension: Option<String>,
    pub disk: bool,
    pub filter: String,
}
impl Scope {
    // A folder filter walks descendants, so two matches can have the same
    // name. Give them the same parent-path line as a large-file query.
    pub fn path_rows(&self) -> bool {
        self.mode != Mode::Folders || !self.filter.trim().is_empty()
    }
    pub fn is_subset(&self) -> bool {
        self.extension.is_some() || !self.filter.trim().is_empty()
    }
    pub fn root(disk: bool) -> Self {
        Self {
            dir: 0,
            mode: Mode::Folders,
            extension: None,
            disk,
            filter: String::new(),
        }
    }
    // Numeric indices are local to a scan. Restore a drill-down by directory
    // identity on the scan worker, never by the row that used to occupy it.
    pub fn resume(mut self, tree: &Tree, dir: fm_contracts::FileId) -> Self {
        self.disk &= tree.physical;
        self.dir = if self.dir == 0 || dir.volume != tree.root.id.volume || dir.object == 0 {
            0
        } else {
            tree.directory_node(dir.object).unwrap_or(0)
        };
        self
    }
    pub fn up(&self, tree: &Tree) -> Option<Self> {
        if self.extension.is_some() {
            return Some(Self {
                extension: None,
                ..self.clone()
            });
        }
        if self.mode != Mode::Folders {
            return Some(Self {
                mode: Mode::Folders,
                ..self.clone()
            });
        }
        (self.dir != 0).then(|| Self {
            dir: tree.parent(self.dir),
            ..self.clone()
        })
    }
}

#[derive(Default)]
struct Group {
    ext: String,
    bytes: u64,
    count: u32,
}
#[derive(Default)]
pub struct Rows {
    ids: Vec<u32>,
    groups: Vec<Group>,
    pub total: u64,
    /// The other size metric for precisely the same files, when available.
    pub alternate_total: Option<u64>,
    pub count: u64,
    pub tiles: Vec<Tile>,
    pub legend: Vec<String>,
    pub overview: Vec<TypeSlice>,
}

/// A summary is a navigation target, never a file index. In particular the
/// last slice ("other") opens the complete type list, not a file action.
pub struct TypeSlice {
    pub kind: Option<String>,
    pub bytes: u64,
    pub files: u32,
}

impl TypeSlice {
    pub fn label(&self) -> &str {
        match self.kind.as_deref() {
            Some("") => fm_settings::localization::tr("无扩展名"),
            Some(value) => value,
            None => fm_settings::localization::tr("其他项目"),
        }
    }
}

fn ranked_groups(map: HashMap<String, (u64, u32)>) -> Vec<Group> {
    let mut groups: Vec<_> = map
        .into_iter()
        .map(|(ext, (bytes, count))| Group { ext, bytes, count })
        .collect();
    groups.sort_unstable_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.ext.cmp(&b.ext)));
    groups
}

fn overview_slices(groups: Vec<Group>, total: u64) -> Vec<TypeSlice> {
    let mut parts = Vec::new();
    let mut rest = TypeSlice { kind: None, bytes: 0, files: 0 };
    for g in groups {
        // A sliver too small for a label isn't a useful drill-down target.
        if parts.len() < 9 && (parts.is_empty() || g.bytes >= total.div_ceil(60)) {
            parts.push(TypeSlice { kind: Some(g.ext), bytes: g.bytes, files: g.count });
        } else {
            rest.bytes = rest.bytes.saturating_add(g.bytes);
            rest.files += g.count;
        }
    }
    if rest.bytes > 0 {
        parts.push(rest);
    }
    parts
}

fn dense_overview(tree: &Tree, ids: &[u32], total: u64, disk: bool, cancel: &Cancel) -> Vec<TypeSlice> {
    // Keep the regular treemap whenever there is a substantial individual
    // file or any visible directory. Never walk into an unrelated subtree.
    if ids.len() < 512 || total == 0 || tree.get(ids[0]).bytes(disk) > total.div_ceil(256) {
        return Vec::new();
    }
    let mut map = HashMap::new();
    for (j, &id) in ids.iter().enumerate() {
        if j % 512 == 0 && cancel.is_cancelled() {
            return Vec::new();
        }
        let node = tree.get(id);
        if node.folder() {
            return Vec::new();
        }
        // Bound auxiliary storage even for generated, unique suffixes.
        if map.len() > 4096 {
            return Vec::new();
        }
        let mut scratch = [0; 32];
        by_extension(&mut map, ext(tree.name(id), &mut scratch), |g: &mut (u64, u32)| {
            g.0 = g.0.saturating_add(node.bytes(disk));
            g.1 += 1;
        });
    }
    overview_slices(ranked_groups(map), total)
}

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
#[derive(Clone)]
pub struct Tile {
    pub item: Option<usize>,
    pub bytes: u64,
    pub node: Option<u32>,
    pub inside: Vec<Tile>,
}

pub fn partition(weights: &[u64], aspect: f32) -> Vec<Rect> {
    fn cut(data: &[u64], total: u64, r: Rect, aspect: f32, out: &mut Vec<Rect>) {
        if data.len() <= 1 {
            if total > 0 {
                out.push(r)
            }
            return;
        }
        let mut left = data[0];
        let mut k = 1;
        while k + 1 < data.len() && left < total / 2 && data[k] < total - 2 * left {
            left += data[k];
            k += 1
        }
        let ratio = (left as f64 / total as f64) as f32;
        let (a, b) = if r.w * aspect >= r.h {
            let w = r.w * ratio;
            (
                Rect { w, ..r },
                Rect {
                    x: r.x + w,
                    w: r.w - w,
                    ..r
                },
            )
        } else {
            let h = r.h * ratio;
            (
                Rect { h, ..r },
                Rect {
                    y: r.y + h,
                    h: r.h - h,
                    ..r
                },
            )
        };
        cut(&data[..k], left, a, aspect, out);
        cut(&data[k..], total - left, b, aspect, out)
    }
    let mut out = Vec::with_capacity(weights.len());
    if !weights.is_empty() {
        let sum = weights.iter().copied().fold(0u64, u64::saturating_add);
        if sum > 0 {
            cut(
                weights,
                sum,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: 1.,
                    h: 1.,
                },
                aspect,
                &mut out,
            )
        }
    }
    out
}
pub fn extension_color(extension: &str) -> usize {
    // Keep common high-volume formats apart. With a small palette, a raw
    // polynomial hash put .exe, .db and .pdf in the same bucket.
    match extension {
        "" => 7,
        ".db" => 0,
        ".mp4" => 1,
        ".exe" => 2,
        ".dll" => 3,
        ".pdf" => 4,
        ".png" => 5,
        ".zip" => 6,
        ".jpg" => 8,
        ".msi" => 9,
        ".zst" => 10,
        ".psd" => 11,
        ".csv" | ".xlsx" | ".xls" => 0,
        ".txt" | ".doc" | ".docx" => 1,
        ".md" => 2,
        ".log" => 3,
        ".json" => 4,
        ".ini" => 5,
        _ => {
            let h = extension.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
            (h ^ (h >> 16)) as usize
        }
    }
}

pub fn file_color(name: &[u16]) -> usize {
    extension_color(&ext(name, &mut [0; 32]))
}

impl Rows {
    pub fn slice_for(&self, tree: &Tree, row: usize) -> Option<usize> {
        let id = self.id(row)?;
        let mut scratch = [0; 32];
        let kind = ext(tree.name(id), &mut scratch);
        self.overview.iter().position(|part| part.kind.as_deref().is_none_or(|k| k == kind))
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.groups.is_empty()
    }
    pub fn len(&self) -> usize {
        self.groups.len().max(self.ids.len())
    }
    pub fn id(&self, i: usize) -> Option<u32> {
        self.ids.get(i).copied()
    }
    pub fn kind(&self, i: usize) -> Option<&str> {
        self.groups.get(i).map(|g| g.ext.as_str())
    }
    pub fn name(&self, tree: &Tree, i: usize) -> String {
        match self.kind(i) {
            Some("") => fm_settings::localization::tr("无扩展名").into(),
            Some(k) => k.to_owned(),
            None => tree.label(self.ids[i]),
        }
    }
    pub fn bytes(&self, tree: &Tree, scope: &Scope, i: usize) -> u64 {
        if let Some(g) = self.groups.get(i) {
            g.bytes
        } else {
            tree.get(self.ids[i]).bytes(scope.disk)
        }
    }
    pub fn files(&self, tree: &Tree, i: usize) -> u32 {
        if let Some(g) = self.groups.get(i) {
            g.count
        } else {
            tree.counts(self.ids[i]).files
        }
    }
    // Files sharing an extension share their colour in the chart, list and
    // legend. Folders retain their individual identity within each view.
    pub fn color_index(&self, tree: &Tree, i: usize) -> usize {
        if let Some(kind) = self.kind(i) {
            extension_color(kind)
        } else if let Some(id) = self.id(i).filter(|&id| !tree.get(id).folder()) {
            file_color(tree.name(id))
        } else {
            i
        }
    }
    pub fn query(tree: &Tree, scope: &Scope, cancel: &Cancel) -> Self {
        let mut out = Self::default();
        let needle = scope.filter.trim().to_lowercase();
        let filtered = !needle.is_empty();
        let mut folded = String::new();
        let subset = scope.is_subset();
        let (mut matched, mut logical, mut allocated) = (0u64, 0u64, 0u64);
        // Count matches while the node is already hot. A sorted list can be
        // in a very different order from the inventory on a large volume.
        let mut include = |i| {
            let node = tree.get(i);
            matched += 1;
            logical = logical.saturating_add(node.size);
            allocated = allocated.saturating_add(node.disk);
        };
        match scope.mode {
            Mode::Folders if !filtered => out.ids = tree.counts(scope.dir).children().collect(),
            Mode::Folders => {
                // Instant zero-disk-I/O subtree filter (SpaceSniffer / WizTree style)
                tree.walk_files(scope.dir, cancel, |i| {
                    if name_contains(tree.name(i), &needle, &mut folded) {
                        include(i);
                        out.ids.push(i);
                    }
                });
            }
            Mode::Types if scope.extension.is_none() => {
                let mut map = HashMap::<String, (u64, u32)>::new();
                tree.walk_files(scope.dir, cancel, |i| {
                    let mut scratch = [0; 32];
                    let e = ext(tree.name(i), &mut scratch);
                    if filtered && !e.contains(&needle) && !name_contains(tree.name(i), &needle, &mut folded) {
                        return;
                    }
                    if subset {
                        include(i);
                    }
                    by_extension(&mut map, e, |g| {
                        g.0 = g.0.saturating_add(tree.get(i).bytes(scope.disk));
                        g.1 += 1;
                    });
                });
                if cancel.is_cancelled() {
                    return Self::default();
                }
                out.groups = ranked_groups(map);
            }
            _ => tree.walk_files(scope.dir, cancel, |i| {
                if scope.extension.as_ref().is_none_or(|e| ext(tree.name(i), &mut [0; 32]) == *e)
                    && (!filtered || name_contains(tree.name(i), &needle, &mut folded))
                {
                    if subset {
                        include(i);
                    }
                    out.ids.push(i)
                }
            }),
        }
        if cancel.is_cancelled() {
            return Self::default();
        }
        out.ids
            .sort_unstable_by_key(|&i| (Reverse(tree.get(i).bytes(scope.disk)), i));
        if !subset {
            let root = tree.get(scope.dir);
            matched = tree.counts(scope.dir).files.into();
            logical = root.size;
            allocated = root.disk;
        }
        out.count = matched;
        out.total = if scope.disk { allocated } else { logical };
        if tree.physical {
            out.alternate_total = Some(if scope.disk { logical } else { allocated });
        }
        if out.total == 0 || cancel.is_cancelled() {
            return out;
        }
        out.overview = dense_overview(tree, &out.ids, out.total, scope.disk, cancel);
        if !out.overview.is_empty() {
            // All rows remain selectable in the list. The chart, meter and
            // legend share the same exact aggregation instead of a sampled tail.
            out.legend = out.overview.iter()
                .filter_map(|part| part.kind.clone())
                .filter(|k| k.chars().count() <= 10)
                .collect();
            return out;
        }
        let mut remainder = out.total;
        for i in 0..out.len().min(1536) {
            let bytes = out.bytes(tree, scope, i);
            if bytes == 0 || cancel.is_cancelled() {
                break;
            }
            let mut tile = Tile {
                item: Some(i),
                node: out.id(i),
                bytes,
                inside: Vec::new(),
            };
            if scope.mode == Mode::Folders && !filtered {
                tile.expand(tree, scope.disk, out.total, 1, cancel)
            }
            out.tiles.push(tile);
            remainder = remainder.saturating_sub(bytes);
        }
        if remainder > 0 {
            out.tiles.push(Tile::rest(remainder))
        }
        // Build a small key from the cached map on the query worker. It
        // represents the largest visible file types, not a second disk scan.
        if scope.mode == Mode::Folders && !cancel.is_cancelled() {
            let mut weights = HashMap::<String, u64>::new();
            for tile in &out.tiles {
                tile.type_weights(tree, &mut weights);
            }
            let mut ranked: Vec<_> = weights.into_iter().collect();
            ranked.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            out.legend = ranked.into_iter().map(|(ext, _)| ext).take(10).collect();
        }
        out
    }
}

// This only bounds the nested UI. Each drill-down gets a fresh viewport.
pub const MAX_DEPTH: u8 = 32;
// Auto can fold directory chains into one heading. Bound the scan-query
// cache separately so ordinary 32-level settings don't truncate those chains.
const CACHE_DEPTH: u8 = 96;
impl Tile {
    fn type_weights(&self, tree: &Tree, weights: &mut HashMap<String, u64>) {
        if let Some(id) = self.node && !tree.get(id).folder() {
            let mut scratch = [0; 32];
            let key = ext(tree.name(id), &mut scratch);
            if key.chars().count() <= 10 {
                by_extension(weights, key, |total| *total = total.saturating_add(self.bytes));
            }
        }
        for child in &self.inside {
            child.type_weights(tree, weights);
        }
    }

    // Join only consecutive single-folder levels. Never hide a sibling,
    // including an empty folder or a zero-length file.
    pub fn compact<'a>(&'a self, tree: &Tree, max_chars: usize) -> (&'a Self, Option<String>) {
        let mut tile = self;
        let mut path = String::new();
        let mut chars = 0;
        for _ in 0..7 {
            let [child] = tile.inside.as_slice() else { break };
            let (Some(id), Some(next)) = (tile.node, child.node) else { break };
            if tree.counts(id).children().len() != 1 || !tree.get(next).folder() {
                break;
            }
            if path.is_empty() {
                chars = tree.name(id).len();
            }
            chars += 3 + tree.name(next).len();
            if chars > max_chars { break; }
            if path.is_empty() { path = tree.label(id); }
            path.push_str(" › ");
            path.push_str(&tree.label(next));
            tile = child;
        }
        (tile, (!path.is_empty()).then_some(path))
    }

    // Allocate no temporary tiles during resize. Fold the small tail into
    // one visible tile, preserving its total area and every row in the list.
    pub fn visible(tiles: &[Self], area: f32) -> (&[Self], Option<Self>) {
        let total = tiles.iter().map(|t| t.bytes).sum::<u64>();
        let limit = ((area / 144.) as usize).clamp(12, 1536);
        let min_bytes = (total as f64 * 95. / area.max(1.) as f64) as u64;
        let n = tiles.iter().take(limit).take_while(|t|
            (t.item.is_some() || t.node.is_some()) && t.bytes >= min_bytes
        ).count().max(1).min(tiles.len());
        if n == tiles.len() || (n + 1 == tiles.len() && n < limit) {
            return (tiles, None);
        }
        let tail = tiles[n..].iter().map(|t| t.bytes).sum();
        (&tiles[..n], Some(Self::rest(tail)))
    }
    fn rest(bytes: u64) -> Self {
        Self {
            item: None,
            node: None,
            bytes,
            inside: Vec::new(),
        }
    }
    // Only cache the weight hierarchy. The viewport and the live divider determine
    // the rectangles at render time. Large lists always keep every item.
    fn expand(&mut self, tree: &Tree, disk: bool, total: u64, depth: u8, cancel: &Cancel) {
        let Some(node) = self.node.filter(|&id| tree.get(id).folder()) else {
            return;
        };
        if depth >= CACHE_DEPTH || self.bytes < total.div_ceil(640) || cancel.is_cancelled() {
            return;
        }
        // Wide directories deserve more than a handful of blocks. Keep just
        // the largest children, in O(n log k), without sorting the whole drive.
        let limit = ((self.bytes as f64 / total as f64 * 2048.) as usize).clamp(16, 1024);
        let mut top = std::collections::BinaryHeap::with_capacity(limit + 1);
        for child in tree.counts(node).children() {
            if child & 2047 == 0 && cancel.is_cancelled() {
                return;
            }
            let bytes = tree.get(child).bytes(disk);
            if bytes == 0 { continue; }
            let candidate = (Reverse(bytes), child);
            if top.len() < limit {
                top.push(candidate);
            } else if let Some(mut last) = top.peek_mut() && candidate < *last {
                *last = candidate;
            }
        }
        let mut rest = self.bytes;
        for (Reverse(bytes), id) in top.into_sorted_vec() {
            if bytes < total.div_ceil(12000) && !self.inside.is_empty() {
                break;
            }
            rest = rest.saturating_sub(bytes);
            let mut next = Tile {
                item: None,
                node: Some(id),
                bytes,
                inside: Vec::new(),
            };
            next.expand(tree, disk, total, depth + 1, cancel);
            self.inside.push(next);
        }
        if rest > 0 {
            self.inside.push(Tile::rest(rest))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn common_suffixes_use_borrowed_storage_and_unusual_names_keep_their_group() {
        let mut groups = HashMap::<String, usize>::new();
        for (name, expected) in [
            ("报告.PDF", ".pdf"), ("Résumé.pdf", ".pdf"), ("Photo.RAW.JpG", ".jpg"),
            (".hidden", ""), ("untitled.", ""), ("no extension", ""),
            ("data.ΣΟΣ", ".σος"), ("日本語.資料", ".資料"),
            ("file.ABCDEFGHIJKLMNOPQRSTUVWXYZ123456789", ".abcdefghijklmnopqrstuvwxyz123456789"),
        ] {
            let mut scratch = [0; 32];
            let key = ext(&name.encode_utf16().collect::<Vec<_>>(), &mut scratch);
            assert_eq!(key, expected);
            if expected.is_ascii() && expected.len() <= 32 {
                assert!(matches!(key, std::borrow::Cow::Borrowed(_)));
            }
            by_extension(&mut groups, key, |count| *count += 1);
        }
        assert_eq!(groups[".pdf"], 2);
        assert_eq!(groups[""], 3);
    }
    #[test]
    fn type_summary_counts_the_tail_without_giving_it_a_file_target() {
        let groups = ranked_groups((0..24).rev().map(|i| (format!(".{i:02}"), (100, 3))).collect());
        let parts = overview_slices(groups, 2400);
        assert_eq!(parts.len(), 10);
        assert_eq!(parts.first().unwrap().kind.as_deref(), Some(".00"));
        let tail = parts.last().unwrap();
        assert!(tail.kind.is_none());
        assert_eq!((tail.files, tail.bytes), (45, 1500));
        assert_eq!(parts.iter().map(|p| p.bytes).sum::<u64>(), 2400);
        assert_eq!(parts.iter().map(|p| p.files).sum::<u32>(), 72);
    }

    #[test]
    fn file_colors_match_type_rows_and_keep_common_extensions_apart() {
        let mut colors = std::collections::HashSet::new();
        for kind in ["", ".db", ".exe", ".dll", ".pdf", ".mp4", ".png", ".jpg", ".zip", ".msi", ".zst", ".psd"] {
            let name = format!("示例{}", kind.to_uppercase()).encode_utf16().collect::<Vec<_>>();
            assert_eq!(file_color(&name), extension_color(kind));
            assert!(colors.insert(file_color(&name) % 12));
        }
    }
    #[test]
    fn small_tiles_are_grouped_without_losing_bytes_or_reordering() {
        let tiles: Vec<_> = (0..700).map(|i| Tile {
            item: Some(i), bytes: (700 - i) as u64, node: Some(i as u32), inside: vec![],
        }).collect();
        let mut previous = 0;
        for area in [0., 10000., 400000., 4000000., 30000000.] {
            let (part, tail) = Tile::visible(&tiles, area);
            assert!(part.len() >= previous);
            previous = part.len();
            assert_eq!(part.last().unwrap().item, Some(part.len() - 1));
            assert_eq!(part.iter().chain(tail.as_ref()).map(|t| t.bytes).sum::<u64>(), 700 * 701 / 2);
        }
        assert_eq!(previous, 700);
    }
    #[test]
    fn deep_paths_and_wide_directories_remain_navigable() {
        use super::super::scan;
        let temp = std::env::temp_dir().join(format!("fm-map-depth-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let mut leaf = temp.clone();
        for _ in 0..36 {
            leaf.push("d");
        }
        std::fs::create_dir_all(&leaf).unwrap();
        for i in 0..140 {
            std::fs::write(leaf.join(format!("{i}.dat")), [0u8; 8]).unwrap();
        }
        let stop = Cancel::default();
        let tree = scan::run(&temp, &stop, &scan::Progress::default()).unwrap();
        std::fs::remove_dir_all(&temp).unwrap();
        let rows = Rows::query(&tree, &Scope::root(false), &stop);
        let mut tile = &rows.tiles[0];
        let (last, caption) = tile.compact(&tree, 40);
        assert_eq!(caption.as_deref(), Some("d › d › d › d › d › d › d › d"));
        assert_eq!(tree.counts(last.node.unwrap()).folders, 28);
        assert!(tile.compact(&tree, 2).1.is_none());
        for _ in 1..MAX_DEPTH {
            tile = &tile.inside[0];
        }
        assert_eq!(tree.counts(tile.node.unwrap()).folders, 4);
        let scope = Scope { dir: tile.node.unwrap(), ..Scope::root(false) };
        let rows = Rows::query(&tree, &scope, &stop);
        let mut tile = &rows.tiles[0];
        while tree.get(tile.inside[0].node.unwrap()).folder() {
            tile = &tile.inside[0];
        }
        assert_eq!(tile.inside.len(), 140);
        assert_eq!(tile.bytes, 140 * 8);
    }
    #[test]
    fn resize_changes_axis_and_keeps_area() {
        let wide = partition(&[3, 1], 4.0);
        let tall = partition(&[3, 1], 0.3);
        assert_eq!(wide[0].w, 0.75);
        assert_eq!(wide[1].x, 0.75);
        assert_eq!(tall[0].h, 0.75);
        assert_eq!(tall[1].y, 0.75);
    }
    #[test]
    fn geometry_preserves_shares_and_bounds() {
        for weights in [
            vec![780],
            vec![304, 196, 138, 69, 45, 28],
            vec![1, 1, 1, 1, 1],
            vec![900000, 21, 1],
        ] {
            let total = weights.iter().sum::<u64>() as f32;
            let boxes = partition(&weights, 1.5);
            assert_eq!(boxes.len(), weights.len());
            for (rect, w) in boxes.iter().zip(weights) {
                assert!(rect.x >= 0. && rect.x + rect.w <= 1.0001 && rect.y >= 0. && rect.y + rect.h <= 1.0001);
                assert!((rect.w * rect.h - w as f32 / total).abs() < 0.00001)
            }
        }
        assert!(partition(&[], 1.).is_empty())
    }
    #[test]
    fn file_groups_preserve_hidden_names() {
        for (name, expect) in [
            ("问题.TXT", ".txt"),
            (".profile", ""),
            ("a.b.TxT", ".txt"),
            ("plain", ""),
            ("a.", ""),
        ] {
            assert_eq!(ext(&name.encode_utf16().collect::<Vec<_>>(), &mut [0; 32]), expect)
        }
    }
}
