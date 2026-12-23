//! Host interface of the production word counter.
//!
//! UTF-8 across chunks, the order of errors and the three limits are the same
//! source file that the interpreter compiles and stock Rust embeds. This
//! module supplies only the names that file imports from its parent.
use super::{
    provider_wire::IoError,
    rows_v1::{Block, Cell, INT, STRING},
    utf8_v1::whitespace as word_whitespace,
};
use std::{borrow::Cow, collections::HashMap, hash::Hash, rc::Rc};

#[path = "../../src/composite/scalars/streams/words.rs"]
mod words;

/// Uses the interpreter's pinned ICU data, as `unicode_v1.rs` does.
fn lowercase_word(word: &str) -> Cow<'_, str> {
    use icu_casemap::CaseMapper;
    use icu_locale_core::LanguageIdentifier;
    CaseMapper::new().lowercase_to_string(word, &LanguageIdentifier::UNKNOWN)
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    String(Box<str>),
}

enum Scalar {
    Int(i64),
    Bool(bool),
    Map(Box<Table<Scalar>>),
    Result(Result<Box<Scalar>, Box<Scalar>>),
}

impl Scalar {
    fn ok(value: Self) -> Self {
        Self::Result(Ok(value.into()))
    }
}

/// Entries in first-seen order, as the interpreter's table has them.
struct Table<V> {
    positions: HashMap<Rc<Key>, usize>,
    entries: Vec<(Rc<Key>, V)>,
}

impl<V> Default for Table<V> {
    fn default() -> Self {
        Self {
            positions: HashMap::new(),
            entries: Vec::new(),
        }
    }
}

impl<V> Table<V> {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn get(&self, key: &Key) -> Option<&V> {
        self.positions.get(key).map(|&at| &self.entries[at].1)
    }

    fn get_or_insert(&mut self, key: Key, value: V) -> &mut V {
        let key = Rc::new(key);
        let at = *self.positions.entry(key.clone()).or_insert_with(|| {
            self.entries.push((key, value));
            self.entries.len() - 1
        });
        &mut self.entries[at].1
    }
}

/// The counts as a `Map String Int`, or the limit that a word exceeded.
pub(super) enum Counts {
    Table(Block),
    TooManyKeys,
    WordTooLong,
}

/// A counter with limits on bytes, the length of a word and the number of keys.
///
/// The provider is in every program with host effects, so it must not name
/// `start`: the counter and its case tables would be there too.
pub(super) trait Counting {
    fn push(&mut self, chunk: &[u8]) -> Result<(), IoError>;
    fn finish(self: Box<Self>) -> Result<Counts, IoError>;
}

pub(super) type Start = fn([usize; 3]) -> Box<dyn Counting>;

fn start([bytes, word, keys]: [usize; 3]) -> Box<dyn Counting> {
    Box::new(Counter(words::WordCounter::new(bytes, word, keys)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_counts_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { super::effects::counts(a, r, start as Start as usize as u64) }
}

struct Counter(words::WordCounter);

impl Counting for Counter {
    fn push(&mut self, chunk: &[u8]) -> Result<(), IoError> {
        self.0.push(chunk)
    }

    fn finish(self: Box<Self>) -> Result<Counts, IoError> {
        let table = match self.0.finish()? {
            Scalar::Result(Ok(counts)) => match *counts {
                Scalar::Map(table) => table,
                _ => unreachable!("word counts"),
            },
            Scalar::Result(Err(limit)) => {
                return Ok(match *limit {
                    Scalar::Bool(true) => Counts::WordTooLong,
                    _ => Counts::TooManyKeys,
                });
            }
            _ => unreachable!("word count result"),
        };
        let rows = table.entries.iter().map(|(key, count)| {
            let Key::String(word) = &**key;
            let Scalar::Int(count) = count else {
                unreachable!("word count")
            };
            [Cell::Text(word), Cell::Word(*count)]
        });
        // The interpreter's table also ends the process without memory.
        let layout = std::alloc::Layout::new::<Block>();
        Ok(Counts::Table(
            Block::table(STRING | INT << 2, table.len(), rows)
                .unwrap_or_else(|| std::alloc::handle_alloc_error(layout)),
        ))
    }
}
