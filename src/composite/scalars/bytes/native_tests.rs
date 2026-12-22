//! The packaged chunk decoder against the interpreter's.
use super::{Scalar, decode};

#[path = "../../../../runtime/native_cpu/bytes_v1.rs"]
#[allow(dead_code)]
mod bytes_v1;
/// Counts the text that the decoder makes. Its symbols are linked elsewhere.
mod utf8_v1 {
    pub mod accounting {
        pub fn acquire(_: usize) {}
    }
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
    let read = |owner: [u64; 2]| {
        assert_eq!(owner[0] == 0, owner[1] == 0);
        let mut bytes = Vec::new();
        for at in 0..owner[1] {
            bytes.push(unsafe { *((owner[0] + at) as *const u8) });
        }
        bytes
    };
    let owners = [[text, text_len], [pending, pending_len]];
    let [text, pending] = owners.map(read);
    // Text is one exact allocation; bytes have the layout of `bytes_layout.rs`.
    if owners[0][1] != 0 {
        let [address, len] = owners[0].map(|word| word as usize);
        drop(unsafe { Vec::from_raw_parts(address as *mut u8, len, len) });
    }
    unsafe { bytes_v1::nc_bytes_release_v1(owners[1].as_ptr(), null, null) };
    if tag == 1 {
        assert!(text.is_empty() && pending.is_empty());
        return Scalar::Result(Err(Scalar::Int(offset as i64).into()));
    }
    assert_eq!((tag, offset), (0, 0));
    let text = Scalar::String(String::from_utf8(text).unwrap().into());
    Scalar::ok(Scalar::Tuple([text, Scalar::Bytes(pending.into())].into()))
}

/// Every string of up to five bytes over one byte from each class of the
/// UTF-8 grammar, cut inside its first character.
#[test]
fn chunks_decode_like_the_interpreter_for_every_short_input() {
    const CLASSES: [u8; 12] = [
        0x41, 0x80, 0x90, 0xa0, 0xc0, 0xc3, 0xe0, 0xe6, 0xed, 0xf0, 0xf4, 0xff,
    ];
    let (mut compared, mut decoded) = (0, 0);
    for length in 0..=5u32 {
        for code in 0..12usize.pow(length) {
            let mut rest = code;
            let bytes: Vec<u8> = (0..length)
                .map(|_| {
                    let byte = CLASSES[rest % 12];
                    rest /= 12;
                    byte
                })
                .collect();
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
    }
    assert!(
        decoded > 1000 && compared - decoded > 1000,
        "{decoded} of {compared}"
    );
}
