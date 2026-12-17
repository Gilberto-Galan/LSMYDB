use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lsm_tree::catalog::{Catalog, ColumnDef, DataType};
use lsm_tree::encoding::ValueData;
use lsm_tree::vector::{cosine_similarity, l2_distance, search_top_k, VectorMetric};
use lsm_tree::{Config, LsmEngine};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("lsm_vector_{name}_{nanos}_{seq}"))
}

fn docs_columns() -> Vec<ColumnDef> {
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
            name: "publicado".to_string(),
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
fn cosine_and_l2_top_k_with_hybrid_filter() {
    let dir = temp_dir("top_k_hybrid");
    let mut engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    let mut catalog = Catalog::load(&engine).unwrap();
    catalog
        .create_table(&mut engine, "documentos", docs_columns())
        .unwrap();

    // Filas de ejemplo con vectores de 3 dimensiones
    catalog
        .insert_row(
            &mut engine,
            "documentos",
            &[
                ValueData::Int(1),
                ValueData::Text("LSM-Tree y SSTables".to_string()),
                ValueData::Bool(true),
                ValueData::Vector(vec![0.9, 0.1, 0.0]),
            ],
        )
        .unwrap();

    catalog
        .insert_row(
            &mut engine,
            "documentos",
            &[
                ValueData::Int(2),
                ValueData::Text("Borrador sin publicar muy similar".to_string()),
                ValueData::Bool(false),
                ValueData::Vector(vec![0.95, 0.05, 0.0]),
            ],
        )
        .unwrap();

    catalog
        .insert_row(
            &mut engine,
            "documentos",
            &[
                ValueData::Int(3),
                ValueData::Text("Búsqueda vectorial coseno".to_string()),
                ValueData::Bool(true),
                ValueData::Vector(vec![0.75, 0.25, 0.0]),
            ],
        )
        .unwrap();

    catalog
        .insert_row(
            &mut engine,
            "documentos",
            &[
                ValueData::Int(4),
                ValueData::Text("Tema ortogonal".to_string()),
                ValueData::Bool(true),
                ValueData::Vector(vec![0.0, 0.0, 1.0]),
            ],
        )
        .unwrap();

    let query = vec![1.0, 0.0, 0.0];

    // Búsqueda coseno filtrando solo documentos publicados (`row[2] == Bool(true)`)
    let published_only = |row: &[ValueData]| Ok(matches!(row.get(2), Some(ValueData::Bool(true))));
    let hits = search_top_k(
        &catalog,
        &engine,
        "documentos",
        "embedding",
        &query,
        VectorMetric::Cosine,
        2,
        Some(&published_only),
    )
    .unwrap();

    assert_eq!(hits.len(), 2);
    // El más cercano publicado es id = 1 ([0.9, 0.1, 0.0]), seguido por id = 3 ([0.75, 0.25, 0.0])
    assert_eq!(hits[0].row[0], ValueData::Int(1));
    assert_eq!(hits[1].row[0], ValueData::Int(3));
    assert!(hits[0].score >= hits[1].score);

    // Búsqueda L2 sin filtro (menor distancia = más cercano)
    let l2_hits = search_top_k::<fn(&[ValueData]) -> std::io::Result<bool>>(
        &catalog,
        &engine,
        "documentos",
        "embedding",
        &query,
        VectorMetric::L2,
        1,
        None,
    )
    .unwrap();

    assert_eq!(l2_hits.len(), 1);
    assert_eq!(l2_hits[0].row[0], ValueData::Int(2));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vector_search_persists_across_flush_and_reopen_and_checks_dims() {
    let dir = temp_dir("persist_dims");

    {
        let mut engine = LsmEngine::open(Config {
            data_dir: dir.clone(),
            memtable_max_bytes: 1024 * 1024,
        })
        .unwrap();

        let mut catalog = Catalog::load(&engine).unwrap();
        catalog
            .create_table(&mut engine, "rag_chunks", docs_columns())
            .unwrap();

        catalog
            .insert_row(
                &mut engine,
                "rag_chunks",
                &[
                    ValueData::Int(100),
                    ValueData::Text("Chunk persistido".to_string()),
                    ValueData::Bool(true),
                    ValueData::Vector(vec![0.2, 0.8]),
                ],
            )
            .unwrap();

        engine.flush_memtable().unwrap();
    }

    let engine = LsmEngine::open(Config {
        data_dir: dir.clone(),
        memtable_max_bytes: 1024 * 1024,
    })
    .unwrap();

    let mut catalog = Catalog::load(&engine).unwrap();
    catalog.open_table(&engine, "rag_chunks").unwrap();

    let hits = search_top_k::<fn(&[ValueData]) -> std::io::Result<bool>>(
        &catalog,
        &engine,
        "rag_chunks",
        "embedding",
        &[0.2, 0.8],
        VectorMetric::Cosine,
        1,
        None,
    )
    .unwrap();

    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].row[0], ValueData::Int(100));
    assert!((hits[0].score - 1.0).abs() < 1e-5);

    // Dimensiones distintas deben devolver error en métricas y en search_top_k
    assert!(cosine_similarity(&[1.0, 0.0], &[1.0, 0.0, 0.0]).is_err());
    assert!(l2_distance(&[1.0, 0.0], &[1.0]).is_err());
    assert!(search_top_k::<fn(&[ValueData]) -> std::io::Result<bool>>(
        &catalog,
        &engine,
        "rag_chunks",
        "embedding",
        &[1.0, 0.0, 0.0],
        VectorMetric::Cosine,
        1,
        None,
    )
    .is_err());

    let _ = fs::remove_dir_all(&dir);
}