# lsm-tree

Motor de almacenamiento clave-valor embebido escrito en Rust. Implementa una
estructura **LSM-Tree** para registrar escrituras secuencialmente y mantener
los datos en archivos ordenados en disco. No requiere dependencias externas:
solo utiliza la biblioteca estándar de Rust.

## Características

- Operaciones `put`, `get` y `delete` sobre claves y valores de bytes.
- MemTable ordenada en memoria y descarga automática a archivos SSTable al
  alcanzar el límite configurado.
- Write-Ahead Log (WAL) con CRC32 para recuperar escrituras pendientes y
  detectar registros corruptos al volver a abrir el motor.
- SSTables con registros protegidos por CRC32, índice ordenado y filtro Bloom
  para evitar lecturas innecesarias cuando una clave no está presente.
- Compactación para consolidar versiones y eliminar tombstones.
- Comandos CLI para descargar la MemTable manualmente y consultar tamaños en
  disco.
- También se puede utilizar como biblioteca Rust.

## Requisitos

- Rust y Cargo (instalables desde [rustup.rs](https://rustup.rs/)).

## Compilar y ejecutar

Desde la raíz del proyecto:

```sh
cargo build
cargo run -- --help
```

Los comandos de ejemplo usan `./datos` como directorio persistente. El
directorio se crea automáticamente si no existe:

```sh
# Guardar una clave y consultar su valor
cargo run -- --dir ./datos put usuario:1 alice
cargo run -- --dir ./datos get usuario:1

# Actualizar una clave
cargo run -- --dir ./datos put usuario:1 alicia
cargo run -- --dir ./datos get usuario:1

# Eliminar una clave y compactar los archivos SSTable
cargo run -- --dir ./datos delete usuario:1
cargo run -- --dir ./datos compact

# Descargar manualmente la MemTable y consultar tamaños en disco
cargo run -- --dir ./datos flush
cargo run -- --dir ./datos stats
```

Las operaciones usan el mismo directorio para conservar los datos entre
ejecuciones. Si no se especifica `--dir`, se utiliza `./lsm_data`.

### Opciones

```text
--dir <ruta>                 Directorio donde se almacenan WAL y SSTables
--memtable-max <bytes>       Umbral aproximado para descargar la MemTable
```

Ambas opciones pueden aparecer antes o después del subcomando. Por ejemplo,
este comando usa un umbral pequeño para provocar descargas frecuentes:

```sh
cargo run -- put clave valor --dir ./datos-prueba --memtable-max 128
```

El umbral predeterminado es `4096` bytes. Es una estimación del tamaño de la
MemTable, no un límite exacto de memoria. Las claves y los valores del CLI se
leen como argumentos de texto; para trabajar directamente con bytes binarios,
utiliza la biblioteca Rust.

Los subcomandos disponibles son:

| Comando | Descripción |
| --- | --- |
| `put <clave> <valor>` | Inserta o actualiza una clave. |
| `get <clave>` | Muestra el valor; si no existe, muestra `(no encontrado)` y termina con código de salida `1`. |
| `delete <clave>` | Registra la eliminación de una clave. |
| `flush` | Descarga la MemTable actual a una SSTable; no hace nada si está vacía. |
| `compact` | Fusiona SSTables cuando hay al menos dos y elimina tombstones. |
| `stats` | Muestra el tamaño del WAL, la cantidad y el tamaño total de las SSTables, y el tamaño individual de cada archivo. |
| `help` o `--help` | Muestra la ayuda. |

Cada clave y valor se proporciona como un argumento de terminal. Para valores
con espacios, utiliza las comillas del shell, por ejemplo:

```sh
cargo run -- --dir ./datos put saludo "hola mundo"
cargo run -- --dir ./datos get saludo
```

Ejemplo rápdio en terminal:
```sh
cargo run -- --dir ./mi_db put usuario "username"
cargo run -- --dir ./mi_db stats
cargo run -- --dir ./mi_db flush
cargo run -- --dir ./mi_db stats
```

## Archivos de datos

El directorio elegido contiene:

- `current.wal`: operaciones recientes que permiten reconstruir la MemTable
  al reabrir el motor. Cada registro guarda la operación, longitudes, clave,
  valor y CRC32.
- `sst_000001.sst`, etc.: archivos inmutables cuyos datos están ordenados por
  clave. Cada registro incluye operación, longitudes, clave, valor y CRC32.
  Después de los registros se almacenan el índice y el filtro Bloom.

El footer de cada SSTable ocupa 40 bytes, con estos campos en little-endian:

```text
[index_offset: u64][index_len: u64][bloom_offset: u64][bloom_len: u64]
[num_hashes: u32][reserved: u32]
```

El filtro Bloom usa una tasa de falsos positivos predeterminada del 1 %. Puede
indicar que una clave quizá exista aunque no esté, pero no descarta claves que
sí fueron insertadas. La lectura comprueba primero el filtro y, si es posible
que la clave exista, consulta el índice y valida el CRC32 del registro.

El formato actual requiere el footer de 40 bytes y CRC32 en cada registro. No
hay migrador para SSTables o WAL creados con formatos anteriores; conserva una
copia de esos datos antes de cambiar a esta versión.

## Usar como biblioteca

El crate expone `Config` y `LsmEngine`:

```rust
use std::path::PathBuf;
use lsm_tree::{Config, LsmEngine};

fn main() -> std::io::Result<()> {
    let config = Config {
        data_dir: PathBuf::from("./datos"),
        memtable_max_bytes: 4096,
    };
    let mut db = LsmEngine::open(config)?;

    db.put(b"color".to_vec(), b"azul".to_vec())?;
    assert_eq!(db.get(b"color")?, Some(b"azul".to_vec()));

    db.delete(b"color".to_vec())?;
    assert_eq!(db.get(b"color")?, None);
    Ok(())
}
```

## Pruebas

```sh
# Compila y ejecuta todas las pruebas
cargo test

# Ejecuta una prueba específica por nombre
cargo test wal_replay_detects_corrupted_record_crc32

# Ejecuta una suite de integración
cargo test --test lsm_tree
cargo test --test bloom_tests
cargo test --test crc32_tests

# Muestra la salida estándar (println!) incluso en pruebas que pasan
cargo test -- --nocapture

# Ejecuta las pruebas en modo secuencial
cargo test -- --test-threads=1
```

Las pruebas de integración cubren operaciones del motor, recuperación del WAL,
compactación, Bloom filters y detección de corrupción CRC32. Están en `tests/`,
la carpeta que Cargo autodetecta.
