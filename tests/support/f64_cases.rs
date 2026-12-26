//! The fixed list of inputs and results in `tests/fixtures/f64-functions`.

const CASES: &str = include_str!("../fixtures/f64-functions/cases.txt");
/// The functions of two numbers.
pub const TWO: [&str; 2] = ["power", "atan2"];

pub struct Case {
    pub name: &'static str,
    /// One or two numbers.
    pub inputs: Vec<f64>,
    /// `None` if the result is not finite, which is a failure.
    pub result: Option<f64>,
    /// Where the inputs come from, as in the README of the list.
    #[allow(dead_code)] // Only one of the tests asks.
    pub origin: &'static str,
}

pub fn number(word: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(word, 16).unwrap())
}

/// The cases with what Tessera returns. That is the nearest F64, except where the
/// list has another result of `pxfm` at the end of the line.
pub fn cases() -> Vec<Case> {
    let lines = CASES.lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| {
            let words: Vec<_> = line.split(' ').collect();
            let count = if TWO.contains(&words[0]) { 2 } else { 1 };
            let result = match words[count + 2..] {
                [_, "pxfm", ours] => ours,
                [_] => words[count + 1],
                _ => panic!("{line}"),
            };
            Case {
                origin: words[count + 2],
                name: words[0],
                inputs: words[1..=count].iter().map(|word| number(word)).collect(),
                result: (result != "fails").then(|| number(result)),
            }
        })
        .collect()
}
