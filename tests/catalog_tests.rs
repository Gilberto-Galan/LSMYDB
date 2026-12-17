use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lsm_tree::catalog::{Catalog, ColumnDef, DataType};
use lsm_tree::encoding::ValueData;
use lsm_tree::{Config, LsmEngine};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("lsm_catalog_{name}_{nanos}_{seq}"))
}

fn sample_columns() -> Vec<ColumnDef> {
    vec![
        ColumnDef {
            name: "id".to_string(),
            data_type: DataType::Int,
            primary_key: true,
        },
        ColumnDef {
            name: "titulo".to_string(),
            data_type: DataType::Text,
            primary_key: false,
        },
        ColumnDef {
            name: "activo".to_string(),
            data_type: DataType::Bool,
            primary_key: false,
        },
        ColumnDef {
            name: "embedding".to_string(),
            data_type: DataType::Vector,
            primary_key: false,
        },
    ]
}

#[test]
fn create_insert_get_and_delete_rows_with_vector() {
    let dir = temp_dir("crud_vectors");
    let mut engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    let mut catalog = Catalog::load(&engine).unwrap();
    catalog
        .create_table(&mut engine, "documentos", sample_columns())
        .unwrap();

    let row1 = vec![
        ValueData::Int(10),
        ValueData::Text("Nota sobre LSM-Tree".to_string()),
        ValueData::Bool(true),
        ValueData::Vector(vec![0.0, 1.0, -1.0]),
    ];
    let row2 = vec![
        ValueData::Int(-5),
        ValueData::Text("Otra nota".to_string()),
        ValueData::Bool(false),
        ValueData::Vector(vec![2.0, 3.0]),
    ];

    catalog
        .insert_row(&mut engine, "documentos", &row1)
        .unwrap();
    catalog
        .insert_row(&mut engine, "documentos", &row2)
        .unwrap();

    assert_eq!(
        catalog.scan_rows(&engine, "documentos").unwrap(),
        vec![row2.clone(), row1.clone()]
    );
    assert_eq!(
        catalog
            .get_row_by_pk(&engine, "documentos", &ValueData::Int(10))
            .unwrap(),
        Some(row1)
    );
    assert_eq!(
        catalog
            .get_row_by_pk(&engine, "documentos", &ValueData::Int(-5))
            .unwrap(),
        Some(row2)
    );

    catalog
        .delete_row_by_pk(&mut engine, "documentos", &ValueData::Int(10))
        .unwrap();
    assert_eq!(
        catalog
            .get_row_by_pk(&engine, "documentos", &ValueData::Int(10))
            .unwrap(),
        None
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persists_schema_and_rows_across_flush_and_reopen() {
    let dir = temp_dir("reopen_flush");

    {
        let mut engine = LsmEngine::open(Config {
            data_dir: dir.clone(),
            memtable_max_bytes: 1024 * 1024,
        })
        .unwrap();

        let mut catalog = Catalog::load(&engine).unwrap();
        catalog
            .create_table(&mut engine, "chunks", sample_columns())
            .unwrap();

        let row = vec![
            ValueData::Int(1),
            ValueData::Text("Fragmento persistido".to_string()),
            ValueData::Bool(true),
            ValueData::Vector(vec![0.5, 0.25]),
        ];
        catalog.insert_row(&mut engine, "chunks", &row).unwrap();
        engine.flush_memtable().unwrap();
    }

    // Reabrir motor y recuperar tabla desde el catálogo persistido
    let engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    let mut catalog = Catalog::load(&engine).unwrap();
    let schema = catalog.open_table(&engine, "chunks").unwrap();
    assert!(schema.is_some());

    let fetched = catalog
        .get_row_by_pk(&engine, "chunks", &ValueData::Int(1))
        .unwrap();
    assert_eq!(
        fetched,
        Some(vec![
            ValueData::Int(1),
            ValueData::Text("Fragmento persistido".to_string()),
            ValueData::Bool(true),
            ValueData::Vector(vec![0.5, 0.25]),
        ])
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_invalid_types_null_pk_and_duplicate_table() {
    let dir = temp_dir("validations");
    let mut engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    let mut catalog = Catalog::load(&engine).unwrap();
    catalog
        .create_table(&mut engine, "items", sample_columns())
        .unwrap();

    // Tabla duplicada
    assert!(catalog
        .create_table(&mut engine, "items", sample_columns())
        .is_err());

    // Tipo incorrecto en columna `titulo` (se espera Text, se pasa Int)
    let bad_type_row = vec![
        ValueData::Int(1),
        ValueData::Int(999),
        ValueData::Bool(true),
        ValueData::Vector(vec![1.0]),
    ];
    assert!(catalog
        .insert_row(&mut engine, "items", &bad_type_row)
        .is_err());

    // PRIMARY KEY en NULL
    let null_pk_row = vec![
        ValueData::Null,
        ValueData::Text("Sin ID".to_string()),
        ValueData::Bool(false),
        ValueData::Vector(vec![]),
    ];
    assert!(catalog
        .insert_row(&mut engine, "items", &null_pk_row)
        .is_err());

    let _ = fs::remove_dir_all(&dir);
}
