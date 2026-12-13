use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use lsm_tree::{Config, LsmEngine};

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1).collect::<Vec<String>>();

    if args.is_empty() {
        print_usage();
        return Err("falta un subcomando".to_string());
    }

    let mut data_dir = PathBuf::from("./lsm_data");
    let mut memtable_max_bytes: usize = 4096;

    // Parseo opcional de flags globales antes o después del subcomando
    let mut filtered = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--dir requiere una ruta".to_string())?;
                data_dir = PathBuf::from(val);
            }
            "--memtable-max" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--memtable-max requiere un número en bytes".to_string())?;
                memtable_max_bytes = val
                    .parse::<usize>()
                    .map_err(|_| "valor inválido para --memtable-max".to_string())?;
            }
            "-h" | "--help" | "help" => {
                print_usage();
                return Ok(());
            }
            _ => filtered.push(args[i].clone()),
        }
        i += 1;
    }

    args = filtered;
    let command = args
        .first()
        .ok_or_else(|| "falta un subcomando".to_string())?
        .as_str();

    let config = Config {
        data_dir: data_dir.clone(),
        memtable_max_bytes,
    };

    let mut engine =
        LsmEngine::open(config).map_err(|e| format!("no se pudo abrir el motor: {e}"))?;

    match command {
        "put" => {
            if args.len() != 3 {
                return Err("uso: put <clave> <valor>".to_string());
            }
            let key = args[1].as_bytes().to_vec();
            let value = args[2].as_bytes().to_vec();
            engine
                .put(key, value)
                .map_err(|e| format!("fallo en put: {e}"))?;
            println!("OK");
        }
        "get" => {
            if args.len() != 2 {
                return Err("uso: get <clave>".to_string());
            }
            let key = args[1].as_bytes();
            match engine.get(key).map_err(|e| format!("fallo en get: {e}"))? {
                Some(val) => println!("{}", String::from_utf8_lossy(&val)),
                None => {
                    println!("(no encontrado)");
                    process::exit(1);
                }
            }
        }
        "delete" => {
            if args.len() != 2 {
                return Err("uso: delete <clave>".to_string());
            }
            let key = args[1].as_bytes().to_vec();
            engine
                .delete(key)
                .map_err(|e| format!("fallo en delete: {e}"))?;
            println!("DELETED");
        }
        "flush" => {
            if args.len() != 1 {
                return Err("uso: flush".to_string());
            }
            engine
                .flush_memtable()
                .map_err(|e| format!("fallo en flush: {e}"))?;
            println!("FLUSHED (SSTables actuales: {})", engine.sst_paths.len());
        }
        "compact" => {
            if args.len() != 1 {
                return Err("uso: compact".to_string());
            }
            engine
                .compact()
                .map_err(|e| format!("fallo en compact: {e}"))?;
            println!("COMPACTED (SSTables actuales: {})", engine.sst_paths.len());
        }
        "stats" => {
            if args.len() != 1 {
                return Err("uso: stats".to_string());
            }
            print_stats(&data_dir, memtable_max_bytes, &engine.sst_paths)
                .map_err(|e| format!("fallo al leer estadísticas: {e}"))?;
        }
        other => {
            print_usage();
            return Err(format!("subcomando desconocido: {other}"));
        }
    }

    Ok(())
}

fn print_stats(
    data_dir: &Path,
    memtable_max_bytes: usize,
    sst_paths: &[PathBuf],
) -> std::io::Result<()> {
    let wal_bytes = fs::metadata(data_dir.join("current.wal"))?.len();

    let mut total_sst_bytes: u64 = 0;
    let mut sst_sizes = Vec::with_capacity(sst_paths.len());
    for path in sst_paths {
        let size = fs::metadata(path)?.len();
        total_sst_bytes = total_sst_bytes.checked_add(size).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "el tamaño total de las SSTables excede el límite representable",
            )
        })?;
        sst_sizes.push((path.as_path(), size));
    }

    println!("Directorio:          {}", data_dir.display());
    println!("MemTable max bytes:  {memtable_max_bytes}");
    println!("WAL actual (bytes):  {wal_bytes}");
    println!("SSTables count:      {}", sst_paths.len());
    println!("SSTables total (B):  {total_sst_bytes}");
    for (path, size) in sst_sizes {
        println!("  - {} ({size} bytes)", path.display());
    }

    Ok(())
}

fn print_usage() {
    eprintln!(
        "\
Uso:
  lsm-tree [--dir <ruta>] [--memtable-max <bytes>] <subcomando> [argumentos]

Subcomandos:
  put <clave> <valor>   Inserta o actualiza una clave
  get <clave>           Consulta el valor de una clave
  delete <clave>        Marca una clave como eliminada (tombstone)
  flush                 Vuelca la MemTable actual a una nueva SSTable
  compact               Fusiona SSTables y limpia tombstones
  stats                 Muestra tamaño de WAL y SSTables en disco
  help                  Muestra esta ayuda"
    );
}
