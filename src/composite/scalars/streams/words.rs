use super::super::{
    Scalar,
    table_storage::{Key, Table},
};
use crate::modules::IoError;
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_properties::{CodePointSetData, props::WhiteSpace};

enum LimitError {
    WordTooLong,
    TooManyKeys,
}

/// Root-locale lowercasing's contextual sigma rule cannot cross whitespace:
/// each delimiter is neither cased nor case-ignorable. The default mapping
/// never deletes a scalar, so a word beyond the limit cannot shrink to fit.
pub(super) struct WordCounter {
    byte_limit: usize,
    word_limit: usize,
    key_limit: usize,
    offset: usize,
    carry: [u8; 4],
    carry_len: usize,
    word: String,
    word_len: usize,
    counts: Table<Scalar>,
    limit_error: Option<LimitError>,
}

impl WordCounter {
    pub(super) fn new(byte_limit: usize, word_limit: usize, key_limit: usize) -> Self {
        Self {
            byte_limit,
            word_limit,
            key_limit,
            offset: 0,
            carry: [0; 4],
            carry_len: 0,
            word: String::new(),
            word_len: 0,
            counts: Table::default(),
            limit_error: None,
        }
    }

    pub(super) fn push(&mut self, mut bytes: &[u8]) -> Result<(), IoError> {
        // EOF is a separate stream outcome. Every item must spend byte budget,
        // including items from user-defined unfold and map callbacks.
        if bytes.is_empty() {
            return Err(IoError::NoProgress);
        }
        let remaining = self.byte_limit - self.offset;
        let overflow = bytes.len() > remaining;
        bytes = &bytes[..bytes.len().min(remaining)];
        let start = self.offset;
        self.offset += bytes.len();
        if self.carry_len != 0 {
            let scalar_start = start - self.carry_len;
            while let Some((&byte, rest)) = bytes.split_first() {
                bytes = rest;
                self.carry[self.carry_len] = byte;
                self.carry_len += 1;
                match std::str::from_utf8(&self.carry[..self.carry_len]) {
                    Ok(text) => {
                        let ch = text.chars().next().expect("carried UTF-8 scalar");
                        self.carry_len = 0;
                        self.push_char(ch);
                        break;
                    }
                    Err(error) if error.error_len().is_none() => {}
                    Err(_) => return Err(IoError::InvalidUtf8(scalar_start)),
                }
            }
        }
        let chunk_start = self.offset - bytes.len();
        match std::str::from_utf8(bytes) {
            Ok(text) => text.chars().for_each(|ch| self.push_char(ch)),
            Err(error) => {
                let (valid, trailing) = bytes.split_at(error.valid_up_to());
                if error.error_len().is_some() {
                    return Err(IoError::InvalidUtf8(chunk_start + valid.len()));
                }
                self.carry[..trailing.len()].copy_from_slice(trailing);
                self.carry_len = trailing.len();
                std::str::from_utf8(valid)
                    .expect("validated UTF-8 prefix")
                    .chars()
                    .for_each(|ch| self.push_char(ch));
            }
        }
        if overflow {
            return Err(IoError::LimitExceeded);
        }
        Ok(())
    }

    fn push_char(&mut self, ch: char) {
        // Keep checking bytes after a semantic limit failure: strict UTF-8
        // and input size take precedence, as in the whole-file pipeline.
        if self.limit_error.is_some() {
            return;
        }
        if CodePointSetData::new::<WhiteSpace>().contains(ch) {
            self.finish_word();
        } else if self.word_len == self.word_limit {
            self.limit_error = Some(LimitError::WordTooLong);
        } else {
            self.word_len += 1;
            self.word.push(ch);
        }
    }

    fn finish_word(&mut self) {
        if self.word_len == 0 || self.limit_error.is_some() {
            return;
        }
        let lower = CaseMapper::new().lowercase_to_string(&self.word, &LanguageIdentifier::UNKNOWN);
        if lower.chars().count() > self.word_limit {
            self.limit_error = Some(LimitError::WordTooLong);
            return;
        }
        let key = Key::String(lower.as_ref().into());
        if self.counts.len() == self.key_limit && self.counts.get(&key).is_none() {
            self.limit_error = Some(LimitError::TooManyKeys);
            return;
        }
        let Scalar::Int(count) = self.counts.get_or_insert(key, Scalar::Int(0)) else {
            unreachable!("word frequency count")
        };
        // The byte limit is supplied as a Tessera Int. Each token costs at
        // least one source byte, so a frequency cannot exceed i64::MAX.
        *count += 1;
        self.word.clear();
        self.word_len = 0;
    }

    pub(super) fn finish(mut self) -> Result<Scalar, IoError> {
        if self.carry_len != 0 {
            return Err(IoError::InvalidUtf8(self.offset - self.carry_len));
        }
        self.finish_word();
        Ok(match self.limit_error {
            Some(error) => {
                let word_too_long = matches!(error, LimitError::WordTooLong);
                Scalar::Result(Err(Scalar::Bool(word_too_long).into()))
            }
            None => Scalar::ok(Scalar::Map(self.counts.into())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icu_properties::props::{CaseIgnorable, Cased};

    #[test]
    fn whitespace_terminates_root_lowercase_context() {
        let whitespace = CodePointSetData::new::<WhiteSpace>();
        let cased = CodePointSetData::new::<Cased>();
        let ignorable = CodePointSetData::new::<CaseIgnorable>();
        for ch in whitespace
            .iter_ranges()
            .flatten()
            .filter_map(char::from_u32)
        {
            assert!(!cased.contains(ch) && !ignorable.contains(ch), "{ch:?}");
        }
    }

    #[test]
    fn overlong_carry_stops_growing_but_still_validates_utf8() {
        let mut counter = WordCounter::new(20_000, 2, 1);
        for _ in 0..10_000 {
            counter.push(b"x").unwrap();
        }
        assert_eq!(counter.word, "xx");
        assert_eq!(counter.counts.len(), 0);
        counter.push(b"\xf0").unwrap();
        counter.push(b"\x90").unwrap();
        assert_eq!(counter.push(b"x"), Err(IoError::InvalidUtf8(10_000)));
    }

    #[test]
    fn empty_items_cannot_evade_the_pull_bound() {
        let mut counter = WordCounter::new(1, 1, 1);
        assert_eq!(counter.push(b""), Err(IoError::NoProgress));
        counter.push(b"x").unwrap();
        assert_eq!(counter.push(b""), Err(IoError::NoProgress));
    }

    #[test]
    fn source_byte_limit_accepts_exact_eof_and_probes_overflow() {
        let mut exact = WordCounter::new(2, 3, 3);
        exact.push(b"\xce").unwrap();
        exact.push(b"\xbb").unwrap();
        assert!(exact.finish().is_ok());

        let mut over = WordCounter::new(2, 3, 3);
        over.push(b"\xce").unwrap();
        assert_eq!(over.push(b"\xbbx"), Err(IoError::LimitExceeded));

        let mut partial = WordCounter::new(1, 3, 3);
        partial.push(b"\xce").unwrap();
        assert!(matches!(partial.finish(), Err(IoError::InvalidUtf8(0))));
    }
}
