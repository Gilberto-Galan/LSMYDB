use std::io;

use crate::catalog::DataType;
use crate::sql::ast::{
    ColumnSpec, CompOp, Condition, Literal, SelectColumns, Statement, VectorOrderBy,
    VectorOrderMetric,
};
use crate::sql::lexer::{tokenize, Token};

pub fn parse_sql(sql: &str) -> io::Result<Statement> {
    let tokens = tokenize(sql)?;
    let mut parser = Parser::new(tokens);
    let stmt = parser.parse_statement()?;
    if matches!(parser.peek(), Token::Semicolon) {
        parser.next();
    }
    if !matches!(parser.peek(), Token::Eof) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "tokens inesperados al final de la consulta: {:?}",
                parser.peek()
            ),
        ));
    }
    Ok(stmt)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn next(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn expect_keyword(&mut self, kw: &str) -> io::Result<()> {
        match self.next() {
            Token::Ident(s) if s.eq_ignore_ascii_case(kw) => Ok(()),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("se esperaba palabra clave '{kw}', se encontró {other:?}"),
            )),
        }
    }

    fn eat_keyword(&mut self, kw: &str) -> bool {
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(kw)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_ident(&mut self) -> io::Result<String> {
        match self.next() {
            Token::Ident(name) => Ok(name),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("se esperaba identificador, se encontró {other:?}"),
            )),
        }
    }

    fn expect_token(&mut self, expected: Token, label: &str) -> io::Result<()> {
        let got = self.next();
        if got == expected {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("se esperaba {label}, se encontró {got:?}"),
            ))
        }
    }

    fn parse_statement(&mut self) -> io::Result<Statement> {
        match self.peek().clone() {
            Token::Ident(kw) if kw.eq_ignore_ascii_case("CREATE") => {
                self.next();
                if self.eat_keyword("DATABASE") {
                    let name = self.expect_ident()?;
                    Ok(Statement::CreateDatabase { name })
                } else if self.eat_keyword("TABLE") {
                    self.parse_create_table()
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "se esperaba DATABASE o TABLE después de CREATE",
                    ))
                }
            }
            Token::Ident(kw) if kw.eq_ignore_ascii_case("USE") => {
                self.next();
                let name = self.expect_ident()?;
                Ok(Statement::UseDatabase { name })
            }
            Token::Ident(kw) if kw.eq_ignore_ascii_case("SHOW") => {
                self.next();
                self.expect_keyword("DATABASES")?;
                Ok(Statement::ShowDatabases)
            }
            Token::Ident(kw) if kw.eq_ignore_ascii_case("INSERT") => {
                self.next();
                self.parse_insert()
            }
            Token::Ident(kw) if kw.eq_ignore_ascii_case("SELECT") => {
                self.next();
                self.parse_select()
            }
            Token::Ident(kw) if kw.eq_ignore_ascii_case("DELETE") => {
                self.next();
                self.parse_delete()
            }
            Token::Ident(kw) if kw.eq_ignore_ascii_case("DROP") => {
                self.next();
                self.expect_keyword("DATABASE")?;
                let name = self.expect_ident()?;
                Ok(Statement::DropDatabase { name })
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("sentencia SQL no soportada o inválida: {other:?}"),
            )),
        }
    }

    fn parse_create_table(&mut self) -> io::Result<Statement> {
        let name = self.expect_ident()?;
        self.expect_token(Token::LParen, "'('")?;

        let mut columns = Vec::new();
        loop {
            let col_name = self.expect_ident()?;
            let type_ident = self.expect_ident()?;
            let data_type = match type_ident.to_ascii_uppercase().as_str() {
                "INT" | "INTEGER" | "BIGINT" => DataType::Int,
                "FLOAT" | "DOUBLE" => DataType::Float,
                "TEXT" | "VARCHAR" | "STRING" => DataType::Text,
                "BOOL" | "BOOLEAN" => DataType::Bool,
                "BYTES" | "BLOB" => DataType::Bytes,
                "VECTOR" => DataType::Vector,
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("tipo de columna desconocido '{other}'"),
                    ));
                }
            };

            let mut primary_key = false;
            if self.eat_keyword("PRIMARY") {
                self.expect_keyword("KEY")?;
                primary_key = true;
            }

            columns.push(ColumnSpec {
                name: col_name,
                data_type,
                primary_key,
            });

            match self.peek() {
                Token::Comma => {
                    self.next();
                }
                Token::RParen => {
                    self.next();
                    break;
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "se esperaba ',' o ')' en definición de tabla, se encontró {other:?}"
                        ),
                    ));
                }
            }
        }

        if columns.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "CREATE TABLE requiere al menos una columna",
            ));
        }

        Ok(Statement::CreateTable { name, columns })
    }

    fn parse_insert(&mut self) -> io::Result<Statement> {
        self.expect_keyword("INTO")?;
        let table = self.expect_ident()?;
        self.expect_keyword("VALUES")?;
        self.expect_token(Token::LParen, "'('")?;

        let mut values = Vec::new();
        loop {
            values.push(self.parse_literal()?);
            match self.peek() {
                Token::Comma => {
                    self.next();
                }
                Token::RParen => {
                    self.next();
                    break;
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("se esperaba ',' o ')' en VALUES, se encontró {other:?}"),
                    ));
                }
            }
        }

        Ok(Statement::Insert { table, values })
    }

    fn parse_select(&mut self) -> io::Result<Statement> {
        let columns = if matches!(self.peek(), Token::Star) {
            self.next();
            SelectColumns::All
        } else {
            let mut cols = Vec::new();
            loop {
                cols.push(self.expect_ident()?);
                if matches!(self.peek(), Token::Comma) {
                    self.next();
                } else {
                    break;
                }
            }
            SelectColumns::Named(cols)
        };

        self.expect_keyword("FROM")?;
        let table = self.expect_ident()?;

        let filter = if self.eat_keyword("WHERE") {
            Some(self.parse_condition()?)
        } else {
            None
        };

        let vector_order = if self.eat_keyword("ORDER") {
            self.expect_keyword("BY")?;
            Some(self.parse_vector_order_by()?)
        } else {
            None
        };

        let limit = if self.eat_keyword("LIMIT") {
            match self.next() {
                Token::IntLit(n) if n >= 0 => Some(n as usize),
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("LIMIT requiere un entero no negativo, se encontró {other:?}"),
                    ));
                }
            }
        } else {
            None
        };

        Ok(Statement::Select {
            columns,
            table,
            filter,
            vector_order,
            limit,
        })
    }

    fn parse_vector_order_by(&mut self) -> io::Result<VectorOrderBy> {
        let metric_ident = self.expect_ident()?;
        let metric = match metric_ident.to_ascii_uppercase().as_str() {
            "COSINE" => VectorOrderMetric::Cosine,
            "L2" => VectorOrderMetric::L2,
            "DOT" | "DOT_PRODUCT" => VectorOrderMetric::Dot,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("métrica vectorial no soportada '{other}' (usa COSINE, L2 o DOT)"),
                ));
            }
        };

        self.expect_token(Token::LParen, "'('")?;
        let column = self.expect_ident()?;
        self.expect_token(Token::Comma, "','")?;

        let query_vector = match self.next() {
            Token::LBracket => match self.parse_vector_literal()? {
                Literal::Vector(v) => v,
                _ => unreachable!(),
            },
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "se esperaba vector '[...]' en función de similitud, se encontró {other:?}"
                    ),
                ));
            }
        };

        self.expect_token(Token::RParen, "')'")?;

        Ok(VectorOrderBy {
            column,
            metric,
            query_vector,
        })
    }

    fn parse_delete(&mut self) -> io::Result<Statement> {
        self.expect_keyword("FROM")?;
        let table = self.expect_ident()?;
        let filter = if self.eat_keyword("WHERE") {
            Some(self.parse_condition()?)
        } else {
            None
        };
        Ok(Statement::Delete { table, filter })
    }

    fn parse_condition(&mut self) -> io::Result<Condition> {
        let column = self.expect_ident()?;
        let op = match self.next() {
            Token::Eq => CompOp::Eq,
            Token::Neq => CompOp::Neq,
            Token::Lt => CompOp::Lt,
            Token::Lte => CompOp::Lte,
            Token::Gt => CompOp::Gt,
            Token::Gte => CompOp::Gte,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("se esperaba operador de comparación en WHERE, se encontró {other:?}"),
                ));
            }
        };
        let value = self.parse_literal()?;
        Ok(Condition { column, op, value })
    }

    fn parse_literal(&mut self) -> io::Result<Literal> {
        match self.next() {
            Token::NullLit => Ok(Literal::Null),
            Token::BoolLit(b) => Ok(Literal::Bool(b)),
            Token::IntLit(i) => Ok(Literal::Int(i)),
            Token::FloatLit(f) => Ok(Literal::Float(f)),
            Token::StringLit(s) => Ok(Literal::Text(s)),
            Token::LBracket => self.parse_vector_literal(),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("se esperaba valor literal, se encontró {other:?}"),
            )),
        }
    }

    fn parse_vector_literal(&mut self) -> io::Result<Literal> {
        let mut items: Vec<f32> = Vec::new();

        if matches!(self.peek(), Token::RBracket) {
            self.next();
            return Ok(Literal::Vector(items));
        }

        loop {
            let num = match self.next() {
                Token::FloatLit(f) => f as f32,
                Token::IntLit(i) => i as f32,
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "se esperaba número (int o float) dentro de vector '[...]', se encontró {other:?}"
                        ),
                    ));
                }
            };
            items.push(num);

            match self.peek() {
                Token::Comma => {
                    self.next();
                }
                Token::RBracket => {
                    self.next();
                    break;
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "se esperaba ',' o ']' en literal vectorial, se encontró {other:?}"
                        ),
                    ));
                }
            }
        }

        Ok(Literal::Vector(items))
    }
}
