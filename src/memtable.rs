use std::collections::BTreeMap;

use crate::{Entry, Key};

pub struct MemTable {
    entries: BTreeMap<Key, Entry>,
    approx_bytes: usize,
}

impl Default for MemTable {
    fn default() -> Self {
        Self::new()
    }
}

impl MemTable {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            approx_bytes: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> std::collections::btree_map::Iter<'_, Key, Entry> {
        self.entries.iter()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.approx_bytes = 0;
    }

    pub fn insert(&mut self, key: Key, entry: Entry) {
        let entry_size = match &entry {
            Entry::Put(value) => value.len(),
            Entry::Delete => 0,
        };
        self.approx_bytes += key.len() + entry_size + 16;
        self.entries.insert(key, entry);
    }

    pub fn get(&self, key: &[u8]) -> Option<&Entry> {
        self.entries.get(key)
    }

    pub fn should_flush(&self, max_bytes: usize) -> bool {
        self.approx_bytes >= max_bytes
    }

    pub fn drain_sorted(&mut self) -> Vec<(Key, Entry)> {
        self.approx_bytes = 0;
        let entries = std::mem::take(&mut self.entries);
        entries.into_iter().collect()
    }
}
