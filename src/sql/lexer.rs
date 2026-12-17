use std::io;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Ident(String),
    IntLit(i64),
    FloatLit(f64),
    StringLit(String),
    BoolLit(bool),
    NullLit,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Semicolon,
    Star,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    Eof,
}

pub fn tokenize(input: &str) -> io::Result<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = input.char_indices().peekable();

    while let Some(&(idx, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }

        match ch {
            '[' => {
                chars.next();
                tokens.push(Token::LBracket);
            }
            ']' => {
                chars.next();
                tokens.push(Token::RBracket);
            }
            '(' => {
                chars.next();
                tokens.push(Token::LParen);
            }
            ')' => {
                chars.next();
                tokens.push(Token::RParen);
            }
            ',' => {
                chars.next();
                tokens.push(Token::Comma);
            }
            ';' => {
                chars.next();
                tokens.push(Token::Semicolon);
            }
            '*' => {
                chars.next();
                tokens.push(Token::Star);
            }
            '=' => {
                chars.next();
                tokens.push(Token::Eq);
            }
            '<' => {
                chars.next();
                if matches!(chars.peek(), Some(&(_, '='))) {
                    chars.next();
                    tokens.push(Token::Lte);
                } else {
                    tokens.push(Token::Lt);
                }
            }
            '>' => {
                chars.next();
                if matches!(chars.peek(), Some(&(_, '='))) {
                    chars.next();
                    tokens.push(Token::Gte);
                } else {
                    tokens.push(Token::Gt);
                }
            }
            '!' => {
                chars.next();
                if matches!(chars.peek(), Some(&(_, '='))) {
                    chars.next();
                    tokens.push(Token::Neq);
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("operador inválido '!' en posición {idx}"),
                    ));
                }
            }
            '\'' => {
                chars.next(); // consume opening '\''
                let mut s = String::new();
                let mut closed = false;

                while let Some((_, c)) = chars.next() {
                    if c == '\'' {
                        if matches!(chars.peek(), Some(&(_, '\''))) {
                            chars.next();
                            s.push('\'');
                        } else {
                            closed = true;
                            break;
                        }
                    } else if c == '\\' {
                        if let Some((_, esc)) = chars.next() {
                            match esc {
                                'n' => s.push('\n'),
                                't' => s.push('\t'),
                                '\\' => s.push('\\'),
                                '\'' => s.push('\''),
                                other => s.push(other),
                            }
                        } else {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "secuencia de escape incompleta en cadena",
                            ));
                        }
                    } else {
                        s.push(c);
                    }
                }

                if !closed {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "cadena de texto sin cerrar",
                    ));
                }
                tokens.push(Token::StringLit(s));
            }
            c if c.is_ascii_digit()
                || (c == '-'
                    && chars
                        .clone()
                        .nth(1)
                        .map_or(false, |(_, n)| n.is_ascii_digit())) =>
            {
                let start = idx;
                let mut is_float = false;
                chars.next();

                while let Some(&(_, d)) = chars.peek() {
                    if d.is_ascii_digit() {
                        chars.next();
                    } else if d == '.' && !is_float {
                        let next_is_digit = chars
                            .clone()
                            .nth(1)
                            .map_or(false, |(_, n)| n.is_ascii_digit());
                        if next_is_digit {
                            is_float = true;
                            chars.next();
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                }

                let end = chars.peek().map_or(input.len(), |&(i, _)| i);
                let num_str = &input[start..end];
                if is_float {
                    let val = num_str.parse::<f64>().map_err(|e| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("flotante inválido '{num_str}': {e}"),
                        )
                    })?;
                    tokens.push(Token::FloatLit(val));
                } else {
                    let val = num_str.parse::<i64>().map_err(|e| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("entero inválido '{num_str}': {e}"),
                        )
                    })?;
                    tokens.push(Token::IntLit(val));
                }
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = idx;
                chars.next();
                while let Some(&(_, w)) = chars.peek() {
                    if w.is_ascii_alphanumeric() || w == '_' {
                        chars.next();
                    } else {
                        break;
                    }
                }
                let end = chars.peek().map_or(input.len(), |&(i, _)| i);
                let word = &input[start..end];
                match word.to_ascii_uppercase().as_str() {
                    "TRUE" => tokens.push(Token::BoolLit(true)),
                    "FALSE" => tokens.push(Token::BoolLit(false)),
                    "NULL" => tokens.push(Token::NullLit),
                    _ => tokens.push(Token::Ident(word.to_string())),
                }
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("carácter inesperado '{other}' en posición {idx}"),
                ));
            }
        }
    }

    tokens.push(Token::Eof);
    Ok(tokens)
}
