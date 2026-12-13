use std::path::PathBuf;

pub mod bloom;
pub mod crc32;
pub mod engine;
pub mod memtable;
pub mod sstable;
pub mod wal;

pub use bloom::BloomFilter;
pub use crc32::crc32;
pub use engine::LsmEngine;
pub use memtable::MemTable;
pub use sstable::SsTable;
pub use wal::Wal;

pub type Key = Vec<u8>;
pub type Value = Vec<u8>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Put(Value),
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub key: Key,
    pub entry: Entry,
}

pub struct Config {
    pub data_dir: PathBuf,
    pub memtable_max_bytes: usize,
}
