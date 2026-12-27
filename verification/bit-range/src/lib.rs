//! Proves the range that the native compiler gives to the result of `bitAnd`
//! (bn-2xq48), for all words and all ranges. It reads the source of the compiler
//! itself. After a change there, run `cargo kani` in this directory; it needs
//! Kani 0.68 and takes seconds.
#![allow(dead_code)]

// What `interval.rs` takes from the compiler, with the same variants.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}
enum Math {
    Add,
    Sub,
    Mul,
    Div,
}

#[path = "../../../src/native_ssa/bounds/interval.rs"]
mod interval;

#[cfg(kani)]
mod proofs {
    use super::interval::Interval;

    /// Any range, and any word in it.
    fn any() -> (Interval, i64) {
        let (low, value, high) = (kani::any(), kani::any(), kani::any());
        kani::assume(low <= value && value <= high);
        (Interval { low, high }, value)
    }

    #[kani::proof]
    fn the_result_is_in_the_range() {
        let ((a, x), (b, y)) = (any(), any());
        let range = a.bit_and(b);
        assert!(range.low <= x & y && x & y <= range.high);
    }

    /// The proof above would also hold if no range came out below all words.
    #[kani::proof]
    fn a_range_can_get_smaller() {
        let ((a, _), (b, _)) = (any(), any());
        let range = a.bit_and(b);
        kani::cover!(range.low == 0 && range.high == b.high && a.low < 0);
        kani::cover!(range.low == i64::MIN && range.high == i64::MAX);
    }
}
