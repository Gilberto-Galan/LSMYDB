use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lsm_tree::{BloomFilter, Config, Entry, LsmEngine, SsTable};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("lsm_bloom_{name}_{nanos}_{seq}"))
}

#[test]
fn bloom_filter_has_no_false_negatives() {
    let mut bloom = BloomFilter::new(200, 0.01);
    let keys: Vec<Vec<u8>> = (0..200)
        .map(|i| format!("clave_existente_{i:04}").into_bytes())
        .collect();

    for k in &keys {
        bloom.insert(k);
    }

    for k in &keys {
        assert!(
            bloom.may_contain(k),
            "el Bloom filter nunca debe producir falsos negativos para {:?}",
            String::from_utf8_lossy(k)
        );
    }
}

#[test]
fn bloom_filter_rejects_most_absent_keys() {
    let mut bloom = BloomFilter::new(100, 0.01);
    for i in 0..100u32 {
        bloom.insert(format!("present_{i:04}").as_bytes());
    }

    let total_absent = 1_000u32;
    let mut rejected = 0u32;

    for i in 0..total_absent {
        let candidate = format!("absent_key_xyz_{i:06}");
        if !bloom.may_contain(candidate.as_bytes()) {
            rejected += 1;
        }
    }

    // Con FPR ~1%, la gran mayoría de claves ausentes deben devolverse como false
    assert!(
        rejected >= 900,
        "se esperaban al menos 900 rechazos de 1000 claves ausentes, hubo {rejected}"
    );
}

#[test]
fn sstable_and_engine_work_with_bloom_filter_persisted_in_footer() {
    let dir = temp_dir("sstable_bloom");
    let mut engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    for i in 0..50u32 {
        let k = format!("item:{i:03}").into_bytes();
        let v = format!("payload:{i:03}").into_bytes();
        engine.put(k, v).unwrap();
    }
    engine.flush_memtable().unwrap();

    assert_eq!(engine.sst_paths.len(), 1);
    let sst_path = &engine.sst_paths[0];

    // Clave presente directa en SsTable y vía LsmEngine
    assert_eq!(
        SsTable::get(sst_path, b"item:025").unwrap(),
        Some(Entry::Put(b"payload:025".to_vec()))
    );
    assert_eq!(
        engine.get(b"item:025").unwrap(),
        Some(b"payload:025".to_vec())
    );

    // Claves inexistentes deben devolver None sin errores
    for i in 0..50u32 {
        let missing = format!("missing_item:{i:03}");
        assert_eq!(SsTable::get(sst_path, missing.as_bytes()).unwrap(), None);
        assert_eq!(engine.get(missing.as_bytes()).unwrap(), None);
    }

    let _ = fs::remove_dir_all(&dir);
}