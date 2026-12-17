use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lsm_tree::encoding::ValueData;
use lsm_tree::sql::executor::SqlSession;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("lsm_sql_vec_{name}_{nanos}_{seq}"))
}

#[test]
fn sql_vector_order_by_cosine_l2_where_and_limit() {
    let root = temp_dir("hybrid_sql");
    let mut session = SqlSession::open(root.clone(), 64 * 1024).unwrap();

    session.execute("CREATE DATABASE rag_db;").unwrap();
    session.execute("USE rag_db;").unwrap();

    session
        .execute(
            "CREATE TABLE notas (id INT PRIMARY KEY, tema TEXT, publicado BOOL, emb VECTOR);",
        )
        .unwrap();

    session
        .execute("INSERT INTO notas VALUES (1, 'LSM en Rust', true, [0.9, 0.1, 0.0]);")
        .unwrap();
    session
        .execute("INSERT INTO notas VALUES (2, 'Borrador oculto', false, [0.99, 0.01, 0.0]);")
        .unwrap();
    session
        .execute("INSERT INTO notas VALUES (3, 'Similitud coseno', true, [0.7, 0.3, 0.0]);")
        .unwrap();
    session
        .execute("INSERT INTO notas VALUES (4, 'Otro dominio', true, [0.0, 0.0, 1.0]);")
        .unwrap();

    // Consulta híbrida: solo publicados, ordenados por COSINE y limitados a 2
    let cosine_res = session
        .execute(
            "SELECT id, tema FROM notas WHERE publicado = true ORDER BY COSINE(emb, [1.0, 0.0, 0.0]) LIMIT 2;",
        )
        .unwrap();

    assert_eq!(cosine_res.columns, vec!["id".to_string(), "tema".to_string()]);
    assert_eq!(cosine_res.rows.len(), 2);
    assert_eq!(cosine_res.rows[0][0], ValueData::Int(1));
    assert_eq!(cosine_res.rows[1][0], ValueData::Int(3));

    // Distancia L2 sin WHERE, tomando el top 1 (id = 2 tiene el vector más cercano a [1.0, 0.0, 0.0])
    let l2_res = session
        .execute("SELECT id FROM notas ORDER BY L2(emb, [1.0, 0.0, 0.0]) LIMIT 1;")
        .unwrap();

    assert_eq!(l2_res.rows.len(), 1);
    assert_eq!(l2_res.rows[0][0], ValueData::Int(2));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sql_vector_persists_across_reopen() {
    let root = temp_dir("persist_sql_vec");

    {
        let mut session = SqlSession::open(root.clone(), 64 * 1024).unwrap();
        session.execute("CREATE DATABASE memoria;").unwrap();
        session.execute("USE memoria;").unwrap();
        session
            .execute("CREATE TABLE items (id INT PRIMARY KEY, vec VECTOR);")
            .unwrap();
        session
            .execute("INSERT INTO items VALUES (10, [0.25, 0.75]);")
            .unwrap();
        session.engine_mut().flush_memtable().unwrap();
    }

    let mut reopened = SqlSession::open(root.clone(), 64 * 1024).unwrap();
    reopened.execute("USE memoria;").unwrap();
    let res = reopened
        .execute("SELECT id FROM items ORDER BY COSINE(vec, [0.25, 0.75]) LIMIT 1;")
        .unwrap();

    assert_eq!(res.rows.len(), 1);
    assert_eq!(res.rows[0][0], ValueData::Int(10));

    let _ = fs::remove_dir_all(&root);
}