//! Values as bytes, for the state sent to others ([`crate::state`]): numbers of
//! any length, text, and TOML values, which every component that's sent can be
//! written as. Everything read may be nonsense: it's from the network.

use toml::Value;

/// Arrays and tables in each other, at most.
const DEEPEST: u32 = 32;

pub(crate) fn put_number(out: &mut Vec<u8>, mut n: u64) {
    // Seven bits a byte, the lowest first; the eighth: more follow.
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

pub(crate) fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_number(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// `value` after `out`. `Err`: a date, which nothing here has.
pub(crate) fn put_value(out: &mut Vec<u8>, value: &Value) -> Result<(), String> {
    match value {
        Value::Boolean(false) => out.push(0),
        Value::Boolean(true) => out.push(1),
        Value::Integer(n) => {
            out.push(2);
            // The sign in the lowest bit, so that small ones are short either way.
            put_number(out, ((n << 1) ^ (n >> 63)) as u64);
        }
        // Most were an `f32`: half as long, and the same number again.
        Value::Float(f) if f64::from(*f as f32).to_bits() == f.to_bits() => {
            out.push(3);
            out.extend((*f as f32).to_le_bytes());
        }
        Value::Float(f) => {
            out.push(4);
            out.extend(f.to_le_bytes());
        }
        Value::String(text) => {
            out.push(5);
            put_bytes(out, text.as_bytes());
        }
        Value::Array(list) => {
            out.push(6);
            put_number(out, list.len() as u64);
            list.iter().try_for_each(|v| put_value(out, v))?;
        }
        Value::Table(table) => {
            out.push(7);
            put_number(out, table.len() as u64);
            for (key, v) in table {
                put_bytes(out, key.as_bytes());
                put_value(out, v)?;
            }
        }
        Value::Datetime(_) => return Err("a date can't be sent".into()),
    }
    Ok(())
}

/// `value` as bytes, for [`from_bytes`] in a program of the same build: a component's or
/// a message's value, compactly. `Err`: it's of a kind TOML can't write.
pub fn to_bytes<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    put_value(&mut out, &Value::try_from(value).map_err(|e| e.to_string())?)?;
    Ok(out)
}

/// What [`to_bytes`] wrote. `None`: it isn't that. Safe for whatever the network brings.
pub fn from_bytes<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let mut reader = Reader(bytes);
    let value = reader.value().filter(|_| reader.is_empty())?;
    value.try_into().ok()
}

/// Reads what the `put` functions wrote, from the front. `None`: it isn't that.
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    pub fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    pub fn number(&mut self) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            n |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }

    /// How many things follow: each at least a byte, so no more than are left.
    pub fn count(&mut self) -> Option<usize> {
        usize::try_from(self.number()?).ok().filter(|&n| n <= self.0.len())
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let length = self.count()?;
        self.take(length)
    }

    pub fn text(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.bytes()?).ok()
    }

    pub fn value(&mut self) -> Option<Value> {
        self.value_in(DEEPEST)
    }

    fn value_in(&mut self, deeper: u32) -> Option<Value> {
        let deeper = deeper.checked_sub(1)?;
        Some(match self.byte()? {
            0 => Value::Boolean(false),
            1 => Value::Boolean(true),
            2 => {
                let n = self.number()?;
                Value::Integer((n >> 1) as i64 ^ -((n & 1) as i64))
            }
            3 => Value::Float(f64::from(f32::from_le_bytes(self.take(4)?.try_into().ok()?))),
            4 => Value::Float(f64::from_le_bytes(self.take(8)?.try_into().ok()?)),
            5 => Value::String(self.text()?.to_owned()),
            6 => {
                let count = self.count()?;
                Value::Array((0..count).map(|_| self.value_in(deeper)).collect::<Option<_>>()?)
            }
            7 => {
                let count = self.count()?;
                let entry = |r: &mut Self| Some((r.text()?.to_owned(), r.value_in(deeper)?));
                Value::Table((0..count).map(|_| entry(self)).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_comes_back_as_it_was() {
        let table: toml::Table = "a = [1, -1, 300, -9223372036854775808, 9223372036854775807]\nb = [0.1, inf, -0.0, 1e300]\nc = { d = 'é', e = [true, false], f = {} }"
            .parse()
            .unwrap();
        let value = Value::Table(table);
        let mut bytes = Vec::new();
        put_value(&mut bytes, &value).unwrap();
        let mut reader = Reader(&bytes);
        assert_eq!(reader.value(), Some(value));
        assert!(reader.is_empty());
        // Cut short anywhere, it's nothing, and nothing worse.
        assert!((0..bytes.len()).all(|end| Reader(&bytes[..end]).value().is_none()));
        // A count of more than there is, and arrays without end.
        assert_eq!(Reader(&[6, 0xff, 0xff, 0xff, 0xff, 0x0f, 0]).value(), None);
        assert_eq!(Reader(&[6, 1].repeat(100_000)).value(), None);
    }
}
