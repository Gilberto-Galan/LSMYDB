use std::io;

#[derive(Debug, Clone, PartialEq)]
pub enum ValueData {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Vector(Vec<f32>),
}

/// Codifica un `i64` en 8 bytes big-endian preservando el orden numérico
/// en comparaciones lexicográficas de bytes (negativos antes que positivos).
pub fn encode_i64_sortable(value: i64) -> [u8; 8] {
    let sortable = (value as u64) ^ (1u64 << 63);
    sortable.to_be_bytes()
}

/// Decodifica un `i64` codificado con `encode_i64_sortable`.
pub fn decode_i64_sortable(bytes: &[u8]) -> io::Result<i64> {
    if bytes.len() != 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("se esperaban 8 bytes para i64 ordenable, se recibieron {}", bytes.len()),
        ));
    }
    let arr: [u8; 8] = bytes.try_into().unwrap();
    let sortable = u64::from_be_bytes(arr);
    Ok((sortable ^ (1u64 << 63)) as i64)
}

/// Codifica un `u64` en 8 bytes big-endian (útil para IDs o contadores ordenables).
pub fn encode_u64_be(value: u64) -> [u8; 8] {
    value.to_be_bytes()
}

pub fn decode_u64_be(bytes: &[u8]) -> io::Result<u64> {
    if bytes.len() != 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("se esperaban 8 bytes para u64, se recibieron {}", bytes.len()),
        ));
    }
    let arr: [u8; 8] = bytes.try_into().unwrap();
    Ok(u64::from_be_bytes(arr))
}

/// Codifica una clave de texto o bytes con longitud `u32` big-endian.
pub fn encode_len_prefixed(data: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
    let len: u32 = data
        .len()
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "dato demasiado largo para prefijo u32"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
    Ok(())
}

pub fn decode_len_prefixed<'a>(buf: &'a [u8], offset: &mut usize) -> io::Result<&'a [u8]> {
    if *offset + 4 > buf.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "buffer truncado al leer longitud de campo",
        ));
    }
    let len = u32::from_be_bytes(buf[*offset..*offset + 4].try_into().unwrap()) as usize;
    *offset += 4;

    let end = offset
        .checked_add(len)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "desbordamiento de longitud"))?;
    if end > buf.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "buffer truncado al leer contenido de campo",
        ));
    }

    let slice = &buf[*offset..end];
    *offset = end;
    Ok(slice)
}

/// Serializa un `ValueData` con un byte de tipo (`tag`) explícito.
pub fn encode_value_data(val: &ValueData, out: &mut Vec<u8>) -> io::Result<()> {
    match val {
        ValueData::Null => {
            out.push(0);
        }
        ValueData::Bool(b) => {
            out.push(1);
            out.push(if *b { 1 } else { 0 });
        }
        ValueData::Int(i) => {
            out.push(2);
            out.extend_from_slice(&encode_i64_sortable(*i));
        }
        ValueData::Float(f) => {
            out.push(3);
            out.extend_from_slice(&f.to_le_bytes());
        }
        ValueData::Text(s) => {
            out.push(4);
            encode_len_prefixed(s.as_bytes(), out)?;
        }
        ValueData::Bytes(b) => {
            out.push(5);
            encode_len_prefixed(b, out)?;
        }
        ValueData::Vector(v) => {
            out.push(6);
            let dim: u32 = v.len().try_into().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "vector demasiado grande")
            })?;
            out.extend_from_slice(&dim.to_le_bytes());
            for item in v {
                out.extend_from_slice(&item.to_le_bytes());
            }
        }
    }
    Ok(())
}

/// Decodifica un `ValueData` desde `buf` avanzando `offset`.
pub fn decode_value_data(buf: &[u8], offset: &mut usize) -> io::Result<ValueData> {
    if *offset >= buf.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "buffer vacío al leer tipo de ValueData",
        ));
    }

    let tag = buf[*offset];
    *offset += 1;

    match tag {
        0 => Ok(ValueData::Null),
        1 => {
            if *offset >= buf.len() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "buffer truncado al leer Bool",
                ));
            }
            let b = buf[*offset] != 0;
            *offset += 1;
            Ok(ValueData::Bool(b))
        }
        2 => {
            if *offset + 8 > buf.len() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "buffer truncado al leer Int",
                ));
            }
            let val = decode_i64_sortable(&buf[*offset..*offset + 8])?;
            *offset += 8;
            Ok(ValueData::Int(val))
        }
        3 => {
            if *offset + 8 > buf.len() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "buffer truncado al leer Float",
                ));
            }
            let val = f64::from_le_bytes(buf[*offset..*offset + 8].try_into().unwrap());
            *offset += 8;
            Ok(ValueData::Float(val))
        }
        4 => {
            let raw = decode_len_prefixed(buf, offset)?;
            let text = String::from_utf8(raw.to_vec())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            Ok(ValueData::Text(text))
        }
        5 => {
            let raw = decode_len_prefixed(buf, offset)?;
            Ok(ValueData::Bytes(raw.to_vec()))
        }
        6 => {
            if *offset + 4 > buf.len() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "buffer truncado al leer dimensión de Vector",
                ));
            }
            let dim = u32::from_le_bytes(buf[*offset..*offset + 4].try_into().unwrap()) as usize;
            *offset += 4;

            let byte_len = dim
                .checked_mul(4)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "dimensión de vector inválida"))?;
            let end = offset
                .checked_add(byte_len)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "desbordamiento al leer Vector"))?;

            if end > buf.len() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "buffer truncado al leer elementos de Vector",
                ));
            }

            let mut vec = Vec::with_capacity(dim);
            for chunk in buf[*offset..end].chunks_exact(4) {
                vec.push(f32::from_le_bytes(chunk.try_into().unwrap()));
            }
            *offset = end;
            Ok(ValueData::Vector(vec))
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("tag de ValueData desconocido: {other}"),
        )),
    }
}