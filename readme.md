# LSMYDB

LSMYDB es un motor embebido de almacenamiento escrito en Rust. Combina:

- un motor clave-valor basado en una arquitectura LSM-Tree;
- una interfaz SQL mínima con bases de datos y tablas;
- columnas de tipo `VECTOR` y búsquedas por COSINE, L2 y producto punto;
- persistencia mediante WAL y SSTables con CRC32 y filtros Bloom.

No requiere dependencias externas y puede usarse desde la terminal o como
crate Rust.

## Requisitos

- Rust y Cargo (instalables desde [rustup.rs](https://rustup.rs/)).

## Compilar y ejecutar

Desde la raíz del proyecto:

```sh
cargo build
cargo run -- --help
```

El directorio de datos predeterminado es `./lsm_data` y el umbral de la
MemTable es `65536` bytes (`64 KiB`). El directorio se crea automáticamente.

Opciones globales:

```text
--dir <ruta>       Directorio raíz de datos
--mem-max <bytes>  Umbral aproximado de descarga de la MemTable
--memtable-max <bytes>  Nombre alternativo de --mem-max
--db <nombre>      Base de datos inicial al abrir SQL
```

Las opciones pueden aparecer antes o después del comando.

## CLI clave-valor

```sh
# Guardar y consultar
cargo run -- --dir ./datos put usuario:1 alice
cargo run -- --dir ./datos get usuario:1

# Actualizar y eliminar
cargo run -- --dir ./datos put usuario:1 alicia
cargo run -- --dir ./datos delete usuario:1

# Operaciones de persistencia
cargo run -- --dir ./datos flush
cargo run -- --dir ./datos compact
cargo run -- --dir ./datos stats
```

| Comando | Descripción |
| --- | --- |
| `put <clave> <valor>` | Inserta o actualiza una clave. |
| `get <clave>` | Lee una clave; imprime `(no encontrado)` si no existe. |
| `delete <clave>` | Inserta un tombstone para la clave. |
| `flush` | Descarga la MemTable a una SSTable. |
| `compact` | Fusiona SSTables y elimina tombstones. |
| `stats` | Muestra tamaños del WAL y las SSTables. |

Las claves y valores del CLI son texto UTF-8. Para trabajar con bytes binarios,
valores estructurados o vectores, utiliza la API pública de Rust o el
intérprete SQL.

## CLI SQL

Ejecuta una sola sentencia:

```sh
cargo run -- --dir ./datos sql "CREATE DATABASE tienda;"
cargo run -- --dir ./datos sql "USE tienda;"
cargo run -- --dir ./datos sql "CREATE TABLE productos (
  id INT PRIMARY KEY,
  nombre TEXT,
  activo BOOL,
  embedding VECTOR
);"
cargo run -- --dir ./datos sql "INSERT INTO productos VALUES (1, 'Teclado', true, [0.9, 0.1]);"
cargo run -- --dir ./datos sql "SELECT * FROM productos;"
```

O abre el REPL interactivo:

```sh
cargo run -- --dir ./datos sql
```

Para seleccionar una base al iniciar, usa `--db`:

```sh
cargo run -- --dir ./datos --db tienda sql
```

Dentro del REPL, `exit` o `quit` termina la sesión.

### Sentencias SQL soportadas

```sql
CREATE DATABASE nombre;
USE nombre;
SHOW DATABASES;
DROP DATABASE nombre;

CREATE TABLE nombre (
  columna INT PRIMARY KEY,
  texto TEXT,
  activo BOOL,
  cantidad FLOAT,
  datos BYTES,
  embedding VECTOR
);

INSERT INTO nombre VALUES (...);
SELECT * FROM nombre;
SELECT columna1, columna2 FROM nombre
WHERE columna = valor
ORDER BY COSINE(embedding, [1.0, 0.0])
LIMIT 10;
DELETE FROM nombre WHERE columna = valor;
```

Tipos aceptados en `CREATE TABLE`:

| Tipo SQL | Alias admitidos |
| --- | --- |
| `INT` | `INTEGER`, `BIGINT` |
| `FLOAT` | `DOUBLE` |
| `TEXT` | `VARCHAR`, `STRING` |
| `BOOL` | `BOOLEAN` |
| `BYTES` | `BLOB` |
| `VECTOR` | - |

Las tablas requieren exactamente una columna `PRIMARY KEY`. Actualmente la
clave primaria debe ser `INT` o `TEXT`.

Los operadores `WHERE` admitidos son `=`, `!=`, `<`, `<=`, `>`, `>=`.
El orden vectorial admite `COSINE(columna, [..])`, `L2(columna, [..])` y
`DOT(columna, [..])` o `DOT_PRODUCT(columna, [..])`.

## Uso como biblioteca

API clave-valor:

```rust
use std::path::PathBuf;
use lsm_tree::{Config, LsmEngine};

fn main() -> std::io::Result<()> {
    let mut db = LsmEngine::open(Config {
        data_dir: PathBuf::from("./datos"),
        memtable_max_bytes: 64 * 1024,
    })?;

    db.put(b"color".to_vec(), b"azul".to_vec())?;
    assert_eq!(db.get(b"color")?, Some(b"azul".to_vec()));

    db.delete(b"color".to_vec())?;
    assert_eq!(db.get(b"color")?, None);

    let entries = db.scan_prefix(b"")?;
    println!("{entries:?}");
    Ok(())
}
```

API SQL:

```rust
use std::path::PathBuf;
use lsm_tree::sql::executor::SqlSession;

fn main() -> std::io::Result<()> {
    let mut session = SqlSession::open(PathBuf::from("./datos"), 64 * 1024)?;
    session.execute("CREATE TABLE notas (id INT PRIMARY KEY, vec VECTOR);")?;
    session.execute("INSERT INTO notas VALUES (1, [0.9, 0.1]);")?;

    let result = session.execute(
        "SELECT id FROM notas ORDER BY COSINE(vec, [1.0, 0.0]) LIMIT 1;",
    )?;
    println!("{:?}", result.rows);
    Ok(())
}
```

## Organización de datos

Una ejecución SQL organiza los datos bajo el directorio raíz, con una carpeta
por base de datos:

```text
<raíz>/
  default/
    current.wal
    sst_000001.sst
  tienda/
    current.wal
    sst_000001.sst
```

El modo clave-valor usa directamente el directorio indicado por `--dir`.

- `current.wal`: registros recientes con operación, clave, valor y CRC32.
- `sst_*.sst`: datos ordenados e inmutables con índice, filtro Bloom y footer.

## Pruebas

```sh
cargo test

cargo test --test lsm_tree
cargo test --test sql_tests
cargo test --test sql_vector_tests
cargo test --test catalog_tests
cargo test --test vector_tests
cargo test --test bloom_tests
cargo test --test crc32_tests

cargo test -- --nocapture
cargo test -- --test-threads=1
```

Consulta [README_TECNICO.md](README_TECNICO.md) para detalles de formatos,
arquitectura, API, límites conocidos y pruebas.
