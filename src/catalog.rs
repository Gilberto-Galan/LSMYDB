use std::collections::HashMap;
use std::io;

use crate::encoding::{
    decode_i64_sortable, decode_len_prefixed, decode_u64_be, decode_value_data,
    encode_i64_sortable, encode_len_prefixed, encode_u64_be, encode_value_data, ValueData,
};
use crate::{Entry, Key, LsmEngine, Value};

const PREFIX_SCHEMA: u8 = b's';
const PREFIX_ROW: u8 = b'r';
const PREFIX_META: u8 = b'm';
const META_NEXT_TABLE_ID: &[u8] = b"next_table_id";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataType {
    Bool,
    Int,
    Float,
    Text,
    Bytes,
    Vector,
}

impl DataType {
    fn to_tag(self) -> u8 {
        match self {
            DataType::Bool => 1,
            DataType::Int => 2,
            DataType::Float => 3,
            DataType::Text => 4,
            DataType::Bytes => 5,
            DataType::Vector => 6,
        }
    }

    fn from_tag(tag: u8) -> io::Result<Self> {
        match tag {
            1 => Ok(DataType::Bool),
            2 => Ok(DataType::Int),
            3 => Ok(DataType::Float),
            4 => Ok(DataType::Text),
            5 => Ok(DataType::Bytes),
            6 => Ok(DataType::Vector),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("tipo de dato desconocido en catálogo: {other}"),
            )),
        }
    }

    pub fn matches(&self, val: &ValueData) -> bool {
        matches!(
            (self, val),
            (_, ValueData::Null)
                | (DataType::Bool, ValueData::Bool(_))
                | (DataType::Int, ValueData::Int(_))
                | (DataType::Float, ValueData::Float(_))
                | (DataType::Text, ValueData::Text(_))
                | (DataType::Bytes, ValueData::Bytes(_))
                | (DataType::Vector, ValueData::Vector(_))
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDef {
    pub name: String,
    pub data_type: DataType,
    pub primary_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSchema {
    pub table_id: u32,
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub pk_index: usize,
}

impl TableSchema {
    pub fn new(table_id: u32, name: String, columns: Vec<ColumnDef>) -> io::Result<Self> {
        if name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "el nombre de la tabla no puede estar vacío",
            ));
        }
        if columns.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "la tabla debe tener al menos una columna",
            ));
        }

        let pk_positions: Vec<usize> = columns
            .iter()
            .enumerate()
            .filter_map(|(idx, col)| if col.primary_key { Some(idx) } else { None })
            .collect();

        if pk_positions.len() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "la tabla debe definir exactamente una columna PRIMARY KEY",
            ));
        }

        let pk_index = pk_positions[0];
        let pk_type = columns[pk_index].data_type;
        if !matches!(pk_type, DataType::Int | DataType::Text) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "por ahora la PRIMARY KEY solo soporta tipos Int o Text",
            ));
        }

        Ok(Self {
            table_id,
            name,
            columns,
            pk_index,
        })
    }

    pub fn pk_column(&self) -> &ColumnDef {
        &self.columns[self.pk_index]
    }

    fn encode_schema(&self) -> io::Result<Value> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&self.table_id.to_be_bytes());
        encode_len_prefixed(self.name.as_bytes(), &mut buf)?;

        let col_count: u32 = self
            .columns
            .len()
            .try_into()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "demasiadas columnas"))?;
        buf.extend_from_slice(&col_count.to_be_bytes());

        for col in &self.columns {
            encode_len_prefixed(col.name.as_bytes(), &mut buf)?;
            buf.push(col.data_type.to_tag());
            buf.push(if col.primary_key { 1 } else { 0 });
        }

        Ok(buf)
    }

    fn decode_schema(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "esquema truncado",
            ));
        }

        let table_id = u32::from_be_bytes(bytes[0..4].try_into().unwrap());
        let mut offset = 4;

        let name_bytes = decode_len_prefixed(bytes, &mut offset)?;
        let name = String::from_utf8(name_bytes.to_vec())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        if offset + 4 > bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "esquema truncado al leer número de columnas",
            ));
        }
        let col_count = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;

        let mut columns = Vec::with_capacity(col_count);
        for _ in 0..col_count {
            let col_name_bytes = decode_len_prefixed(bytes, &mut offset)?;
            let col_name = String::from_utf8(col_name_bytes.to_vec())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

            if offset + 2 > bytes.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "esquema truncado al leer definición de columna",
                ));
            }
            let data_type = DataType::from_tag(bytes[offset])?;
            let primary_key = bytes[offset + 1] != 0;
            offset += 2;

            columns.push(ColumnDef {
                name: col_name,
                data_type,
                primary_key,
            });
        }

        TableSchema::new(table_id, name, columns)
    }
}

pub struct Catalog {
    tables: HashMap<String, TableSchema>,
    next_table_id: u32,
}

impl Catalog {
    pub fn load(engine: &LsmEngine) -> io::Result<Self> {
        let tables = HashMap::new();

        let next_table_id = match engine.get(&Self::meta_key(META_NEXT_TABLE_ID))? {
            Some(raw) => decode_u64_be(&raw)? as u32,
            None => 1,
        };

        // Reconstruye esquemas conocidos si ya existen en el motor
        // Nota: en este paso inicial cargamos tablas registradas vía `load_table` o `create_table`
        Ok(Self {
            tables,
            next_table_id: next_table_id.max(1),
        })
    }

    pub fn create_table(
        &mut self,
        engine: &mut LsmEngine,
        name: &str,
        columns: Vec<ColumnDef>,
    ) -> io::Result<TableSchema> {
        if self.tables.contains_key(name) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("la tabla '{name}' ya existe"),
            ));
        }

        let schema_key = Self::schema_key(name);
        if engine.get(&schema_key)?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("la tabla '{name}' ya existe en disco"),
            ));
        }

        let table_id = self.next_table_id;
        let schema = TableSchema::new(table_id, name.to_string(), columns)?;
        let encoded_schema = schema.encode_schema()?;

        engine.put(schema_key, encoded_schema)?;

        self.next_table_id += 1;
        engine.put(
            Self::meta_key(META_NEXT_TABLE_ID),
            encode_u64_be(self.next_table_id as u64).to_vec(),
        )?;

        self.tables.insert(name.to_string(), schema.clone());
        Ok(schema)
    }

    pub fn open_table(
        &mut self,
        engine: &LsmEngine,
        name: &str,
    ) -> io::Result<Option<TableSchema>> {
        if let Some(existing) = self.tables.get(name) {
            return Ok(Some(existing.clone()));
        }

        let schema_key = Self::schema_key(name);
        match engine.get(&schema_key)? {
            Some(bytes) => {
                let schema = TableSchema::decode_schema(&bytes)?;
                self.tables.insert(name.to_string(), schema.clone());
                Ok(Some(schema))
            }
            None => Ok(None),
        }
    }

    pub fn get_table(&self, name: &str) -> Option<&TableSchema> {
        self.tables.get(name)
    }

    pub fn insert_row(
        &self,
        engine: &mut LsmEngine,
        table_name: &str,
        row: &[ValueData],
    ) -> io::Result<()> {
        let schema = self.tables.get(table_name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("tabla '{table_name}' no encontrada"),
            )
        })?;

        if row.len() != schema.columns.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "se esperaban {} columnas para '{}', se recibieron {}",
                    schema.columns.len(),
                    table_name,
                    row.len()
                ),
            ));
        }

        for (col, val) in schema.columns.iter().zip(row.iter()) {
            if !col.data_type.matches(val) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "tipo incompatible en columna '{}' de '{}': se esperaba {:?}",
                        col.name, table_name, col.data_type
                    ),
                ));
            }
        }

        let pk_val = &row[schema.pk_index];
        if matches!(pk_val, ValueData::Null) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "la PRIMARY KEY no puede ser NULL",
            ));
        }

        let key = Self::encode_row_key(schema.table_id, pk_val)?;
        let encoded_row = Self::encode_row_values(row)?;
        engine.put(key, encoded_row)
    }

    pub fn get_row_by_pk(
        &self,
        engine: &LsmEngine,
        table_name: &str,
        pk: &ValueData,
    ) -> io::Result<Option<Vec<ValueData>>> {
        let schema = self.tables.get(table_name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("tabla '{table_name}' no encontrada"),
            )
        })?;

        let key = Self::encode_row_key(schema.table_id, pk)?;
        match engine.get(&key)? {
            Some(bytes) => {
                let values = Self::decode_row_values(&bytes, schema.columns.len())?;
                Ok(Some(values))
            }
            None => Ok(None),
        }
    }

    pub fn scan_rows(
        &self,
        engine: &LsmEngine,
        table_name: &str,
    ) -> io::Result<Vec<Vec<ValueData>>> {
        let schema = self.tables.get(table_name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("tabla '{table_name}' no encontrada"),
            )
        })?;

        let mut row_prefix = Vec::with_capacity(1 + 4);
        row_prefix.push(PREFIX_ROW);
        row_prefix.extend_from_slice(&schema.table_id.to_be_bytes());

        let pairs = engine.scan_prefix(&row_prefix)?;
        let mut rows = Vec::with_capacity(pairs.len());
        for (_key, raw_val) in pairs {
            rows.push(Self::decode_row_values(&raw_val, schema.columns.len())?);
        }
        Ok(rows)
    }

    pub fn delete_row_by_pk(
        &self,
        engine: &mut LsmEngine,
        table_name: &str,
        pk: &ValueData,
    ) -> io::Result<()> {
        let schema = self.tables.get(table_name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("tabla '{table_name}' no encontrada"),
            )
        })?;

        let key = Self::encode_row_key(schema.table_id, pk)?;
        engine.delete(key)
    }

    pub fn encode_row_key(table_id: u32, pk: &ValueData) -> io::Result<Key> {
        let mut key = Vec::new();
        key.push(PREFIX_ROW);
        key.extend_from_slice(&table_id.to_be_bytes());

        match pk {
            ValueData::Int(i) => {
                key.extend_from_slice(&encode_i64_sortable(*i));
            }
            ValueData::Text(s) => {
                encode_len_prefixed(s.as_bytes(), &mut key)?;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "tipo de clave primaria no soportado para clave ordenable",
                ));
            }
        }

        Ok(key)
    }

    pub fn decode_int_pk_from_row_key(key: &[u8]) -> io::Result<i64> {
        if key.len() != 1 + 4 + 8 || key[0] != PREFIX_ROW {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "clave de fila Int inválida",
            ));
        }
        decode_i64_sortable(&key[5..13])
    }

    fn encode_row_values(row: &[ValueData]) -> io::Result<Value> {
        let mut buf = Vec::new();
        let count: u32 = row.len().try_into().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "demasiados valores en fila")
        })?;
        buf.extend_from_slice(&count.to_be_bytes());

        for val in row {
            encode_value_data(val, &mut buf)?;
        }
        Ok(buf)
    }

    fn decode_row_values(bytes: &[u8], expected_cols: usize) -> io::Result<Vec<ValueData>> {
        if bytes.len() < 4 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "fila truncada"));
        }
        let count = u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize;
        if count != expected_cols {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "número de columnas en fila ({count}) no coincide con esquema ({expected_cols})"
                ),
            ));
        }

        let mut offset = 4;
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(decode_value_data(bytes, &mut offset)?);
        }
        Ok(values)
    }

    fn schema_key(table_name: &str) -> Key {
        let mut key = Vec::with_capacity(1 + table_name.len());
        key.push(PREFIX_SCHEMA);
        key.extend_from_slice(table_name.as_bytes());
        key
    }

    fn meta_key(name: &[u8]) -> Key {
        let mut key = Vec::with_capacity(1 + name.len());
        key.push(PREFIX_META);
        key.extend_from_slice(name);
        key
    }
}

// Re-exportación útil por si el llamador usa Entry directamente
pub type RowEntry = Entry;
