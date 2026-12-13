use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lsm_tree::{Config, Entry, LsmEngine, SsTable, Wal};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("lsm_crc_{name}_{nanos}_{seq}"))
}

fn flip_byte_at(path: &PathBuf, offset: u64) -> io::Result<()> {
    let mut bytes = Vec::new();
    {
        let mut f = fs::File::open(path)?;
        f.read_to_end(&mut bytes)?;
    }

    let idx = offset as usize;
    assert!(
        idx < bytes.len(),
        "offset {offset} fuera de rango para archivo de {} bytes",
        bytes.len()
    );
    bytes[idx] ^= 0xFF;

    let mut f = OpenOptions::new().write(true).truncate(true).open(path)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&bytes)?;
    f.flush()?;
    Ok(())
}

#[test]
fn wal_replay_detects_corrupted_record_crc32() {
    let dir = temp_dir("wal_corrupt");
    fs::create_dir_all(&dir).unwrap();
    let wal_path = dir.join("current.wal");

    {
        let mut wal = Wal::open(&wal_path).unwrap();
        wal.append(b"k1", &Entry::Put(b"valor_integro_1".to_vec()))
            .unwrap();
        wal.append(b"k2", &Entry::Put(b"valor_integro_2".to_vec()))
            .unwrap();
    }

    // El primer registro tiene: op(1) + key_len(4) + val_len(4) + "k1"(2) + "valor_integro_1"(15) + crc(4)
    // Alteramos un byte dentro del valor del primer registro (offset 13)
    flip_byte_at(&wal_path, 13).unwrap();

    let err = Wal::replay(&wal_path).expect_err("debe fallar por CRC32 inválido en WAL");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // Al abrir el motor, la reproducción del WAL también debe propagar InvalidData
    let open_err = match LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024,
    }) {
        Ok(_) => panic!("LsmEngine::open no debe ignorar un WAL corrupto"),
        Err(e) => e,
    };
    assert_eq!(open_err.kind(), io::ErrorKind::InvalidData);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sstable_get_detects_corrupted_data_block_crc32() {
    let dir = temp_dir("sst_corrupt");
    fs::create_dir_all(&dir).unwrap();
    let sst_path = dir.join("sst_000001.sst");

    let entries = vec![
        (b"alpha".to_vec(), Entry::Put(b"primer_valor".to_vec())),
        (b"beta".to_vec(), Entry::Put(b"segundo_valor".to_vec())),
    ];
    SsTable::write_sorted(&sst_path, &entries).unwrap();

    // El primer registro empieza en el byte 0:
    // op(1) + key_len(4) + val_len(4) + "alpha"(5) + "primer_valor"(12) + crc(4)
    // Alteramos un byte dentro de "primer_valor" (offset 16)
    flip_byte_at(&sst_path, 16).unwrap();

    let err = SsTable::get(&sst_path, b"alpha")
        .expect_err("SsTable::get debe detectar corrupción CRC32 en el bloque de datos");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    let read_all_err =
        SsTable::read_all(&sst_path).expect_err("SsTable::read_all debe detectar corrupción CRC32");
    assert_eq!(read_all_err.kind(), io::ErrorKind::InvalidData);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn valid_wal_and_sstable_pass_crc32_verification() {
    let dir = temp_dir("crc_valid");
    let mut engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    engine
        .put(b"clave_ok".to_vec(), b"dato_valido".to_vec())
        .unwrap();
    engine.flush_memtable().unwrap();

    assert_eq!(
        engine.get(b"clave_ok").unwrap(),
        Some(b"dato_valido".to_vec())
    );
    assert_eq!(
        SsTable::get(&engine.sst_paths[0], b"clave_ok").unwrap(),
        Some(Entry::Put(b"dato_valido".to_vec()))
    );

    let _ = fs::remove_dir_all(&dir);
}