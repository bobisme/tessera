//! Ordered scalar indexing into one captured UTF-8 string.
use super::super::{Evaluation, Exit, Plan, Scalar, sums, value_ops};

const STRIDE: usize = 32;

#[derive(Default)]
struct Cursor {
    // Byte position of the last returned scalar. Repeats decode just that scalar.
    last: usize,
    byte: usize,
    rewinds: usize,
    // Entry k is the byte position of scalar (k+1)*STRIDE.
    checkpoints: Vec<usize>,
}

impl Cursor {
    fn get(&mut self, s: &str, i: usize, use_table: bool) -> Option<char> {
        if i >= s.len() {
            return None;
        }
        if i < self.last {
            self.rewinds += 1;
            self.last = 0;
            self.byte = 0;
        }
        // Allow one restart for sparse reads. After that, extend the
        // directory only as far as requested, never from an unchecked index.
        if use_table && self.rewinds >= 2 && i - self.last >= STRIDE {
            let block = i / STRIDE;
            while self.checkpoints.len() < block {
                let from = self.checkpoints.last().copied().unwrap_or(0);
                let mut chars = s[from..].chars();
                chars.nth(STRIDE - 1)?;
                self.checkpoints.push(s.len() - chars.as_str().len());
            }
            self.last = block * STRIDE;
            self.byte = self.checkpoints[block - 1];
        }
        let mut chars = s[self.byte..].chars();
        let c = chars.nth(i - self.last)?;
        self.byte = s.len() - chars.as_str().len() - c.len_utf8();
        self.last = i;
        Some(c)
    }
}

impl Plan {
    pub(in crate::composite::scalars) fn gather(
        &self,
        map: usize,
        source: usize,
        site: usize,
        run: &Evaluation<'_, '_, '_>,
    ) -> Result<Scalar, Exit> {
        let Scalar::String(text) = &run.values[source] else {
            unreachable!("checked string")
        };
        let items = sums::linear_items(&run.values[self.steps[map].src]);
        // Don't scan a large input merely to classify a few early lookups.
        let ascii =
            items.len() >= 8 && text.len() <= items.len().saturating_mul(32) && text.is_ascii();
        let mut cursor = Cursor::default();
        let runes = items.iter().map(|value| {
            run.tasks.check_cancelled()?;
            let index = value_ops::offset(value).map_err(|e| self.steps[site].failure(e))?;
            let rune = if ascii {
                text.as_bytes().get(index).copied().map(char::from)
            } else {
                cursor.get(text, index, items.len() >= 8)
            };
            rune.ok_or_else(|| self.steps[site].failure(format!("index {index} is out of bounds")))
        });
        if self.data.direct_strings.contains(&(map + 1)) {
            let mut result = String::with_capacity(items.len());
            for rune in runes {
                result.push(rune?);
            }
            Ok(Scalar::String(result.into()))
        } else {
            let mut result = Vec::with_capacity(items.len());
            for rune in runes {
                result.push(Scalar::Rune(rune?));
            }
            Ok(Scalar::Seq(result.into()))
        }
    }
}

#[test]
fn checkpoints_are_lazy_and_bounded() {
    let s = "aλ文💡".repeat(1024);
    let mut cursor = Cursor::default();
    for (i, c) in s.chars().enumerate() {
        assert_eq!(cursor.get(&s, i, true), Some(c));
        assert_eq!(cursor.get(&s, i, true), Some(c));
    }
    assert!(cursor.checkpoints.is_empty());
    for i in [81, 67, 4095, 32, 64, 96, 0, 4096] {
        assert_eq!(cursor.get(&s, i, true), s.chars().nth(i));
    }
    assert_eq!(cursor.checkpoints.len(), 4096 / STRIDE);
}
