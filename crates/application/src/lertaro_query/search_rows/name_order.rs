use fm_contracts::Entry;
use fm_directory::alphabet_jump::{self, Sections};
use fm_index::NativeEntryOrder;
use std::ops::Range;

#[derive(Default)]
pub(super) struct NameOrder {
    partition_ends: Vec<usize>,
    ties: Vec<Range<usize>>,
    sections: [Sections; 2],
}

impl NameOrder {
    pub(super) fn sections(&self, descending: bool) -> Sections {
        self.sections[usize::from(descending)]
    }

    fn reverse_partition(&self, index: usize) -> usize {
        let partition = self.partition_ends.partition_point(|&end| end <= index);
        let end = self.partition_ends[partition];
        let start = partition.checked_sub(1).map_or(0, |prev| self.partition_ends[prev]);
        start + (end - 1 - index)
    }

    fn reverse_tie(&self, index: usize) -> usize {
        let tie = self.ties.partition_point(|tie| tie.end <= index);
        self.ties.get(tie).filter(|tie| tie.contains(&index))
            .map_or(index, |tie| tie.start + (tie.end - 1 - index))
    }

    pub(super) fn physical_index(&self, index: usize) -> usize {
        self.reverse_tie(self.reverse_partition(index))
    }

    pub(super) fn displayed_index(&self, index: usize) -> usize {
        self.reverse_partition(self.reverse_tie(index))
    }
}

#[derive(Default)]
pub(super) struct Builder {
    result: NameOrder,
    symbols: Vec<u8>,
    name_start: usize,
}

impl Builder {
    fn finish_name(&mut self, end: usize) {
        if end - self.name_start > 1 {
            self.result.ties.push(self.name_start..end);
        }
        self.name_start = end;
    }

    pub(super) fn push(&mut self, entry: &Entry, previous: Option<&Entry>, order: &NativeEntryOrder) {
        let index = self.symbols.len();
        if let Some(previous) = previous {
            // Keep relevance/grouping and the order of equal names in both directions.
            if !order.fixed_order(previous, entry).is_eq() {
                self.result.partition_ends.push(index);
                self.finish_name(index);
            } else if !order.primary_order(previous, entry).is_eq() {
                self.finish_name(index);
            }
        }
        let group = alphabet_jump::group(&entry.name);
        self.result.sections[0].add_group(group, index, entry.is_dir);
        self.symbols.push(group * 2 + u8::from(entry.is_dir));
    }

    pub(super) fn finish(mut self) -> NameOrder {
        let len = self.symbols.len();
        self.finish_name(len);
        self.result.partition_ends.push(len);
        for index in 0..len {
            let symbol = self.symbols[self.result.physical_index(index)];
            self.result.sections[1].add_group(symbol / 2, index, symbol % 2 != 0);
        }
        self.result
    }
}
