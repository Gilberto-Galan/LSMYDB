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
    std::env::temp_dir().join(format!("lsm_sql_{name}_{nanos}_{seq}"))
}

#[test]
fn runs_databases_tables_insert_select_and_delete() {
    let root = temp_dir("flow");
    let mut session = SqlSession::open(root.clone(), 4096).unwrap();

    session.execute("CREATE DATABASE tienda;").unwrap();
    session.execute("USE tienda;").unwrap();
    assert_eq!(session.active_db(), "tienda");

    session
        .execute("CREATE TABLE productos (id INT PRIMARY KEY, nombre TEXT, activo BOOL);")
        .unwrap();

    session
        .execute("INSERT INTO productos VALUES (1, 'Teclado', true);")
        .unwrap();
    session
        .execute("INSERT INTO productos VALUES (2, 'Mouse', false);")
        .unwrap();

    let res = session
        .execute("SELECT id, nombre FROM productos WHERE activo = true;")
        .unwrap();

    assert_eq!(res.columns, vec!["id".to_string(), "nombre".to_string()]);
    assert_eq!(
        res.rows,
        vec![vec![
            ValueData::Int(1),
            ValueData::Text("Teclado".to_string()),
        ]]
    );

    session
        .execute("DELETE FROM productos WHERE id = 2;")
        .unwrap();

    let all = session.execute("SELECT * FROM productos;").unwrap();
    assert_eq!(all.rows.len(), 1);

    let dbs = session.execute("SHOW DATABASES;").unwrap();
    assert!(!dbs.rows.is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn supports_vector_literals_ordering_and_limit() {
    let root = temp_dir("vectors");
    let mut session = SqlSession::open(root.clone(), 4096).unwrap();

    session
        .execute("CREATE TABLE documentos (id INT PRIMARY KEY, embedding VECTOR);")
        .unwrap();
    session
        .execute("INSERT INTO documentos VALUES (1, [0.9, 0.1]);")
        .unwrap();
    session
        .execute("INSERT INTO documentos VALUES (2, [1, 0]);")
        .unwrap();
    session
        .execute("INSERT INTO documentos VALUES (3, [-0.5, 0.25]);")
        .unwrap();

    let cosine = session
        .execute("SELECT id FROM documentos ORDER BY COSINE(embedding, [1, 0]) LIMIT 2;")
        .unwrap();
    assert_eq!(
        cosine.rows,
        vec![vec![ValueData::Int(2)], vec![ValueData::Int(1)]]
    );

    let l2 = session
        .execute("SELECT id FROM documentos ORDER BY L2(embedding, [1, 0]) LIMIT 1;")
        .unwrap();
    assert_eq!(l2.rows, vec![vec![ValueData::Int(2)]]);

    let dot = session
        .execute("SELECT id FROM documentos ORDER BY DOT_PRODUCT(embedding, [1, 0]) LIMIT 1;")
        .unwrap();
    assert_eq!(dot.rows, vec![vec![ValueData::Int(2)]]);

    let _ = fs::remove_dir_all(&root);
}
