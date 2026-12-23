#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "../runtime/native_cpu/utf8_v1.rs"]
mod runtime;
use runtime::*;

type Helper = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

fn call(helper: Helper, args: &[u64]) -> [u64; 4] {
    let mut result = [91, 92, 93, 94];
    let mut failure = [81, 82, 83];
    // Fixtures supply initialized input words/spans and disjoint outputs.
    assert_eq!(
        unsafe { helper(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr()) },
        0
    );
    assert_eq!(failure, [81, 82, 83]);
    result
}

fn span(bytes: &[u8]) -> [u64; 2] {
    [bytes.as_ptr() as u64, bytes.len() as u64]
}

#[test]
fn independent_utf8_word_abi() {
    let input = "a\0😀e\u{301}".as_bytes();
    let [address, size] = span(input);
    assert_eq!(call(nc_utf8_len_v1, &[address, size]), [5, 0, 93, 94]);
    assert_eq!(call(nc_utf8_len_v1, &[u64::MAX, 0]), [0, 0, 93, 94]);
    for invalid in [
        &b"\xff"[..],
        &b"\xc0\xaf"[..],
        &b"\xf0\x9f"[..],
        &b"\xed\xa0\x80"[..],
    ] {
        assert_eq!(call(nc_utf8_len_v1, &span(invalid)), [0, 2, 93, 94]);
        let [bad, size] = span(invalid);
        assert_eq!(call(nc_utf8_slice_v1, &[bad, size, 0, 0, 1]), [0, 0, 2, 94]);
    }
    assert_eq!(
        call(nc_utf8_slice_v1, &[address, size, 1, 6, 1]),
        [address + 1, 5, 0, 94]
    );
    assert_eq!(
        call(nc_utf8_slice_v1, &[address, size, 1, 3, 0]),
        [address + 1, 5, 0, 94]
    );
    assert_eq!(
        call(nc_utf8_slice_v1, &[address, size, size, size, 1]),
        [address + size, 0, 0, 94]
    );
    for (start, end) in [(3, 6), (2, 5), (6, 1), (u64::MAX, 0), (0, 99)] {
        assert_eq!(
            call(nc_utf8_slice_v1, &[address, size, start, end, 1]),
            [0, 0, 1, 94]
        );
    }
    let [separator, sep_size] = span(b"\0");
    assert_eq!(
        call(
            nc_utf8_split_count_v1,
            &[address, size, separator, sep_size]
        ),
        [2, 0, 93, 94]
    );
    assert_eq!(
        call(nc_utf8_split_count_v1, &[address, size, u64::MAX, 0]),
        [0, 1, 93, 94]
    );
    let [invalid, invalid_size] = span(b"\xff");
    assert_eq!(
        call(
            nc_utf8_split_count_v1,
            &[address, size, invalid, invalid_size]
        ),
        [0, 2, 93, 94]
    );
}

/// Short decimals skip the full parser, so compare the two around the limits of
/// 15 digits and one point.
#[test]
fn decimals_have_the_nearest_value_whatever_their_length() {
    let check = |text: &str| {
        let [bits, status, ..] = call(nc_utf8_to_f64_v1, &span(text.as_bytes()));
        // Unlike Rust, no names such as `inf`; none are made here.
        match text.parse::<f64>().ok().filter(|value| value.is_finite()) {
            Some(value) => assert_eq!((bits, status), (value.to_bits(), 0), "{text:?}"),
            None => assert_eq!(status, 1, "{text:?}"),
        }
    };
    for text in [
        "",
        "-",
        "+",
        ".",
        "-.",
        "1.",
        ".5",
        "+.5",
        "-0",
        "-0.0",
        "1..2",
        "1.2.",
        "--1",
        "1-",
        " 1",
        "1 ",
        "1e3",
        "1e",
        "1e999",
        "/",
        ":",
        "999999999999999",
        "9999999999999999",
        ".999999999999999",
        ".9999999999999999",
        "0000000000000001",
        "9007199254740993",
        "0.1",
        "0.3",
        "2.675",
        "123456789012.345",
    ] {
        check(text);
    }
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    for _ in 0..200_000 {
        let mut text = String::from(["", "-", "+"][next(3) as usize]);
        let (length, point) = (next(19), next(24));
        for at in 0..length {
            if at == point {
                text.push('.');
            }
            text.push(match next(150) {
                0 => ['.', 'e', '-', ' ', '/', ':'][next(6) as usize],
                _ => char::from(b'0' + next(10) as u8),
            });
        }
        check(&text);
    }
}

#[test]
fn independent_publication_owns_storage_and_denial_creates_no_allocation() {
    let mut input = "é\0😀".as_bytes().to_vec();
    let [address, size] = span(&input);
    let before = accounting::counts();
    let calls = accounting::release_calls();
    let [owner, count, status, untouched] = call(nc_utf8_copy_v1, &[address, size]);
    assert_eq!([count, status, untouched], [size, 0, 94]);
    assert_ne!(owner, address);
    input.fill(0xff);
    drop(input);
    let copy = unsafe { std::slice::from_raw_parts(owner as *const u8, count as usize) };
    assert_eq!(copy, "é\0😀".as_bytes());
    assert_eq!(call(nc_utf8_release_v1, &[owner, count]), [91, 92, 93, 94]);
    assert_eq!(accounting::counts(), (before.0 + 1, before.1 + 1));
    accounting::deny_next();
    assert_eq!(call(nc_utf8_copy_v1, &span(b"abc")), [0, 0, 3, 94]);
    assert_eq!(call(nc_utf8_release_v1, &[0, 0]), [91, 92, 93, 94]);
    assert_eq!(accounting::counts(), (before.0 + 1, before.1 + 1));
    assert_eq!(accounting::release_calls(), calls + 2);
}
