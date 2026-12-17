# Contexto técnico de LSMYDB

Este documento describe la implementación actual del proyecto.

## 1. Resumen técnico

LSMYDB combina:

- un motor LSM-Tree embebido;
- una capa SQL mínima;
- persistencia en disco con recuperación mediante WAL;
- almacenamiento tabular construido sobre claves y valores del motor.

El crate usa Rust edición 2021 y no declara dependencias externas.

## 2. Componentes

| Archivo | Responsabilidad |
| --- | --- |
| `src/lib.rs` | Exportaciones públicas, `Config`, `Entry`, `Record`, `Key` y `Value`. |
| `src/main.rs` | CLI de clave-valor, SQL REPL y estadísticas. |
| `src/engine.rs` | MemTable, WAL, SSTables, lectura, rangos, flush y compactación. |
| `src/memtable.rs` | MemTable basada en `BTreeMap`. |
| `src/wal.rs` | Escritura y reproducción del WAL con CRC32. |
| `src/sstable.rs` | Escritura y lectura de SSTables, índice y footer. |
| `src/bloom.rs` | Filtro Bloom persistido dentro de cada SSTable. |
| `src/crc32.rs` | Implementación CRC32 usada por WAL y SSTables. |
| `src/encoding.rs` | Codificación de valores tipados usados por SQL y catálogo. |
| `src/catalog.rs` | Esquemas de tablas, claves de filas y codificación de registros. |
| `src/vector.rs` | Métricas COSINE, L2 y producto punto. |
| `src/sql/lexer.rs` | Tokenización de la sintaxis SQL soportada. |
| `src/sql/parser.rs` | Construcción del AST SQL limitado. |
| `src/sql/ast.rs` | Definición del AST y resultados de consulta. |
| `src/sql/executor.rs` | Ejecución SQL, filtros, proyección, borrado y ranking vectorial. |

## 3. API pública

Tipos:

- `Key = Vec<u8>`
- `Value = Vec<u8>`
- `Entry::Put(Value)` y `Entry::Delete`
- `Record { key, entry }`
- `Config { data_dir, memtable_max_bytes }`

Superficies principales:

- `LsmEngine::open`, `put`, `get`, `delete`, `flush_memtable`, `compact`,
  `scan_range` y `scan_prefix`.
- `SqlSession::open`, `execute`, `active_db`, `engine` y `engine_mut`.
- `Catalog::load`, `create_table`, `open_table`, `insert_row`, `scan_rows`,
  `get_row_by_pk` y `delete_row_by_pk`.
- `VectorMetric`, `VectorSearchHit`, `search_top_k`, `cosine_similarity`,
  `l2_distance` y `dot_product`.

El umbral predeterminado de la CLI es `65536` bytes. Es una estimación de
tamaño calculada por MemTable, no un límite exacto de memoria.

## 4. Motor LSM

### MemTable y escritura

`put` y `delete`:

1. añaden el registro al WAL;
2. actualizan la MemTable;
3. si el tamaño aproximado alcanza el umbral, realizan un flush automático.

El contador aproxima el tamaño como clave + valor + una constante por entrada.
No incluye todas las estructuras internas de `BTreeMap`.

### Lectura

`get` busca primero en MemTable. Si no encuentra la clave, revisa las SSTables
desde la más reciente a la más antigua:

1. consulta el filtro Bloom;
2. si el Bloom no descarta la clave, carga el índice;
3. localiza el offset del registro;
4. verifica el CRC32;
5. devuelve el valor o corta al encontrar un tombstone.

`scan_range(start, end)` reúne las SSTables y MemTable en un `BTreeMap`. El
extremo final es exclusivo. `scan_prefix(prefix)` deriva el límite superior del
prefijo mediante el próximo byte lexicográfico.

### Flush

`flush_memtable` no hace nada con una MemTable vacía. Copia las entradas
ordenadas, escribe una nueva SSTable, crea y renombra `current.wal.tmp` a
`current.wal`, abre el nuevo WAL y limpia la MemTable.

La MemTable no se vacía hasta que se completa la escritura de la SSTable y la
rotación del WAL.

### Compactación

`compact` requiere al menos dos SSTables. Fusiona todas las entradas en una
estructura ordenada, dando prevalencia a la tabla posterior en la lista,
elimina tombstones y escribe una nueva SSTable.

Después elimina las SSTables antiguas y deja solo la compactada en
`sst_paths`.

## 5. Recuperación

Al abrir un `LsmEngine`:

1. crea el directorio;
2. descubre archivos `*.sst`;
3. ordena sus rutas por nombre;
4. infiere el siguiente identificador de SSTable;
5. reproduce `current.wal`;
6. incorpora cada operación reproducida a la MemTable;
7. abre el WAL para escritura futura.

El proceso SQL mantiene una carpeta por base de datos bajo el directorio raíz.
`default` se crea siempre. Las bases adicionales se representan como
subdirectorios con nombres de letras ASCII, dígitos o `_`.

## 6. Formatos persistidos

Todos los enteros se almacenan little-endian salvo donde se indique.

### WAL

```text
[op: u8][key_len: u32][value_len: u32][key][value][crc32: u32]
```

- `op = 1`: `Put`
- `op = 2`: `Delete`
- El CRC32 cubre cabecera y cuerpo, sin incluir el checksum.

`replay` valida el checksum de cada registro. Un fin de archivo truncado al
leer una cabecera final se trata como final normal; una truncación en cuerpo o
checksum produce error.

### SSTable

```text
1. registros ordenados
   [op: u8][key_len: u32][value_len: u32][key][value][crc32: u32]

2. índice
   [key_len: u32][key][record_offset: u64]

3. bytes del filtro Bloom

4. footer fijo de 40 bytes
   [index_offset: u64][index_len: u64]
   [bloom_offset: u64][bloom_len: u64]
   [num_hashes: u32][reserved: u32]
```

El filtro usa una tasa objetivo de falsos positivos del 1 %. Puede producir
falsos positivos, pero no falsos negativos tras una inserción válida. El footer
incluye offsets y longitudes, valida límites y el campo reservado.

### Valores SQL

`ValueData` tiene un byte de tipo y una representación binaria:

| Tipo | Codificación |
| --- | --- |
| `Null` | tag `0` |
| `Bool` | tag `1`, byte booleano |
| `Int` | tag `2`, i64 big-endian ordenable por complemento |
| `Float` | tag `3`, f64 little-endian |
| `Text` | tag `4`, longitud u32 big-endian + UTF-8 |
| `Bytes` | tag `5`, longitud u32 big-endian + bytes |
| `Vector` | tag `6`, dimensión u32 little-endian + f32 little-endian |

Los esquemas y filas SQL viven dentro del mismo motor LSM:

- esquema: clave `s` + nombre de tabla;
- contador: clave `mnext_table_id`;
- fila: clave `r` + table_id + clave primaria codificada;
- valor: número de columnas + `ValueData` consecutivos.

Las claves primarias `Int` usan 8 bytes ordenables; las `Text` usan longitud
u32 + contenido.

## 7. Capa SQL

### Sentencias implementadas

- `CREATE DATABASE`
- `USE`
- `SHOW DATABASES`
- `DROP DATABASE`
- `CREATE TABLE`
- `INSERT INTO`
- `SELECT`
- `DELETE FROM`

El parser acepta:

- tipos `INT`, `INTEGER`, `BIGINT`, `FLOAT`, `DOUBLE`, `TEXT`, `VARCHAR`,
  `STRING`, `BOOL`, `BOOLEAN`, `BYTES`, `BLOB` y `VECTOR`;
- literales NULL, booleanos, enteros, flotantes, texto y vectores;
- una condición sencilla en `WHERE`;
- proyección de columnas o `*`;
- `ORDER BY COSINE`, `ORDER BY L2` y `ORDER BY DOT`/`DOT_PRODUCT`;
- `LIMIT`.

Cada tabla debe definir exactamente una clave primaria. `Int` y `Text` son
válidos como clave primaria.

### Ejecución SELECT

1. carga el esquema desde el catálogo;
2. escanea las filas mediante `scan_prefix`;
3. aplica `WHERE`;
4. calcula ranking vectorial si existe `ORDER BY`;
5. aplica `LIMIT`;
6. proyecta las columnas solicitadas.

Una métrica COSINE o DOT usa puntaje descendente. L2 usa distancia ascendente.
Las filas `NULL` se excluyen del ranking vectorial.

### Catálogo

`Catalog::load` carga el contador de IDs y abre esquemas bajo demanda.
`CREATE TABLE` persiste el esquema y actualiza el contador. Los nombres de
tablas se mantienen como claves sensibles al texto tal como usa el HashMap
interno.

`DROP DATABASE` elimina recursivamente su directorio. No puede eliminar
`default` ni la base activa.

## 8. CLI

Uso:

```text
lsm-tree [--dir <ruta>] [--mem-max <bytes>]
         [--memtable-max <bytes>] [--db <nombre>] <comando>
```

Comandos:

```text
sql | query [sentencia]  Ejecuta SQL o abre el REPL
put <clave> <valor>      Escritura clave-valor
get <clave>              Lectura clave-valor
delete <clave>           Tombstone clave-valor
flush                    Descarga MemTable
compact                  Compacta SSTables
stats                    Reporta espacio en disco
```

Sin subcomando, la CLI muestra ayuda.

## 9. Pruebas

Suites disponibles:

```text
lsm_tree       Motor, rangos, prefijos, flush, tombstones y compactación
sql_tests      Bases de datos, tablas, CRUD SQL y vectores básicos
sql_vector_tests  SQL vectorial híbrido y persistencia
catalog_tests  Catálogo, codificación y esquemas
vector_tests   Métricas y búsqueda top-k
bloom_tests    Falsos negativos, persistencia y rechazo Bloom
crc32_tests    Corrupción de WAL y SSTables
```

Comandos útiles:

```sh
cargo test
cargo test --test sql_vector_tests
cargo test --test lsm_tree
cargo test -- --test-threads=1
cargo test -- --nocapture
```

## 10. Límites conocidos

- Sin niveles ni compactación incremental.
- Sin índices secundarios ni API SQL de rangos generalizada.
- Sin orden SQL, por ejemplo `ORDER BY` normal fuera de vectorial.
- Sin `UPDATE`, `JOIN`, agregaciones o subconsultas.
- Sin transacciones ni concurrencia coordinada.
- Sin servidor cliente-servidor ni transporte de red.
- Sin versión de formato en el archivo ni migrador.
- Sin API asíncrona.
- `MemTable::insert` incrementa el contador aproximado incluso al reemplazar
  una clave.
- `write_sorted` espera entradas ordenadas y no las valida.
- El índice se carga completo y mantiene una entrada por registro.
- El hash del Bloom usa `DefaultHasher`, cuya estabilidad no está garantizada
  entre versiones de Rust.
- `DROP DATABASE` elimina archivos directamente sin confirmación adicional.
- Las condiciones SQL se evalúan como predicado único; no hay `AND`/`OR`.
- Los valores `NaN` pueden producir errores al compararlos.

## 11. Evolución sugerida

Prioridad recomendada:

1. Versionar formatos y agregar migración.
2. Endurecer recuperación ante fallos de flush y truncamientos parciales.
3. Sustituir el índice completo por un índice disperso.
4. Incorporar compactación por niveles.
5. Ampliar SQL con `UPDATE`, índices secundarios, `AND`/`OR` y rangos.
6. Agregar concurrencia, transacciones e iteradores públicos.
