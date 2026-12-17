use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::PathBuf;

use crate::{Config, Entry, Key, MemTable, SsTable, Value, Wal};

pub struct LsmEngine {
    pub config: Config,
    pub memtable: MemTable,
    pub wal: Wal,
    pub sst_paths: Vec<PathBuf>,
    next_sst_id: u64,
}

impl LsmEngine {
    pub fn open(config: Config) -> io::Result<Self> {
        fs::create_dir_all(&config.data_dir)?;

        let mut sst_paths = Self::discover_sstables(&config.data_dir)?;
        sst_paths.sort();

        let next_sst_id = Self::infer_next_sst_id(&sst_paths);

        let wal_path = config.data_dir.join("current.wal");
        let records = Wal::replay(&wal_path)?;

        let mut memtable = MemTable::new();
        for rec in records {
            memtable.insert(rec.key, rec.entry);
        }

        let wal = Wal::open(&wal_path)?;

        Ok(Self {
            config,
            memtable,
            wal,
            sst_paths,
            next_sst_id,
        })
    }

    pub fn put(&mut self, key: Key, value: Value) -> io::Result<()> {
        let entry = Entry::Put(value);
        self.wal.append(&key, &entry)?;
        self.memtable.insert(key, entry);
        if self.memtable.should_flush(self.config.memtable_max_bytes) {
            self.flush_memtable()?;
        }
        Ok(())
    }

    pub fn delete(&mut self, key: Key) -> io::Result<()> {
        let entry = Entry::Delete;
        self.wal.append(&key, &entry)?;
        self.memtable.insert(key, entry);
        if self.memtable.should_flush(self.config.memtable_max_bytes) {
            self.flush_memtable()?;
        }
        Ok(())
    }

    pub fn get(&self, key: &[u8]) -> io::Result<Option<Value>> {
        if let Some(entry) = self.memtable.get(key) {
            return Ok(match entry {
                Entry::Put(v) => Some(v.clone()),
                Entry::Delete => None,
            });
        }

        for sst_path in self.sst_paths.iter().rev() {
            if let Some(entry) = SsTable::get(sst_path, key)? {
                return Ok(match entry {
                    Entry::Put(v) => Some(v),
                    Entry::Delete => None, // Tombstone corta la búsqueda
                });
            }
        }

        Ok(None)
    }

    /// Devuelve los pares `(Key, Value)` vigentes en el rango semiabierto `[start, end)`.
    /// Si `end` es `None`, recorre hasta el final del espacio de claves.
    pub fn scan_range(&self, start: &[u8], end: Option<&[u8]>) -> io::Result<Vec<(Key, Value)>> {
        let mut merged: BTreeMap<Key, Entry> = BTreeMap::new();

        for sst_path in &self.sst_paths {
            for (key, entry) in SsTable::read_all(sst_path)? {
                if Self::in_range(&key, start, end) {
                    merged.insert(key, entry);
                }
            }
        }

        for (key, entry) in self.memtable.iter() {
            if Self::in_range(key, start, end) {
                merged.insert(key.clone(), entry.clone());
            }
        }

        Ok(merged
            .into_iter()
            .filter_map(|(key, entry)| match entry {
                Entry::Put(value) => Some((key, value)),
                Entry::Delete => None,
            })
            .collect())
    }

    /// Devuelve todos los pares `(Key, Value)` vigentes que empiezan con `prefix`.
    pub fn scan_prefix(&self, prefix: &[u8]) -> io::Result<Vec<(Key, Value)>> {
        if prefix.is_empty() {
            return self.scan_range(&[], None);
        }

        let end = Self::next_prefix_bound(prefix);
        self.scan_range(prefix, end.as_deref())
    }

    fn in_range(key: &[u8], start: &[u8], end: Option<&[u8]>) -> bool {
        if key < start {
            return false;
        }
        match end {
            Some(upper) => key < upper,
            None => true,
        }
    }

    /// Calcula el límite superior exclusivo para un prefijo dado.
    /// Si todos los bytes son `0xFF`, devuelve `None` (sin límite superior).
    fn next_prefix_bound(prefix: &[u8]) -> Option<Vec<u8>> {
        let mut upper = prefix.to_vec();
        for byte in upper.iter_mut().rev() {
            if *byte < u8::MAX {
                *byte += 1;
                return Some(upper);
            }
            *byte = 0;
        }
        None
    }

    pub fn flush_memtable(&mut self) -> io::Result<()> {
        if self.memtable.is_empty() {
            return Ok(());
        }

        // Obtenemos una copia ordenada sin vaciar aún la MemTable
        let sorted: Vec<(Key, Entry)> = self
            .memtable
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if sorted.is_empty() {
            return Ok(());
        }

        let candidate_id = self.next_sst_id;
        let sst_path = self
            .config
            .data_dir
            .join(format!("sst_{candidate_id:06}.sst"));

        SsTable::write_sorted(&sst_path, &sorted)?;

        let wal_path = self.config.data_dir.join("current.wal");
        let tmp_wal = self.config.data_dir.join("current.wal.tmp");
        {
            let tmp_file = File::create(&tmp_wal)?;
            tmp_file.sync_all()?;
        }
        fs::rename(&tmp_wal, &wal_path)?;
        self.wal = Wal::open(&wal_path)?;

        // Solo tras consolidar SSTable y rotar WAL, limpiamos MemTable y avanzamos ID
        self.memtable.clear();
        self.next_sst_id += 1;
        self.sst_paths.push(sst_path);

        Ok(())
    }

    pub fn compact(&mut self) -> io::Result<()> {
        if self.sst_paths.len() < 2 {
            return Ok(());
        }

        let mut merged: BTreeMap<Key, Entry> = BTreeMap::new();
        for path in &self.sst_paths {
            let entries = SsTable::read_all(path)?;
            for (k, v) in entries {
                merged.insert(k, v);
            }
        }

        let compacted: Vec<(Key, Entry)> = merged
            .into_iter()
            .filter(|(_, entry)| !matches!(entry, Entry::Delete))
            .collect();

        let out_path = self
            .config
            .data_dir
            .join(format!("sst_{:06}.sst", self.next_sst_id));
        self.next_sst_id += 1;

        SsTable::write_sorted(&out_path, &compacted)?;

        for old_path in &self.sst_paths {
            if old_path.exists() {
                fs::remove_file(old_path)?;
            }
        }

        self.sst_paths = vec![out_path];
        Ok(())
    }

    fn discover_sstables(dir: &PathBuf) -> io::Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("sst") {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    fn infer_next_sst_id(sst_paths: &[PathBuf]) -> u64 {
        let mut max_id = 0u64;
        for path in sst_paths {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if let Some(num_str) = stem.strip_prefix("sst_") {
                    if let Ok(id) = num_str.parse::<u64>() {
                        max_id = max_id.max(id);
                    }
                }
            }
        }
        max_id + 1
    }
}
