# Contexto técnico del proyecto

Este documento complementa el README principal y resume el estado actual del
proyecto para facilitar su revisión o continuación con otra herramienta de
desarrollo.

## 1. Resumen

`LSMYDB` es un motor embebido de almacenamiento clave-valor escrito en Rust.
Utiliza una arquitectura LSM-Tree: mantiene escrituras recientes en memoria y
las descarga a archivos SSTable inmutables. No es un servidor de base de datos
ni implementa SQL.

El proyecto usa Rust 2021 y no declara dependencias externas en `cargo.toml`.
Las claves y valores de la API son `Vec<u8>`; la CLI recibe argumentos de texto.

## 2. Mapa del código

| Archivo | Responsabilidad |
| --- | --- |
| `src/lib.rs` | Tipos públicos (`Config`, `Entry`, `Record`, `Key`, `Value`) y exportaciones del crate. |
| `src/main.rs` | CLI: parseo de opciones y comandos `put`, `get`, `delete`, `flush`, `compact` y `stats`. |
| `src/engine.rs` | Orquesta MemTable, WAL y SSTables; recuperación, lecturas, flush y compactación. |
| `src/memtable.rs` | Tabla ordenada en memoria implementada con `BTreeMap`. |
| `src/wal.rs` | Escritura y reproducción del Write-Ahead Log, con CRC32. |
| `src/sstable.rs` | Escritura, búsqueda y lectura de SSTables; índice, Bloom filter, footer y CRC32. |
| `src/bloom.rs` | Filtro Bloom y serialización de sus bits. |
| `src/crc32.rs` | Implementación de CRC32 utilizada por WAL y SSTables. |
| `tests/lsm_tree.rs` | Pruebas de operaciones del motor, flush, tombstones, compactación y recuperación. |
| `tests/bloom_tests.rs` | Pruebas del Bloom filter y su persistencia en SSTables. |
| `tests/crc32_tests.rs` | Pruebas de detección de corrupción en WAL y SSTables. |

## 3. Tipos y API pública

- `Key` y `Value` son alias de `Vec<u8>`.
- `Entry` representa `Put(Value)` o `Delete` (tombstone).
- `Config` contiene `data_dir` y `memtable_max_bytes`.
- `LsmEngine` expone `open`, `put`, `get`, `delete`, `flush_memtable` y
  `compact`.
- `MemTable` expone `new`, `insert`, `get`, `should_flush` y `drain_sorted`.
- `SsTable` expone `write_sorted`, `get` y `read_all`.
- `Wal` expone `open`, `append`, `replay` y `path`.
- `BloomFilter` expone `new`, `from_bytes`, `insert`, `may_contain`,
  `as_bytes` y `num_hashes`.

## 4. Flujos principales

### Escritura (`put` y `delete`)

1. El motor añade la operación al WAL.
2. Actualiza la MemTable, que mantiene las claves ordenadas.
3. Si el contador aproximado de bytes alcanza `memtable_max_bytes`, llama a
   `flush_memtable`.

El tamaño de la MemTable es una estimación: suma clave, valor y una constante
por inserción. No equivale al uso real de memoria.

### Lectura (`get`)

1. Busca primero en la MemTable.
2. Si no encuentra la clave, revisa las SSTables desde la más reciente a la
   más antigua.
3. En cada SSTable consulta el Bloom filter; si puede existir, carga el índice
   y busca la entrada candidata.
4. Verifica el CRC32 del registro leído.
5. Un tombstone detiene la búsqueda y se devuelve como clave no encontrada.

Un Bloom filter puede producir falsos positivos, pero no debería descartar
claves insertadas.

### Flush

El flush vacía la MemTable ordenada a una nueva SSTable, después rota
`current.wal`. Si la MemTable está vacía, no crea una SSTable.

### Compactación

`compact` no hace nada si hay menos de dos SSTables. En otro caso, lee todas,
fusiona las claves en orden y deja prevalecer las entradas de SSTables más
recientes. Elimina tombstones y escribe el resultado en una nueva SSTable.

### Recuperación al abrir

`LsmEngine::open` crea el directorio si hace falta, descubre los archivos con
extensión `.sst`, ordena sus rutas, determina el próximo ID y reproduce
`current.wal` para reconstruir la MemTable.

## 5. Formatos persistidos

Todos los enteros del formato se escriben en little-endian.

### WAL

Cada registro tiene esta forma:

```text
[op: u8][key_len: u32][value_len: u32][key][value][crc32: u32]
```

`op = 1` representa `Put`; `op = 2`, `Delete`. El CRC32 cubre la cabecera y el
cuerpo, no incluye el propio checksum. `append` escribe el registro y vacía el
`BufWriter`; `replay` valida el CRC antes de devolver cada `Record`.

### SSTable

El archivo contiene, en este orden:

1. Registros ordenados:

   ```text
   [op: u8][key_len: u32][value_len: u32][key][value][crc32: u32]
   ```

2. Índice con una entrada por registro:

   ```text
   [key_len: u32][key][record_offset: u64]
   ```

3. Bytes del Bloom filter.
4. Footer fijo de 40 bytes:

   ```text
   [index_offset: u64][index_len: u64]
   [bloom_offset: u64][bloom_len: u64]
   [num_hashes: u32][reserved: u32]
   ```

El footer valida los límites de las secciones, el número de hashes y el campo
reservado. El Bloom filter se dimensiona con una tasa objetivo de falsos
positivos del 1 % y persiste sus bytes y número de hashes.

## 6. CLI

Uso general:

```sh
cargo run -- [--dir <ruta>] [--memtable-max <bytes>] <comando> [argumentos]
```

- `--dir` usa `./lsm_data` por defecto.
- `--memtable-max` usa `4096` bytes por defecto; es un umbral aproximado.
- Las opciones globales pueden aparecer antes o después del comando.
- `get` imprime `(no encontrado)` y termina con código `1` si no existe la
  clave.
- `stats` informa tamaño del WAL, cantidad de SSTables, tamaño total y tamaño
  individual de cada archivo. Los errores al consultar metadatos se propagan.

Ejemplo:

```sh
cargo run -- --dir ./datos put usuario:1 alice
cargo run -- --dir ./datos get usuario:1
cargo run -- --dir ./datos flush
cargo run -- --dir ./datos stats
cargo run -- --dir ./datos compact
```

## 7. Pruebas y validación

```sh
cargo test
cargo test --test lsm_tree
cargo test --test bloom_tests
cargo test --test crc32_tests
cargo test -- --test-threads=1
```

Las suites cubren operaciones básicas, múltiples SSTables, tombstones,
compactación, recuperación del WAL, IDs después de reabrir, falsos negativos
del Bloom filter y detección de CRC32 inválido.

## 8. Límites y puntos de atención actuales

- No hay niveles de SSTables ni compactación incremental: las lecturas pueden
  revisar varias SSTables y `compact` fusiona todas.
- El índice se carga completo y guarda una entrada por registro; su uso de
  memoria crece con el número de claves.
- `write_sorted` espera que las entradas lleguen ordenadas; no valida el orden
  de entrada.
- `MemTable::insert` incrementa el contador aproximado incluso al reemplazar
  una clave existente.
- `flush_memtable` vacía la MemTable antes de terminar la escritura de la
  SSTable. Si esta falla, el WAL conserva los datos para una futura
  recuperación, pero el motor actual no restaura automáticamente la MemTable.
- En `Wal::replay`, un `UnexpectedEof` al leer la cabecera final se trata como
  fin del WAL; una truncación en el cuerpo o checksum produce error.
- Las SSTables persisten el Bloom filter, que usa `DefaultHasher`; su
  estabilidad entre versiones de Rust no está garantizada. Conviene considerar
  un algoritmo de hash estable si se requiere compatibilidad a largo plazo.
- El formato no tiene identificador de versión ni migrador. Archivos de
  formatos anteriores pueden no ser legibles por la implementación actual.
- No hay API de rangos, lotes, transacciones, acceso concurrente coordinado ni
  protocolo cliente-servidor.

## 9. Próximas mejoras sugeridas

Orden recomendado para continuar el desarrollo:

1. Hacer el flush resistente a fallos y definir explícitamente la recuperación
   de registros WAL truncados.
2. Agregar pruebas de fallo y benchmarks reproducibles.
3. Versionar el formato y definir una migración.
4. Cambiar a índice disperso y compactación por niveles.
5. Añadir iteradores/rangos y luego definir un modelo de concurrencia.
