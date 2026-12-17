use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use lsm_tree::encoding::ValueData;
use lsm_tree::sql::executor::SqlSession;
use lsm_tree::{Config, LsmEngine};

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();

    let mut data_dir = PathBuf::from("./lsm_data");
    let mut memtable_max_bytes: usize = 64 * 1024;
    let mut initial_db: Option<String> = None;

    // Parseo simple de flags globales: --dir <ruta> --mem-max <bytes> --db <nombre>
    let mut i = 1;
    let mut rest: Vec<String> = Vec::new();
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => {
                if i + 1 >= args.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "falta valor para --dir",
                    ));
                }
                data_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--mem-max" | "--memtable-max" => {
                if i + 1 >= args.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "falta valor para --mem-max",
                    ));
                }
                memtable_max_bytes = args[i + 1].parse().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--mem-max debe ser un número")
                })?;
                i += 2;
            }
            "--db" => {
                if i + 1 >= args.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "falta valor para --db",
                    ));
                }
                initial_db = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }

    let cmd = rest.first().map(|s| s.as_str()).unwrap_or("help");

    match cmd {
        "query" | "sql" => {
            let mut session = SqlSession::open(data_dir, memtable_max_bytes)?;
            if let Some(db) = initial_db {
                session.execute(&format!("USE {db};"))?;
            }

            if rest.len() >= 2 {
                let sql = rest[1..].join(" ");
                run_sql_line(&mut session, &sql)?;
            } else {
                run_repl(&mut session)?;
            }
        }
        "put" => {
            if rest.len() < 3 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "uso: put <clave> <valor>",
                ));
            }
            let mut engine = LsmEngine::open(Config {
                data_dir,
                memtable_max_bytes,
            })?;
            engine.put(rest[1].as_bytes().to_vec(), rest[2].as_bytes().to_vec())?;
            println!("OK");
        }
        "get" => {
            if rest.len() < 2 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "uso: get <clave>",
                ));
            }
            let engine = LsmEngine::open(Config {
                data_dir,
                memtable_max_bytes,
            })?;
            match engine.get(rest[1].as_bytes())? {
                Some(v) => println!("{}", String::from_utf8_lossy(&v)),
                None => println!("(no encontrado)"),
            }
        }
        "delete" => {
            if rest.len() < 2 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "uso: delete <clave>",
                ));
            }
            let mut engine = LsmEngine::open(Config {
                data_dir,
                memtable_max_bytes,
            })?;
            engine.delete(rest[1].as_bytes().to_vec())?;
            println!("OK");
        }
        "flush" => {
            let mut engine = LsmEngine::open(Config {
                data_dir,
                memtable_max_bytes,
            })?;
            engine.flush_memtable()?;
            println!("Flush completado.");
        }
        "compact" => {
            let mut engine = LsmEngine::open(Config {
                data_dir,
                memtable_max_bytes,
            })?;
            engine.compact()?;
            println!("Compactación completada.");
        }
        "stats" => {
            let engine = LsmEngine::open(Config {
                data_dir: data_dir.clone(),
                memtable_max_bytes,
            })?;
            print_stats(&data_dir, memtable_max_bytes, &engine.sst_paths)?;
        }
        _ => {
            print_usage();
        }
    }

    Ok(())
}

fn run_repl(session: &mut SqlSession) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    println!("LSMYDB SQL interactivo. Escribe 'exit' o 'quit' para salir.");
    loop {
        print!("{} ({})> ", "lsmydb", session.active_db());
        stdout.flush()?;

        let mut line = String::new();
        let bytes_read = stdin.lock().read_line(&mut line)?;
        if bytes_read == 0 {
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("exit") || trimmed.eq_ignore_ascii_case("quit") {
            break;
        }

        if let Err(e) = run_sql_line(session, trimmed) {
            eprintln!("Error: {e}");
        }
    }

    Ok(())
}

fn run_sql_line(session: &mut SqlSession, sql: &str) -> io::Result<()> {
    let res = session.execute(sql)?;
    if !res.columns.is_empty() {
        let header = res.columns.join(" | ");
        println!("{header}");
        println!("{}", "-".repeat(header.len().max(10)));
        for row in &res.rows {
            let formatted: Vec<String> = row.iter().map(format_value).collect();
            println!("{}", formatted.join(" | "));
        }
    }
    println!("{}", res.message);
    Ok(())
}

fn format_value(v: &ValueData) -> String {
    match v {
        ValueData::Null => "NULL".to_string(),
        ValueData::Bool(b) => b.to_string(),
        ValueData::Int(i) => i.to_string(),
        ValueData::Float(f) => f.to_string(),
        ValueData::Text(s) => format!("'{s}'"),
        ValueData::Bytes(b) => format!("<{} bytes>", b.len()),
        ValueData::Vector(vec) => format!("Vector(dim={})", vec.len()),
    }
}

fn print_stats(
    data_dir: &Path,
    memtable_max_bytes: usize,
    sst_paths: &[PathBuf],
) -> io::Result<()> {
    let wal_bytes = fs::metadata(data_dir.join("current.wal"))?.len();

    let mut total_sst_bytes: u64 = 0;
    let mut sst_sizes = Vec::with_capacity(sst_paths.len());
    for path in sst_paths {
        let size = fs::metadata(path)?.len();
        total_sst_bytes = total_sst_bytes.checked_add(size).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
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
    println!(
        "Uso:
  lsm-tree [--dir <ruta>] [--mem-max <bytes>] [--db <nombre>] <comando>

Comandos:
  sql | query [\"<sentencia SQL>\"]   Ejecuta una consulta o abre el modo interactivo
  put <clave> <valor>               Inserta clave-valor crudo en el motor LSM
  get <clave>                       Lee clave cruda del motor LSM
  delete <clave>                    Elimina clave cruda (tombstone)
  flush                             Vuelca MemTable a SSTable
  compact                           Compacta SSTables
  stats                             Muestra tamaño de WAL y SSTables en disco"
    );
}
