use super::{Error, Result, number, text};
use serde_json::Value;

// LSP positions count UTF-16 code units. Keep byte offsets in the original
// text so a range spanning CRLF removes both bytes.
pub fn offset(source: &str, pos: &Value) -> Result<usize> {
    let line = number(pos, "line")?;
    let mut units = number(pos, "character")?;
    let mut start = 0;
    for _ in 0..line {
        let next = source[start..]
            .find(['\r', '\n'])
            .ok_or_else(|| Error::params("line outside document"))?;
        start += next;
        start += if source[start..].starts_with("\r\n") {
            2
        } else {
            1
        };
    }
    for ch in source[start..].chars() {
        if units == 0 || matches!(ch, '\n' | '\r') {
            break;
        }
        units = units
            .checked_sub(ch.len_utf16() as u64)
            .ok_or_else(|| Error::params("position splits a surrogate pair"))?;
        start += ch.len_utf8();
    }
    // LSP clamps positions beyond the last character to the end of the line.
    Ok(start)
}

pub fn apply(source: &str, changes: &Value) -> Result<String> {
    let items = changes
        .as_array()
        .filter(|c| !c.is_empty())
        .ok_or_else(|| Error::params("expected nonempty changes array"))?;
    let mut result = source.to_string();
    for change in items {
        let replacement = text(change, "text")?;
        if let Some(range) = change.get("range") {
            let start = offset(&result, &range["start"])?;
            let end = offset(&result, &range["end"])?;
            if end < start {
                return Err(Error::params("reversed range"));
            }
            result.replace_range(start..end, replacement);
        } else {
            result = replacement.into();
        }
        if result.len() > super::MAX_FRAME {
            return Err(Error::params("document too large"));
        }
    }
    Ok(result)
}
