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
