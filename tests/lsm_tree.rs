use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lsm_tree::{Config, LsmEngine};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_data_dir(test_name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("lsm_test_{test_name}_{nanos}_{seq}"))
}

fn make_config(dir: &PathBuf, memtable_max_bytes: usize) -> Config {
    Config {
        data_dir: dir.clone(),
        memtable_max_bytes,
    }
}

#[test]
fn put_get_overwrite_and_missing_keys() {
    let dir = temp_data_dir("put_get");
    let mut engine = LsmEngine::open(make_config(&dir, 1024 * 1024)).expect("open engine");

    assert_eq!(engine.get(b"clave_inexistente").unwrap(), None);

    engine.put(b"user:1".to_vec(), b"alice".to_vec()).unwrap();
    engine.put(b"user:2".to_vec(), b"bob".to_vec()).unwrap();

    assert_eq!(engine.get(b"user:1").unwrap(), Some(b"alice".to_vec()));
    assert_eq!(engine.get(b"user:2").unwrap(), Some(b"bob".to_vec()));

    // Sobrescritura de clave existente
    engine.put(b"user:1".to_vec(), b"alice_v2".to_vec()).unwrap();
    assert_eq!(engine.get(b"user:1").unwrap(), Some(b"alice_v2".to_vec()));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scans_ranges_and_prefixes_with_latest_values_and_tombstones() {
    let dir = temp_data_dir("scan");
    let mut engine = LsmEngine::open(make_config(&dir, 1024 * 1024)).expect("open engine");

    engine.put(b"a1".to_vec(), b"old".to_vec()).unwrap();
    engine.put(b"a2".to_vec(), b"to_delete".to_vec()).unwrap();
    engine
        .put(b"b1".to_vec(), b"end_excluded".to_vec())
        .unwrap();
    engine.flush_memtable().unwrap();

    engine.put(b"a1".to_vec(), b"new".to_vec()).unwrap();
    engine.delete(b"a2".to_vec()).unwrap();
    engine.put(b"a3".to_vec(), b"memtable".to_vec()).unwrap();
    engine.put(vec![u8::MAX], b"ff_prefix".to_vec()).unwrap();
    engine
        .put(vec![u8::MAX, 1], b"ff_prefix_child".to_vec())
        .unwrap();

    assert_eq!(
        engine.scan_range(b"a1", Some(b"b1")).unwrap(),
        vec![
            (b"a1".to_vec(), b"new".to_vec()),
            (b"a3".to_vec(), b"memtable".to_vec()),
        ]
    );
    assert_eq!(
        engine.scan_prefix(b"a").unwrap(),
        vec![
            (b"a1".to_vec(), b"new".to_vec()),
            (b"a3".to_vec(), b"memtable".to_vec()),
        ]
    );
    assert_eq!(
        engine.scan_prefix(&[u8::MAX]).unwrap(),
        vec![
            (vec![u8::MAX], b"ff_prefix".to_vec()),
            (vec![u8::MAX, 1], b"ff_prefix_child".to_vec()),
        ]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn automatic_flush_and_reading_across_sstables() {
    let dir = temp_data_dir("auto_flush");
    // Umbral pequeño para forzar múltiples SSTables durante la carga
    let mut engine = LsmEngine::open(make_config(&dir, 96)).expect("open engine");

    for i in 0..20u32 {
        let k = format!("key_{i:04}").into_bytes();
        let v = format!("value_payload_{i:04}_padding").into_bytes();
        engine.put(k, v).unwrap();
    }

    assert!(
        engine.sst_paths.len() >= 2,
        "deberían haberse generado al menos 2 SSTables, hay {}",
        engine.sst_paths.len()
    );

    for i in 0..20u32 {
        let k = format!("key_{i:04}").into_bytes();
        let expected = format!("value_payload_{i:04}_padding").into_bytes();
        assert_eq!(engine.get(&k).unwrap(), Some(expected));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tombstones_hide_older_sstable_values() {
    let dir = temp_data_dir("tombstone_sstable");
    let mut engine = LsmEngine::open(make_config(&dir, 1024 * 1024)).expect("open engine");

    // Escribir y hacer flush para consolidar en SSTable #1
    engine.put(b"session:abc".to_vec(), b"token_123".to_vec()).unwrap();
    engine.put(b"session:keep".to_vec(), b"token_999".to_vec()).unwrap();
    engine.flush_memtable().unwrap();

    assert_eq!(engine.sst_paths.len(), 1);
    assert_eq!(
        engine.get(b"session:abc").unwrap(),
        Some(b"token_123".to_vec())
    );

    // Borrar una clave que ya está en disco (crea tombstone en MemTable)
    engine.delete(b"session:abc".to_vec()).unwrap();
    assert_eq!(engine.get(b"session:abc").unwrap(), None);

    // Hacer flush del tombstone a una segunda SSTable y volver a consultar
    engine.flush_memtable().unwrap();
    assert_eq!(engine.sst_paths.len(), 2);
    assert_eq!(engine.get(b"session:abc").unwrap(), None);
    assert_eq!(
        engine.get(b"session:keep").unwrap(),
        Some(b"token_999".to_vec())
    );

    // Reinsertar la clave borrada debe devolver el nuevo valor
    engine
        .put(b"session:abc".to_vec(), b"token_456".to_vec())
        .unwrap();
    assert_eq!(
        engine.get(b"session:abc").unwrap(),
        Some(b"token_456".to_vec())
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compaction_merges_versions_and_purges_tombstones() {
    let dir = temp_data_dir("compaction");
    let mut engine = LsmEngine::open(make_config(&dir, 1024 * 1024)).expect("open engine");

    // SSTable 1
    engine.put(b"k1".to_vec(), b"v1_old".to_vec()).unwrap();
    engine.put(b"k2".to_vec(), b"v2_to_delete".to_vec()).unwrap();
    engine.put(b"k3".to_vec(), b"v3_stable".to_vec()).unwrap();
    engine.flush_memtable().unwrap();

    // SSTable 2
    engine.put(b"k1".to_vec(), b"v1_newer".to_vec()).unwrap();
    engine.delete(b"k2".to_vec()).unwrap();
    engine.flush_memtable().unwrap();

    // SSTable 3
    engine.put(b"k1".to_vec(), b"v1_latest".to_vec()).unwrap();
    engine.put(b"k4".to_vec(), b"v4_new".to_vec()).unwrap();
    engine.flush_memtable().unwrap();

    assert_eq!(engine.sst_paths.len(), 3);

    engine.compact().unwrap();

    assert_eq!(
        engine.sst_paths.len(),
        1,
        "tras compactar todo el historial debe quedar una sola SSTable"
    );

    assert_eq!(engine.get(b"k1").unwrap(), Some(b"v1_latest".to_vec()));
    assert_eq!(engine.get(b"k2").unwrap(), None);
    assert_eq!(engine.get(b"k3").unwrap(), Some(b"v3_stable".to_vec()));
    assert_eq!(engine.get(b"k4").unwrap(), Some(b"v4_new".to_vec()));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reopen_recovers_wal_and_existing_sstables_and_continues_ids() {
    let dir = temp_data_dir("reopen_recovery");

    {
        let mut engine = LsmEngine::open(make_config(&dir, 1024 * 1024)).expect("open #1");

        // Consolidar un lote en disco
        engine.put(b"persisted:1".to_vec(), b"one".to_vec()).unwrap();
        engine.put(b"persisted:del".to_vec(), b"bye".to_vec()).unwrap();
        engine.flush_memtable().unwrap();
        engine.delete(b"persisted:del".to_vec()).unwrap();
        engine.flush_memtable().unwrap();

        // Dejar escrituras recientes solo en el WAL (sin flush explícito)
        engine.put(b"wal_only:1".to_vec(), b"from_wal".to_vec()).unwrap();
        engine.put(b"persisted:1".to_vec(), b"one_updated_in_wal".to_vec()).unwrap();
        engine.delete(b"wal_only:temp".to_vec()).unwrap();
        engine.put(b"wal_only:temp".to_vec(), b"temp_val".to_vec()).unwrap();
        engine.delete(b"wal_only:temp".to_vec()).unwrap();
    } // Se suelta el motor sin cerrar explícitamente (simula reinicio/caída)

    {
        let mut engine = LsmEngine::open(make_config(&dir, 1024 * 1024)).expect("open #2");

        assert_eq!(engine.sst_paths.len(), 2);
        assert_eq!(
            engine.get(b"persisted:1").unwrap(),
            Some(b"one_updated_in_wal".to_vec())
        );
        assert_eq!(engine.get(b"persisted:del").unwrap(), None);
        assert_eq!(
            engine.get(b"wal_only:1").unwrap(),
            Some(b"from_wal".to_vec())
        );
        assert_eq!(engine.get(b"wal_only:temp").unwrap(), None);

        // Verificar que un nuevo flush no sobrescribe sst_000001.sst ni sst_000002.sst
        engine.put(b"after_reopen".to_vec(), b"ok".to_vec()).unwrap();
        engine.flush_memtable().unwrap();
        assert_eq!(engine.sst_paths.len(), 3);
        assert!(
            engine.sst_paths[2]
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap()
                .starts_with("sst_000003"),
            "el siguiente SSTable debe continuar la numeración en 000003"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}