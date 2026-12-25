//! The packaged decoders against the interpreter's.
use super::{Scalar, decode};
use crate::composite::scalars::{Kind, TextOp};

#[path = "../../../../runtime/native_cpu/bytes_v1.rs"]
#[allow(dead_code)]
mod bytes_v1;
/// Counts the text that the decoder makes. Its symbols are linked elsewhere.
mod utf8_v1 {
    pub mod accounting {
        pub fn acquire(_: usize) {}
        pub fn grow(_: usize) {}
        pub fn deny() -> bool {
            false
        }
    }
}

fn read(owner: [u64; 2]) -> Vec<u8> {
    assert_eq!(owner[0] == 0, owner[1] == 0);
    let bytes = (0..owner[1]).map(|at| unsafe { *((owner[0] + at) as *const u8) });
    bytes.collect()
}

/// Copy and release a text, which is one exact allocation.
fn take_text(owner: [u64; 2]) -> Vec<u8> {
    let text = read(owner);
    if owner[1] != 0 {
        let [address, len] = owner.map(|word| word as usize);
        drop(unsafe { Vec::from_raw_parts(address as *mut u8, len, len) });
    }
    text
}

/// The packaged decoder's result as the interpreter's value. Its owners are
/// copied and released.
fn native(chunk: &[u8], carry: &[u8]) -> Scalar {
    let args = [chunk, carry].map(|part| [part.as_ptr() as u64, part.len() as u64]);
    let mut out = [u64::MAX; 7];
    let null = std::ptr::null_mut();
    unsafe { bytes_v1::nc_bytes_decode_chunk_v1(args.as_ptr().cast(), out.as_mut_ptr(), null) };
    let [tag, text, text_len, pending, pending_len, offset, refused] = out;
    assert_eq!(refused, 0);
    let text = take_text([text, text_len]);
    let owner = [pending, pending_len];
    let pending = read(owner);
    // Bytes have the layout of `bytes_layout.rs`.
    unsafe { bytes_v1::nc_bytes_release_v1(owner.as_ptr(), null, null) };
    if tag == 1 {
        assert!(text.is_empty() && pending.is_empty());
        return Scalar::Result(Err(Scalar::int(offset as i64).into()));
    }
    assert_eq!((tag, offset), (0, 0));
    let text = Scalar::String(String::from_utf8(text).unwrap().into());
    Scalar::ok(Scalar::Tuple([text, Scalar::Bytes(pending.into())].into()))
}

/// Every string of up to five bytes over one byte from each class of the
/// UTF-8 grammar.
fn short_inputs() -> impl Iterator<Item = Vec<u8>> {
    const CLASSES: [u8; 12] = [
        0x41, 0x80, 0x90, 0xa0, 0xc0, 0xc3, 0xe0, 0xe6, 0xed, 0xf0, 0xf4, 0xff,
    ];
    (0..=5u32).flat_map(|length| {
        (0..12usize.pow(length)).map(move |code| {
            let digits = (0..length).map(|at| code / 12usize.pow(at) % 12);
            digits.map(|digit| CLASSES[digit]).collect()
        })
    })
}

#[test]
fn replacement_matches_the_interpreter_for_every_short_input() {
    let mut replaced = 0;
    for bytes in short_inputs() {
        let args = [bytes.as_ptr() as u64, bytes.len() as u64];
        let mut out = [u64::MAX; 3];
        let null = std::ptr::null_mut();
        unsafe { bytes_v1::nc_bytes_decode_lossy_v1(args.as_ptr(), out.as_mut_ptr(), null) };
        assert_eq!(out[2], 0);
        let actual = String::from_utf8(take_text([out[0], out[1]])).unwrap();
        let input = Scalar::Bytes(bytes.as_slice().into());
        let op = TextOp::DecodeLossy;
        let expected = op.apply(&input, std::iter::empty(), &Kind::String).unwrap();
        assert_eq!(
            Scalar::String(actual.into()).to_string(),
            expected.to_string(),
            "{bytes:x?}"
        );
        replaced += usize::from(std::str::from_utf8(&bytes).is_err());
    }
    assert!(replaced > 1000, "{replaced}");
}

/// Each short input, cut inside its first character.
#[test]
fn chunks_decode_like_the_interpreter_for_every_short_input() {
    let (mut compared, mut decoded) = (0, 0);
    for bytes in short_inputs() {
        for cut in 0..=bytes.len() {
            let (carry, chunk) = bytes.split_at(cut);
            // `std.bytes` only passes back what a chunk left unfinished.
            let first = std::str::from_utf8(carry).err();
            if first.is_none_or(|e| e.valid_up_to() > 0 || e.error_len().is_some())
                && !carry.is_empty()
            {
                continue;
            }
            let expected = decode(&Scalar::Bytes(chunk.into()), &Scalar::Bytes(carry.into()));
            let actual = native(chunk, carry);
            assert_eq!(
                actual.to_string(),
                expected.to_string(),
                "{carry:x?} {chunk:x?}"
            );
            compared += 1;
            decoded += usize::from(matches!(expected, Scalar::Result(Ok(_))));
        }
    }
    assert!(
        decoded > 1000 && compared - decoded > 1000,
        "{decoded} of {compared}"
    );
}

#[path = "../../../../runtime/native_cpu/byte_search.rs"]
mod byte_search;

/// Texts of few different bytes, so that many needles nearly match.
#[test]
fn the_packaged_search_finds_what_the_interpreter_finds() {
    let mut state = 1u64;
    let mut below = move |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as usize
    };
    let mut found = [0; 2];
    let mut check = |text: &[u8], needle: &[u8]| {
        let expected = memchr::memmem::find(text, needle);
        assert_eq!(
            byte_search::find(text, needle),
            expected,
            "{text:?} {needle:?}"
        );
        found[usize::from(expected.is_some())] += 1;
    };
    for _ in 0..100_000 {
        let kinds = 1 + below(3);
        let mut make = |most| -> Vec<u8> {
            let len = below(most);
            (0..len).map(|_| (below(kinds) * 127) as u8).collect()
        };
        let (text, needle) = (make(60), make(9));
        check(&text, &needle);
    }
    // Long repetitions with one change reach the search that keeps borders.
    for _ in 0..2_000 {
        let period: Vec<u8> = (0..1 + below(40)).map(|_| below(2) as u8).collect();
        let mut text: Vec<u8> = period.iter().cycle().take(2000).copied().collect();
        let mut needle = text[..200 + below(300)].to_vec();
        let last = needle.len() - 1 - below(5);
        needle[last] ^= below(2) as u8;
        text[below(2000)] ^= 1;
        check(&text, &needle);
    }
    assert!(found.iter().all(|&count| count > 10_000), "{found:?}");
}
