// The search of `std.bytes.find`, also compiled into programs that `tessera
// build` makes with Rust. Its time is linear in the text and the needle.

/// The offset of the first `needle` in `text`.
pub(super) fn find(text: &[u8], needle: &[u8]) -> Option<usize> {
    let Some((&first, rest)) = needle.split_first() else {
        return Some(0);
    };
    let last = text.len().checked_sub(needle.len())?;
    let (mut at, mut compared) = (0, 0);
    while at <= last {
        at += position(&text[at..=last], first)?;
        let pairs = text[at + 1..].iter().zip(rest);
        let same = pairs.take_while(|(a, b)| a == b).count();
        if same == rest.len() {
            return Some(at);
        }
        at += 1;
        compared += same;
        // Repetitive input is read again and again.
        if compared > 64 + 4 * at {
            return repetitive(&text[at..], needle).map(|found| at + found);
        }
    }
    None
}

/// The offset of the first `byte`, by sixteen bytes at a time.
fn position(text: &[u8], byte: u8) -> Option<usize> {
    let mut pairs = text.chunks_exact(16);
    let mut at = 0;
    for pair in &mut pairs {
        let (low, high) = pair.split_at(8);
        let (low, high) = (matches(low, byte), matches(high, byte));
        if low | high != 0 {
            let (word, skipped) = if low != 0 { (low, 0) } else { (high, 8) };
            return Some(at + skipped + word.trailing_zeros() as usize / 8);
        }
        at += 16;
    }
    let found = pairs.remainder().iter().position(|&other| other == byte)?;
    Some(at + found)
}

/// The high bit of each of eight bytes that is `byte`.
fn matches(word: &[u8], byte: u8) -> u64 {
    const LOW: u64 = u64::from_ne_bytes([0x7f; 8]);
    let word = u64::from_le_bytes(word.try_into().unwrap()) ^ u64::from_ne_bytes([byte; 8]);
    !(((word & LOW) + LOW) | word) & !LOW
}

/// The search of Knuth, Morris and Pratt, which never goes back in the text.
/// It keeps, for each start of the needle, the length of the longest shorter
/// start that it ends with.
fn repetitive(text: &[u8], needle: &[u8]) -> Option<usize> {
    let mut borders = vec![0; needle.len()];
    let step = |borders: &[usize], mut matched: usize, byte: u8| {
        while matched > 0 && byte != needle[matched] {
            matched = borders[matched - 1];
        }
        matched + usize::from(byte == needle[matched])
    };
    let mut matched = 0;
    for at in 1..needle.len() {
        matched = step(&borders, matched, needle[at]);
        borders[at] = matched;
    }
    matched = 0;
    for (at, &byte) in text.iter().enumerate() {
        matched = step(&borders, matched, byte);
        if matched == needle.len() {
            return Some(at + 1 - matched);
        }
    }
    None
}
