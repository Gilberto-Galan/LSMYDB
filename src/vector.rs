use std::cmp::Ordering;
use std::io;

use crate::catalog::{Catalog, DataType};
use crate::encoding::ValueData;
use crate::LsmEngine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorMetric {
    /// Mayor puntaje = más similar (rango típico en [-1.0, 1.0]).
    Cosine,
    /// Menor puntaje = más cercano (>= 0.0).
    L2,
    /// Mayor puntaje = mayor producto punto.
    DotProduct,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorSearchHit {
    pub score: f32,
    pub row: Vec<ValueData>,
}

/// Calcula el producto punto entre dos vectores de igual dimensión.
pub fn dot_product(a: &[f32], b: &[f32]) -> io::Result<f32> {
    check_dims(a, b)?;
    let sum: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (*x as f64) * (*y as f64))
        .sum();
    Ok(sum as f32)
}

/// Calcula la distancia euclidiana (L2) entre dos vectores de igual dimensión.
pub fn l2_distance(a: &[f32], b: &[f32]) -> io::Result<f32> {
    check_dims(a, b)?;
    let sum_sq: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| {
            let d = (*x as f64) - (*y as f64);
            d * d
        })
        .sum();
    Ok(sum_sq.sqrt() as f32)
}

/// Calcula la similitud coseno entre dos vectores de igual dimensión.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> io::Result<f32> {
    check_dims(a, b)?;
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;

    for (x, y) in a.iter().zip(b.iter()) {
        let xf = *x as f64;
        let yf = *y as f64;
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }

    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 {
        return Ok(0.0);
    }
    Ok((dot / denom) as f32)
}

/// Busca los `top_k` registros más similares/cercanos en `table_name` usando `vector_col`.
/// Si se pasa `row_filter`, solo evalúa las filas que cumplan el predicado.
pub fn search_top_k<F>(
    catalog: &Catalog,
    engine: &LsmEngine,
    table_name: &str,
    vector_col: &str,
    query_vec: &[f32],
    metric: VectorMetric,
    top_k: usize,
    row_filter: Option<&F>,
) -> io::Result<Vec<VectorSearchHit>>
where
    F: Fn(&[ValueData]) -> io::Result<bool>,
{
    if top_k == 0 {
        return Ok(Vec::new());
    }

    let schema = catalog.get_table(table_name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("tabla '{table_name}' no encontrada en el catálogo"),
        )
    })?;

    let col_idx = schema
        .columns
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case(vector_col))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("columna '{vector_col}' no existe en '{table_name}'"),
            )
        })?;

    if schema.columns[col_idx].data_type != DataType::Vector {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "la columna '{vector_col}' en '{table_name}' no es de tipo Vector"
            ),
        ));
    }

    let rows = catalog.scan_rows(engine, table_name)?;
    let mut hits: Vec<VectorSearchHit> = Vec::new();

    for row in rows {
        if let Some(filter_fn) = row_filter {
            if !filter_fn(&row)? {
                continue;
            }
        }

        match &row[col_idx] {
            ValueData::Vector(candidate) => {
                let score = match metric {
                    VectorMetric::Cosine => cosine_similarity(query_vec, candidate)?,
                    VectorMetric::L2 => l2_distance(query_vec, candidate)?,
                    VectorMetric::DotProduct => dot_product(query_vec, candidate)?,
                };
                hits.push(VectorSearchHit { score, row });
            }
            ValueData::Null => continue,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("se esperaba ValueData::Vector en fila, se encontró {other:?}"),
                ));
            }
        }
    }

    hits.sort_by(|a, b| match metric {
        // Para coseno y producto punto, mayor score va primero
        VectorMetric::Cosine | VectorMetric::DotProduct => {
            b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal)
        }
        // Para L2, menor distancia va primero
        VectorMetric::L2 => a.score.partial_cmp(&b.score).unwrap_or(Ordering::Equal),
    });

    hits.truncate(top_k);
    Ok(hits)
}

fn check_dims(a: &[f32], b: &[f32]) -> io::Result<()> {
    if a.len() != b.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "dimensión de vector incompatible: consulta tiene {} y candidato tiene {}",
                a.len(),
                b.len()
            ),
        ));
    }
    Ok(())
}