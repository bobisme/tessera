//! Words that name I/O failures. The high half is the place of the failure in
//! the invocation's list, which knows where it happened. The low half stands
//! for the error alone: one more than the place of the first failure with an
//! equal error. Programs compare errors without their places, so equality reads
//! the low half and nothing else. Generated code does it with
//! `(a - b) * VALUES == 0`, and the rows helpers with a cast.
//!
//! The low half of a failure is never zero, so zero, the padding of a lane that
//! is not selected, differs from each of them. The words and the list live
//! until the invocation ends.
use std::{collections::HashMap, hash::Hash};

/// One more than the largest low half.
pub(crate) const VALUES: u64 = 1 << 32;

/// The most failures in a list: each half has a value for every one of them.
pub(crate) const LIMIT: u64 = VALUES - 1;

pub(crate) struct Words<E> {
    first: HashMap<E, u64>,
    next: u64,
    limit: u64,
}

impl<E: Eq + Hash> Words<E> {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            first: HashMap::new(),
            next: 0,
            limit: limit.min(LIMIT),
        }
    }

    /// The word of the next failure in the list, or `None` if the list is full.
    pub(crate) fn add(&mut self, error: E) -> Option<u64> {
        let place = self.next;
        if place == self.limit {
            return None;
        }
        self.next += 1;
        let first = *self.first.entry(error).or_insert(place);
        Some(place * VALUES + first + 1)
    }
}

/// The place of the failure that a word names, or `None` for padding.
pub(crate) fn place(word: u64) -> Option<usize> {
    (word % VALUES != 0).then_some((word / VALUES) as usize)
}

/// Why a program with too many failures stops.
pub(crate) fn full(limit: u64) -> String {
    format!("a run keeps at most {limit} I/O failures")
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, VALUES, Words, place};

    /// The equality that generated code emits.
    fn equal(a: u64, b: u64) -> bool {
        a.wrapping_sub(b).wrapping_mul(VALUES) == 0
    }

    #[test]
    fn words_keep_the_place_and_compare_the_error() {
        let mut words = Words::new(LIMIT);
        let errors = ["denied", "absent", "denied", "full", "absent"];
        let made = errors.map(|error| words.add(error).unwrap());
        for (i, &a) in made.iter().enumerate() {
            assert_eq!(place(a), Some(i));
            for (j, &b) in made.iter().enumerate() {
                assert_eq!(equal(a, b), errors[i] == errors[j]);
                assert_eq!(a as u32 == b as u32, errors[i] == errors[j]);
            }
            // The lane of an alternative that is not selected.
            assert!(!equal(a, 0) && !equal(0, a) && a as u32 != 0);
        }
        assert_eq!(place(0), None);
    }

    #[test]
    fn a_full_list_has_no_more_words() {
        let mut words = Words::new(2);
        assert_eq!(words.add(7), Some(1));
        assert_eq!(words.add(7), Some(VALUES + 1));
        assert_eq!([words.add(7), words.add(8)], [None, None]);

        // The last word that fits, whatever limit is asked for.
        let mut words = Words::new(u64::MAX);
        words.next = LIMIT - 1;
        assert_eq!(words.add(7), Some(u64::MAX - VALUES));
        assert_eq!(place(u64::MAX - VALUES), Some(LIMIT as usize - 1));
        assert_eq!(words.add(8), None);
    }
}
