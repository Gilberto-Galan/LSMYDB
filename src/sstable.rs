use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::{crc32, BloomFilter, Entry, Key, Value};

const FOOTER_SIZE: u64 = 40;
const RECORD_HEADER_LEN: usize = 9;
const CRC_LEN: usize = 4;
const DEFAULT_FPR: f64 = 0.01;

#[derive(Debug, Clone)]
struct IndexEntry {
    key: Key,
    offset: u64,
}

// Footer: index_offset, index_len, bloom_offset, bloom_len (u64 LE),
// num_hashes and reserved padding (u32 LE).
struct SsTableFooter {
    index_offset: u64,
    index_len: u64,
    bloom_offset: u64,
    bloom_len: u64,
    num_hashes: u32,
}

pub struct SsTable;

impl SsTable {
    fn read_footer<R: Read + Seek>(reader: &mut R, file_len: u64) -> io::Result<SsTableFooter> {
        if file_len < FOOTER_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SSTable demasiado corta para contener footer",
            ));
        }

        reader.seek(SeekFrom::End(-(FOOTER_SIZE as i64)))?;
        let mut footer_buf = [0u8; FOOTER_SIZE as usize];
        reader.read_exact(&mut footer_buf)?;

        let footer = SsTableFooter {
            index_offset: u64::from_le_bytes(footer_buf[0..8].try_into().unwrap()),
            index_len: u64::from_le_bytes(footer_buf[8..16].try_into().unwrap()),
            bloom_offset: u64::from_le_bytes(footer_buf[16..24].try_into().unwrap()),
            bloom_len: u64::from_le_bytes(footer_buf[24..32].try_into().unwrap()),
            num_hashes: u32::from_le_bytes(footer_buf[32..36].try_into().unwrap()),
        };
        let reserved = u32::from_le_bytes(footer_buf[36..40].try_into().unwrap());

        if footer.index_offset.checked_add(footer.index_len) != Some(footer.bloom_offset)
            || footer
                .bloom_offset
                .checked_add(footer.bloom_len)
                .and_then(|offset| offset.checked_add(FOOTER_SIZE))
                != Some(file_len)
            || footer.bloom_len == 0
            || !(1..=12).contains(&footer.num_hashes)
            || reserved != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Offsets o metadatos de secciones corruptos en SSTable",
            ));
        }

        Ok(footer)
    }

    /// Escribe entradas ordenadas por clave de forma atómica vía archivo temporal.
    pub fn write_sorted(path: &Path, entries: &[(Key, Entry)]) -> io::Result<()> {
        let tmp_path = Self::temp_path(path);
        let file = File::create(&tmp_path)?;
        let mut writer = BufWriter::new(file);

        let mut bloom = BloomFilter::new(entries.len(), DEFAULT_FPR);
        let mut index: Vec<IndexEntry> = Vec::with_capacity(entries.len());
        let mut current_offset: u64 = 0;

        for (key, entry) in entries {
            bloom.insert(key);
            index.push(IndexEntry {
                key: key.clone(),
                offset: current_offset,
            });
            let written = Self::write_record(&mut writer, key, entry)?;
            current_offset = current_offset.checked_add(written).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "SSTable demasiado grande")
            })?;
        }

        let index_offset = current_offset;
        let mut index_bytes_written: u64 = 0;

        for item in &index {
            let k_len: u32 = item.key.len().try_into().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "clave de índice demasiado larga",
                )
            })?;
            writer.write_all(&k_len.to_le_bytes())?;
            writer.write_all(&item.key)?;
            writer.write_all(&item.offset.to_le_bytes())?;
            let key_len: u64 = item.key.len().try_into().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "clave de índice demasiado larga",
                )
            })?;
            index_bytes_written =
                index_bytes_written
                    .checked_add(12 + key_len)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "índice SSTable demasiado grande",
                        )
                    })?;
        }

        let bloom_offset = index_offset
            .checked_add(index_bytes_written)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "SSTable demasiado grande")
            })?;
        let bloom_bytes = bloom.as_bytes();
        let bloom_len: u64 = bloom_bytes.len().try_into().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "Bloom filter demasiado grande")
        })?;
        let num_hashes = bloom.num_hashes();

        writer.write_all(bloom_bytes)?;
        writer.write_all(&index_offset.to_le_bytes())?;
        writer.write_all(&index_bytes_written.to_le_bytes())?;
        writer.write_all(&bloom_offset.to_le_bytes())?;
        writer.write_all(&bloom_len.to_le_bytes())?;
        writer.write_all(&num_hashes.to_le_bytes())?;
        writer.write_all(&0u32.to_le_bytes())?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);

        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    /// Busca una clave en una SSTable.
    /// Devuelve `Ok(Some(Entry::Put(_)))` si existe, `Ok(Some(Entry::Delete))` si hay tombstone,
    /// o `Ok(None)` si la clave no está en este archivo.
    pub fn get(path: &Path, target_key: &[u8]) -> io::Result<Option<Entry>> {
        let file = File::open(path)?;
        let file_len = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let footer = Self::read_footer(&mut reader, file_len)?;

        // 1. Consultar el Bloom filter antes de leer el índice o el bloque de datos
        let bloom_len: usize = footer.bloom_len.try_into().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Bloom filter SSTable demasiado grande",
            )
        })?;
        reader.seek(SeekFrom::Start(footer.bloom_offset))?;
        let mut bloom_buf = vec![0u8; bloom_len];
        reader.read_exact(&mut bloom_buf)?;
        let bloom = BloomFilter::from_bytes(bloom_buf, footer.num_hashes);
        if !bloom.may_contain(target_key) {
            return Ok(None);
        }

        // 2. Cargar el índice
        let index_len: usize = footer.index_len.try_into().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "índice SSTable demasiado grande",
            )
        })?;
        reader.seek(SeekFrom::Start(footer.index_offset))?;
        let mut index_buf = vec![0u8; index_len];
        reader.read_exact(&mut index_buf)?;
        let index = Self::parse_index(&index_buf)?;

        Self::validate_index(&index, footer.index_offset)?;
        if index.is_empty() {
            return Ok(None);
        }

        // 3. Ubicar el último índice con `idx.key <= target_key`
        let pos = index.partition_point(|entry| entry.key.as_slice() <= target_key);
        if pos == 0 {
            return Ok(None);
        }

        let candidate_offset = index[pos - 1].offset;
        reader.seek(SeekFrom::Start(candidate_offset))?;

        // 4. Escanear desde `candidate_offset` hasta el inicio del índice
        while reader.stream_position()? < footer.index_offset {
            let (key, entry) = Self::read_record(&mut reader)?;
            if reader.stream_position()? > footer.index_offset {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Registro SSTable invade el bloque de índice",
                ));
            }
            match key.as_slice().cmp(target_key) {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => return Ok(Some(entry)),
                std::cmp::Ordering::Greater => break,
            }
        }

        Ok(None)
    }

    /// Lee todos los registros ordenados de una SSTable (útil para compactación).
    pub fn read_all(path: &Path) -> io::Result<Vec<(Key, Entry)>> {
        let file = File::open(path)?;
        let file_len = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let footer = Self::read_footer(&mut reader, file_len)?;

        reader.seek(SeekFrom::Start(0))?;
        let mut out = Vec::new();
        while reader.stream_position()? < footer.index_offset {
            out.push(Self::read_record(&mut reader)?);
            if reader.stream_position()? > footer.index_offset {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Registro SSTable invade el bloque de índice",
                ));
            }
        }
        Ok(out)
    }

    /// [op: 1 byte][key_len: u32 LE][val_len: u32 LE][key][val][CRC32: u32 LE]
    fn write_record<W: Write>(writer: &mut W, key: &[u8], entry: &Entry) -> io::Result<u64> {
        let key_len: u32 = key
            .len()
            .try_into()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "clave demasiado larga"))?;
        let (op, val): (u8, &[u8]) = match entry {
            Entry::Put(v) => (1, v.as_slice()),
            Entry::Delete => (2, &[]),
        };
        let val_len: u32 = val
            .len()
            .try_into()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "valor demasiado largo"))?;

        let mut payload = Vec::with_capacity(RECORD_HEADER_LEN + key.len() + val.len());
        payload.push(op);
        payload.extend_from_slice(&key_len.to_le_bytes());
        payload.extend_from_slice(&val_len.to_le_bytes());
        payload.extend_from_slice(key);
        payload.extend_from_slice(val);

        let checksum = crc32(&payload);
        writer.write_all(&payload)?;
        writer.write_all(&checksum.to_le_bytes())?;
        Ok((payload.len() + CRC_LEN) as u64)
    }

    fn read_record<R: Read>(reader: &mut R) -> io::Result<(Key, Entry)> {
        let mut header = [0u8; RECORD_HEADER_LEN];
        reader.read_exact(&mut header)?;

        let op = header[0];
        let key_len = u32::from_le_bytes(header[1..5].try_into().unwrap()) as usize;
        let val_len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
        let body_len = key_len.checked_add(val_len).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "longitud de registro inválida")
        })?;
        let mut body = vec![0u8; body_len];
        reader.read_exact(&mut body)?;

        let mut crc_buf = [0u8; CRC_LEN];
        reader.read_exact(&mut crc_buf)?;
        let stored_crc = u32::from_le_bytes(crc_buf);

        let mut payload = Vec::with_capacity(RECORD_HEADER_LEN + body.len());
        payload.extend_from_slice(&header);
        payload.extend_from_slice(&body);
        let computed_crc = crc32(&payload);
        if stored_crc != computed_crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "CRC32 inválido en SSTable: esperado {stored_crc:#010x}, calculado {computed_crc:#010x}"
                ),
            ));
        }

        let key = body[..key_len].to_vec();
        let val: Value = body[key_len..].to_vec();
        let entry = match op {
            1 => Entry::Put(val),
            2 => Entry::Delete,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "operación inválida en SSTable",
                ))
            }
        };

        Ok((key, entry))
    }

    fn parse_index(buf: &[u8]) -> io::Result<Vec<IndexEntry>> {
        let mut cursor = io::Cursor::new(buf);
        let mut index = Vec::new();

        while (cursor.position() as usize) < buf.len() {
            let mut k_len_buf = [0u8; 4];
            cursor.read_exact(&mut k_len_buf)?;
            let k_len = u32::from_le_bytes(k_len_buf) as usize;
            let remaining = buf.len() - cursor.position() as usize;
            if k_len
                .checked_add(8)
                .map_or(true, |required| required > remaining)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Entrada de índice SSTable truncada",
                ));
            }

            let mut key = vec![0u8; k_len];
            cursor.read_exact(&mut key)?;

            let mut off_buf = [0u8; 8];
            cursor.read_exact(&mut off_buf)?;
            let offset = u64::from_le_bytes(off_buf);

            index.push(IndexEntry { key, offset });
        }

        Ok(index)
    }

    fn validate_index(index: &[IndexEntry], data_end: u64) -> io::Result<()> {
        if index.first().map_or(false, |entry| entry.offset != 0)
            || index.iter().any(|entry| entry.offset >= data_end)
            || index.windows(2).any(|entries| {
                entries[0].offset >= entries[1].offset || entries[0].key > entries[1].key
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Índice SSTable desordenado o con offsets inválidos",
            ));
        }
        Ok(())
    }

    fn temp_path(path: &Path) -> PathBuf {
        let mut os = path.as_os_str().to_os_string();
        os.push(".tmp");
        PathBuf::from(os)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::{self, Seek, SeekFrom, Write};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::SsTable;
    use crate::Entry;

    fn temp_sstable_path() -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("lsm_sstable_{}_{}.sst", std::process::id(), unique))
    }

    #[test]
    fn detects_corrupted_record_checksum() -> io::Result<()> {
        let path = temp_sstable_path();
        SsTable::write_sorted(&path, &[(b"key".to_vec(), Entry::Put(b"value".to_vec()))])?;

        let result = (|| {
            let mut file = OpenOptions::new().write(true).open(&path)?;
            file.seek(SeekFrom::Start(9))?;
            file.write_all(b"K")?;
            drop(file);

            let error = SsTable::get(&path, b"key").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("CRC32 inválido"));
            Ok(())
        })();

        let _ = fs::remove_file(path);
        result
    }
}
