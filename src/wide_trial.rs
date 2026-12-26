//! Measurements for bn-ox7c5, never to merge.
use crate::composite::Program;
use std::collections::HashMap;
use std::fmt::{Debug, Write as _};

/// A compact form of values that only have `Debug`. Names of fields and
/// variants become a number of one or two bytes, numbers become varints, texts
/// go to a table. A real codec knows more, so this is an upper bound.
#[derive(Default)]
pub struct Compact {
    pub out: Vec<u8>,
    names: HashMap<String, u64>,
    texts: HashMap<String, u64>,
    pub table: Vec<u8>,
    scratch: String,
}

impl Compact {
    pub fn number(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.out.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.out.push(value as u8);
    }

    fn text(&mut self, text: &str) {
        let next = self.texts.len() as u64;
        let id = *self.texts.entry(text.to_owned()).or_insert_with(|| {
            self.table.push(text.len().min(255) as u8);
            self.table.extend(text.as_bytes());
            next
        });
        self.number(id);
    }

    /// `base` is the number of the step: operands are near it.
    pub fn debug(&mut self, value: &dyn Debug, base: u64) {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        write!(scratch, "{value:?}").unwrap();
        let bytes = scratch.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let start = at;
            match bytes[at] {
                b'"' => {
                    at += 1;
                    while bytes[at] != b'"' {
                        at += 1 + usize::from(bytes[at] == b'\\');
                    }
                    at += 1;
                    self.text(&scratch[start + 1..at - 1]);
                }
                b'0'..=b'9' => {
                    while at < bytes.len() && bytes[at].is_ascii_digit() {
                        at += 1;
                    }
                    let n: u64 = scratch[start..at].parse().unwrap_or(u64::MAX);
                    let near = base.wrapping_sub(n);
                    if near < base {
                        self.number(near << 1);
                    } else {
                        self.number(n.wrapping_shl(1) | 1);
                    }
                }
                b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                    while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                        at += 1;
                    }
                    // `name:` is a field, which a codec leaves out.
                    if bytes.get(at) != Some(&b':') {
                        let next = self.names.len() as u64;
                        let id = *self.names.entry(scratch[start..at].to_owned()).or_insert(next);
                        self.number(id);
                    }
                }
                b'[' => {
                    // The length of a list.
                    self.out.push(0);
                    at += 1;
                }
                _ => at += 1,
            }
        }
        self.scratch = scratch;
    }

    pub fn once(&mut self, value: &dyn Debug) {
        let mut inner = String::new();
        write!(inner, "{value:?}").unwrap();
        self.text(&inner);
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.out.extend(&self.table);
        self.out
    }
}

/// The plan of a scalar program in compact form, and its number of steps.
pub fn encode(program: &Program) -> Option<(Vec<u8>, usize)> {
    program.scalar_plan().map(|plan| plan.wide_encode())
}

/// Only what evaluates a scalar plan, not what makes one.
pub fn evaluate_scalars(program: &Program, raw: &str) -> Result<String, String> {
    let plan = program.scalar_plan().ok_or("scalar")?;
    plan.run_ordered(raw, false, None, false, true)
        .map(|(output, _)| output)
        .map_err(|e| e.message)
}

/// Every evaluator that `run` uses for programs without effects.
pub fn evaluate_all(program: &Program, raw: &str) -> Result<String, String> {
    if program.scalar_inputs() {
        return evaluate_scalars(program, raw);
    }
    let xs: Vec<i64> = raw.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    program.run_with_failure(&xs, false).map_err(|e| e.message)
}
