//! Random keys as one owner of bytes: the generator's version, the seed, and
//! each label as a tag with an Int, or with the length and bytes of a text.
//! A key has one encoding, so equal bytes are equal keys.
use serde_json::Value;
use std::fmt::Write;

/// The version byte and the name of the only generator.
const PHILOX: (u8, &str) = (1, "philox4x32-10/1");
const INT: u8 = 0;
const TEXT: u8 = 1;

/// Read what `run` reads with serde, which also takes the fields as an array
/// and the generator as `{"philox4x32-10/1": null}`. A test compares the two.
///
/// It is inlined for its place in the launcher, which every program with
/// collections has. As a function it would add 600 bytes to each of them.
#[inline(always)]
pub fn read(value: &Value) -> Option<Vec<u8>> {
    let [generator, seed, path] = match value {
        Value::Object(fields) if fields.len() == 3 => [
            fields.get("generator"),
            fields.get("seed"),
            fields.get("path"),
        ],
        Value::Array(items) if items.len() == 3 => [items.first(), items.get(1), items.get(2)],
        _ => return None,
    };
    match generator? {
        Value::String(name) if name == PHILOX.1 => {}
        Value::Object(only) if only.len() == 1 && only.get(PHILOX.1)?.is_null() => {}
        _ => return None,
    }
    let mut key = vec![PHILOX.0];
    key.extend(seed?.as_u64()?.to_le_bytes());
    for label in path?.as_array()? {
        match label.as_object()?.iter().collect::<Vec<_>>()[..] {
            [(tag, value)] if tag == "int" => push_int(&mut key, value.as_i64()?),
            [(tag, value)] if tag == "text" => push_text(&mut key, value.as_str()?.as_bytes()),
            _ => return None,
        }
    }
    Some(key)
}

/// The bytes of a label, without those of its text.
pub const LABEL: usize = 9;

pub fn int(label: i64) -> [u8; LABEL] {
    let [a, b, c, d, e, f, g, h] = label.to_le_bytes();
    [INT, a, b, c, d, e, f, g, h]
}

pub fn push_int(key: &mut Vec<u8>, label: i64) {
    key.extend(int(label));
}

pub fn push_text(key: &mut Vec<u8>, label: &[u8]) {
    key.push(TEXT);
    key.extend((label.len() as u64).to_le_bytes());
    key.extend(label);
}

pub enum Label<'a> {
    Int(i64),
    Text(&'a str),
}

/// The seed and the labels. `None` for bytes that are no key.
pub fn parts(key: &[u8]) -> Option<(u64, Vec<Label<'_>>)> {
    fn word(bytes: &mut &[u8]) -> Option<u64> {
        let (word, rest) = bytes.split_first_chunk()?;
        *bytes = rest;
        Some(u64::from_le_bytes(*word))
    }
    let (_, mut rest) = key
        .split_first()
        .filter(|(version, _)| **version == PHILOX.0)?;
    let seed = word(&mut rest)?;
    let mut labels = Vec::new();
    while let Some((&tag, after)) = rest.split_first() {
        rest = after;
        let value = word(&mut rest)?;
        labels.push(match tag {
            INT => Label::Int(value as i64),
            TEXT => {
                let (text, after) = rest.split_at_checked(value.try_into().ok()?)?;
                rest = after;
                Label::Text(std::str::from_utf8(text).ok()?)
            }
            _ => return None,
        });
    }
    Some((seed, labels))
}

/// The JSON that `run` prints.
pub fn print(key: &[u8]) -> Option<String> {
    let (seed, labels) = parts(key)?;
    let mut out = format!(r#"{{"generator":"{}","seed":{seed},"path":["#, PHILOX.1);
    for (at, label) in labels.iter().enumerate() {
        let comma = if at > 0 { "," } else { "" };
        match label {
            Label::Int(label) => write!(out, r#"{comma}{{"int":{label}}}"#).ok()?,
            Label::Text(label) => {
                write!(out, r#"{comma}{{"text":{}}}"#, Value::from(*label)).ok()?;
            }
        }
    }
    out.push_str("]}");
    Some(out)
}

/// The key with this seed and no labels.
#[allow(dead_code)] // A test compiles this file alone.
pub fn seeded(seed: u64) -> [u8; 9] {
    let [a, b, c, d, e, f, g, h] = seed.to_le_bytes();
    [PHILOX.0, a, b, c, d, e, f, g, h]
}
