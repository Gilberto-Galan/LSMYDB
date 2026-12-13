// Formato: [op: 1 byte][key_len: u32 LE][val_len: u32 LE][key][val][crc32: u32 LE]

use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use crate::{crc32, Entry, Record};

const RECORD_HEADER_LEN: usize = 9; // 1 byte op + 4 bytes key_len + 4 bytes val_len
const CRC_LEN: usize = 4;

pub struct Wal {
    writer: BufWriter<File>,
    path: PathBuf,
}

impl Wal {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            writer: BufWriter::new(file),
            path,
        })
    }

    pub fn append(&mut self, key: &[u8], entry: &Entry) -> io::Result<()> {
        let payload = Self::encode_payload(key, entry)?;
        let checksum = crc32(&payload);

        self.writer.write_all(&payload)?;
        self.writer.write_all(&checksum.to_le_bytes())?;
        self.writer.flush()
    }

    pub fn replay(path: impl AsRef<Path>) -> io::Result<Vec<Record>> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut reader = BufReader::new(file);
        let mut records = Vec::new();

        loop {
            let mut header = [0u8; RECORD_HEADER_LEN];
            match reader.read_exact(&mut header) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e),
            }

            let op = header[0];
            let key_len = u32::from_le_bytes(header[1..5].try_into().unwrap()) as usize;
            let val_len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;

            let mut body = vec![0u8; key_len + val_len];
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
                        "CRC32 inválido en WAL: esperado {stored_crc:#010x}, calculado {computed_crc:#010x}"
                    ),
                ));
            }

            let key = body[..key_len].to_vec();
            let val = body[key_len..].to_vec();
            let entry = Self::decode_entry(op, val)?;
            records.push(Record { key, entry });
        }

        Ok(records)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn encode_payload(key: &[u8], entry: &Entry) -> io::Result<Vec<u8>> {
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

        let mut buf = Vec::with_capacity(RECORD_HEADER_LEN + key.len() + val.len());
        buf.push(op);
        buf.extend_from_slice(&key_len.to_le_bytes());
        buf.extend_from_slice(&val_len.to_le_bytes());
        buf.extend_from_slice(key);
        buf.extend_from_slice(val);
        Ok(buf)
    }

    fn decode_entry(op: u8, val: Vec<u8>) -> io::Result<Entry> {
        match op {
            1 => Ok(Entry::Put(val)),
            2 => Ok(Entry::Delete),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "operación WAL inválida",
            )),
        }
    }
}
