use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::catalog::{Catalog, ColumnDef, DataType, TableSchema};
use crate::encoding::ValueData;
use crate::sql::ast::{
    CompOp, Condition, QueryResult, SelectColumns, Statement, VectorOrderBy, VectorOrderMetric,
};
use crate::sql::parser::parse_sql;
use crate::vector::{cosine_similarity, dot_product, l2_distance};
use crate::{Config, LsmEngine};

const DEFAULT_DB: &str = "default";

pub struct SqlSession {
    root_dir: PathBuf,
    memtable_max_bytes: usize,
    active_db: String,
    engine: LsmEngine,
    catalog: Catalog,
}

impl SqlSession {
    pub fn open(root_dir: PathBuf, memtable_max_bytes: usize) -> io::Result<Self> {
        fs::create_dir_all(&root_dir)?;
        let default_dir = Self::db_path(&root_dir, DEFAULT_DB);
        fs::create_dir_all(&default_dir)?;

        let engine = LsmEngine::open(Config {
            data_dir: default_dir,
            memtable_max_bytes,
        })?;
        let catalog = Catalog::load(&engine)?;

        Ok(Self {
            root_dir,
            memtable_max_bytes,
            active_db: DEFAULT_DB.to_string(),
            engine,
            catalog,
        })
    }

    pub fn active_db(&self) -> &str {
        &self.active_db
    }

    pub fn engine(&self) -> &LsmEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut LsmEngine {
        &mut self.engine
    }

    pub fn execute(&mut self, sql: &str) -> io::Result<QueryResult> {
        let stmt = parse_sql(sql)?;
        self.execute_statement(stmt)
    }

    pub fn execute_statement(&mut self, stmt: Statement) -> io::Result<QueryResult> {
        match stmt {
            Statement::CreateDatabase { name } => {
                Self::validate_db_name(&name)?;
                let target_dir = Self::db_path(&self.root_dir, &name);
                if target_dir.exists() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("la base de datos '{name}' ya existe"),
                    ));
                }
                fs::create_dir_all(&target_dir)?;
                // Inicializa estructura LSM en su carpeta y cierra temporalmente
                let _init_engine = LsmEngine::open(Config {
                    data_dir: target_dir,
                    memtable_max_bytes: self.memtable_max_bytes,
                })?;
                Ok(QueryResult::ok(format!("Base de datos '{name}' creada.")))
            }

            Statement::UseDatabase { name } => {
                Self::validate_db_name(&name)?;
                let target_dir = Self::db_path(&self.root_dir, &name);
                if !target_dir.exists() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("la base de datos '{name}' no existe"),
                    ));
                }

                // Asegura que los cambios actuales queden en su WAL/SSTables antes de cambiar
                let new_engine = LsmEngine::open(Config {
                    data_dir: target_dir,
                    memtable_max_bytes: self.memtable_max_bytes,
                })?;
                let new_catalog = Catalog::load(&new_engine)?;

                self.engine = new_engine;
                self.catalog = new_catalog;
                self.active_db = name.clone();

                Ok(QueryResult::ok(format!("Usando base de datos '{name}'.")))
            }

            Statement::ShowDatabases => {
                let mut dbs = Vec::new();
                for entry in fs::read_dir(&self.root_dir)? {
                    let entry = entry?;
                    if entry.file_type()?.is_dir() {
                        if let Some(name) = entry.file_name().to_str() {
                            if Self::validate_db_name(name).is_ok() {
                                dbs.push(vec![ValueData::Text(name.to_string())]);
                            }
                        }
                    }
                }
                dbs.sort_by(|a, b| match (&a[0], &b[0]) {
                    (ValueData::Text(x), ValueData::Text(y)) => x.cmp(y),
                    _ => Ordering::Equal,
                });
                let count = dbs.len();
                Ok(QueryResult::with_rows(
                    format!("{count} base(s) de datos."),
                    vec!["database".to_string()],
                    dbs,
                ))
            }

            Statement::CreateTable { name, columns } => {
                let cols: Vec<ColumnDef> = columns
                    .into_iter()
                    .map(|c| ColumnDef {
                        name: c.name,
                        data_type: c.data_type,
                        primary_key: c.primary_key,
                    })
                    .collect();
                self.catalog.create_table(&mut self.engine, &name, cols)?;
                Ok(QueryResult::ok(format!("Tabla '{name}' creada.")))
            }

            Statement::Insert { table, values } => {
                self.ensure_table_loaded(&table)?;
                let row: Vec<ValueData> = values.into_iter().map(|l| l.to_value_data()).collect();
                self.catalog.insert_row(&mut self.engine, &table, &row)?;
                Ok(QueryResult::ok("1 fila insertada."))
            }

            Statement::Select {
                columns,
                table,
                filter,
                vector_order,
                limit,
            } => {
                self.ensure_table_loaded(&table)?;
                let schema = self.catalog.get_table(&table).unwrap().clone();

                let projected_indices: Vec<usize> = match columns {
                    SelectColumns::All => (0..schema.columns.len()).collect(),
                    SelectColumns::Named(names) => {
                        let mut idxs = Vec::with_capacity(names.len());
                        for col_name in names {
                            let pos = schema
                                .columns
                                .iter()
                                .position(|c| c.name.eq_ignore_ascii_case(&col_name))
                                .ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidInput,
                                        format!("columna '{col_name}' no existe en '{table}'"),
                                    )
                                })?;
                            idxs.push(pos);
                        }
                        idxs
                    }
                };

                let projected_headers: Vec<String> = projected_indices
                    .iter()
                    .map(|&i| schema.columns[i].name.clone())
                    .collect();

                let all_rows = self.catalog.scan_rows(&self.engine, &table)?;
                // 1. Filtrado relacional (WHERE)
                let mut filtered_rows: Vec<Vec<ValueData>> = Vec::new();
                for row in all_rows {
                    let include = match &filter {
                        Some(cond) => Self::eval_condition(&schema, &row, cond)?,
                        None => true,
                    };
                    if include {
                        filtered_rows.push(row);
                    }
                }

                // 2. Ordenamiento vectorial (ORDER BY COSINE / L2 / DOT)
                if let Some(order_spec) = vector_order {
                    filtered_rows = Self::rank_rows_by_vector(&schema, filtered_rows, &order_spec)?;
                }

                // 3. Límite de resultados (LIMIT)
                if let Some(max_rows) = limit {
                    filtered_rows.truncate(max_rows);
                }

                // 4. Proyección de columnas
                let matched: Vec<Vec<ValueData>> = filtered_rows
                    .iter()
                    .map(|row| projected_indices.iter().map(|&i| row[i].clone()).collect())
                    .collect();
                let count = matched.len();
                Ok(QueryResult::with_rows(
                    format!("{count} fila(s) devuelta(s)."),
                    projected_headers,
                    matched,
                ))
            }

            Statement::Delete { table, filter } => {
                self.ensure_table_loaded(&table)?;
                let schema = self.catalog.get_table(&table).unwrap().clone();
                let all_rows = self.catalog.scan_rows(&self.engine, &table)?;
                let mut deleted = 0usize;

                for row in all_rows {
                    let should_delete = match &filter {
                        Some(cond) => Self::eval_condition(&schema, &row, cond)?,
                        None => true,
                    };
                    if should_delete {
                        let pk_val = &row[schema.pk_index];
                        self.catalog
                            .delete_row_by_pk(&mut self.engine, &table, pk_val)?;
                        deleted += 1;
                    }
                }

                Ok(QueryResult::ok(format!("{deleted} fila(s) eliminada(s).")))
            }

            Statement::DropDatabase { name } => {
                Self::validate_db_name(&name)?;
                if name == DEFAULT_DB {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("no se puede eliminar la base de datos '{DEFAULT_DB}'"),
                    ));
                }
                if self.active_db == name {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "no se puede eliminar la base de datos '{name}' mientras está en uso; ejecuta primero USE {DEFAULT_DB};"
                        ),
                    ));
                }

                let target_dir = Self::db_path(&self.root_dir, &name);
                if !target_dir.exists() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("la base de datos '{name}' no existe"),
                    ));
                }

                fs::remove_dir_all(&target_dir)?;
                Ok(QueryResult::ok(format!(
                    "Base de datos '{name}' eliminada."
                )))
            }
        }
    }

    fn ensure_table_loaded(&mut self, table: &str) -> io::Result<()> {
        if self.catalog.get_table(table).is_none() {
            let found = self.catalog.open_table(&self.engine, table)?;
            if found.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("tabla '{table}' no existe en '{}'", self.active_db),
                ));
            }
        }
        Ok(())
    }

    fn rank_rows_by_vector(
        schema: &TableSchema,
        rows: Vec<Vec<ValueData>>,
        order_spec: &VectorOrderBy,
    ) -> io::Result<Vec<Vec<ValueData>>> {
        let vec_col_idx = schema
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&order_spec.column))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "columna '{}' no existe en '{}'",
                        order_spec.column, schema.name
                    ),
                )
            })?;

        if schema.columns[vec_col_idx].data_type != DataType::Vector {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "la columna '{}' en '{}' no es de tipo VECTOR",
                    order_spec.column, schema.name
                ),
            ));
        }

        let mut scored: Vec<(f32, Vec<ValueData>)> = Vec::with_capacity(rows.len());
        for row in rows {
            match &row[vec_col_idx] {
                ValueData::Vector(candidate) => {
                    let score = match order_spec.metric {
                        VectorOrderMetric::Cosine => {
                            cosine_similarity(&order_spec.query_vector, candidate)?
                        }
                        VectorOrderMetric::L2 => l2_distance(&order_spec.query_vector, candidate)?,
                        VectorOrderMetric::Dot => dot_product(&order_spec.query_vector, candidate)?,
                    };
                    scored.push((score, row));
                }
                ValueData::Null => continue,
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "se esperaba VECTOR en columna '{}', se encontró {other:?}",
                            order_spec.column
                        ),
                    ));
                }
            }
        }

        scored.sort_by(|(a_score, _), (b_score, _)| match order_spec.metric {
            VectorOrderMetric::Cosine | VectorOrderMetric::Dot => {
                b_score.partial_cmp(a_score).unwrap_or(Ordering::Equal)
            }
            VectorOrderMetric::L2 => a_score.partial_cmp(b_score).unwrap_or(Ordering::Equal),
        });

        Ok(scored.into_iter().map(|(_, row)| row).collect())
    }

    fn eval_condition(
        schema: &TableSchema,
        row: &[ValueData],
        cond: &Condition,
    ) -> io::Result<bool> {
        let col_idx = schema
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&cond.column))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("columna '{}' no existe en '{}'", cond.column, schema.name),
                )
            })?;

        let left = &row[col_idx];
        let right = cond.value.to_value_data();

        if matches!(left, ValueData::Null) || matches!(right, ValueData::Null) {
            return Ok(false);
        }

        let ord = Self::compare_values(left, &right)?;
        Ok(match cond.op {
            CompOp::Eq => ord == Ordering::Equal,
            CompOp::Neq => ord != Ordering::Equal,
            CompOp::Lt => ord == Ordering::Less,
            CompOp::Lte => ord != Ordering::Greater,
            CompOp::Gt => ord == Ordering::Greater,
            CompOp::Gte => ord != Ordering::Less,
        })
    }

    fn compare_values(a: &ValueData, b: &ValueData) -> io::Result<Ordering> {
        match (a, b) {
            (ValueData::Int(x), ValueData::Int(y)) => Ok(x.cmp(y)),
            (ValueData::Float(x), ValueData::Float(y)) => x
                .partial_cmp(y)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "comparación con NaN")),
            (ValueData::Int(x), ValueData::Float(y)) => (*x as f64)
                .partial_cmp(y)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "comparación con NaN")),
            (ValueData::Float(x), ValueData::Int(y)) => x
                .partial_cmp(&(*y as f64))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "comparación con NaN")),
            (ValueData::Text(x), ValueData::Text(y)) => Ok(x.cmp(y)),
            (ValueData::Bool(x), ValueData::Bool(y)) => Ok(x.cmp(y)),
            (ValueData::Bytes(x), ValueData::Bytes(y)) => Ok(x.cmp(y)),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no se pueden comparar valores incompatibles: {a:?} y {b:?}"),
            )),
        }
    }

    fn validate_db_name(name: &str) -> io::Result<()> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "nombre de base de datos inválido '{name}' (usa solo letras, números o '_')"
                ),
            ));
        }
        Ok(())
    }

    fn db_path(root_dir: &PathBuf, name: &str) -> PathBuf {
        root_dir.join(name)
    }
}
