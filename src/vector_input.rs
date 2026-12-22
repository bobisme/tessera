// An entry with one numeric vector reads `1 2 3` or `[[1,2,3]]`, whichever
// backend its body selects. Shared by the interpreter, generated programs and
// the native launcher.

/// The numbers in `[[1,2,3]]`, separated by spaces.
#[allow(dead_code)]
pub fn vector_words(raw: &str) -> Option<String> {
    let inner = raw.trim().strip_prefix('[')?.strip_suffix(']')?;
    let inner = inner.trim().strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(String::new());
    }
    let words: Vec<_> = inner.split(',').map(str::trim).collect();
    words
        .iter()
        .all(|word| word.parse::<f64>().is_ok())
        .then(|| words.join(" "))
}

/// Numbers separated by spaces or lines, as `[[1,2,3]]`.
#[allow(dead_code)]
pub fn vector_json(raw: &str) -> Option<String> {
    let words: Vec<_> = raw.split_whitespace().collect();
    words
        .iter()
        .all(|word| word.parse::<f64>().is_ok())
        .then(|| format!("[[{}]]", words.join(",")))
}
