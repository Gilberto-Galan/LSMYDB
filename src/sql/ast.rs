use crate::catalog::DataType;
use crate::encoding::ValueData;

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Vector(Vec<f32>),
}

impl Literal {
    pub fn to_value_data(&self) -> ValueData {
        match self {
            Literal::Null => ValueData::Null,
            Literal::Bool(b) => ValueData::Bool(*b),
            Literal::Int(i) => ValueData::Int(*i),
            Literal::Float(f) => ValueData::Float(*f),
            Literal::Text(s) => ValueData::Text(s.clone()),
            Literal::Vector(v) => ValueData::Vector(v.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompOp {
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorOrderMetric {
    Cosine,
    L2,
    Dot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorOrderBy {
    pub column: String,
    pub metric: VectorOrderMetric,
    pub query_vector: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub column: String,
    pub op: CompOp,
    pub value: Literal,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SelectColumns {
    All,
    Named(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnSpec {
    pub name: String,
    pub data_type: DataType,
    pub primary_key: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    CreateDatabase {
        name: String,
    },
    UseDatabase {
        name: String,
    },
    ShowDatabases,
    CreateTable {
        name: String,
        columns: Vec<ColumnSpec>,
    },
    Insert {
        table: String,
        values: Vec<Literal>,
    },
    Select {
        columns: SelectColumns,
        table: String,
        filter: Option<Condition>,
        vector_order: Option<VectorOrderBy>,
        limit: Option<usize>,
    },
    Delete {
        table: String,
        filter: Option<Condition>,
    },
    DropDatabase {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueryResult {
    pub message: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<ValueData>>,
}

impl QueryResult {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            columns: Vec::new(),
            rows: Vec::new(),
        }
    }

    pub fn with_rows(
        message: impl Into<String>,
        columns: Vec<String>,
        rows: Vec<Vec<ValueData>>,
    ) -> Self {
        Self {
            message: message.into(),
            columns,
            rows,
        }
    }
}
