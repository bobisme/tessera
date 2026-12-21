//! Root-locale Unicode case mapping using the interpreter's pinned ICU data.
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use std::{fmt, ptr};
use writeable::Writeable;

struct FallibleString(String);

impl fmt::Write for FallibleString {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
        self.0.push_str(text);
        Ok(())
    }
}

/// The returned UTF-8 owner follows the copy/release contract in `utf8_v1`.
/// The caller admits readable input words and disjoint writable output words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_unicode_lower_v1(
    args: *const u64,
    out: *mut u64,
    failure: *mut u64,
) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let Some(input) = (unsafe { super::utf8::text(address, bytes) }) else {
        unsafe { ptr::copy_nonoverlapping([0, 0, 2u64].as_ptr(), out, 3) };
        return 0;
    };
    let mut lower = FallibleString(String::new());
    if CaseMapper::new()
        .lowercase(input, &LanguageIdentifier::UNKNOWN)
        .write_to(&mut lower)
        .is_err()
    {
        unsafe { ptr::copy_nonoverlapping([0, 0, 3u64].as_ptr(), out, 3) };
        return 0;
    }
    let borrowed = [lower.0.as_ptr() as u64, lower.0.len() as u64];
    unsafe { super::utf8::nc_utf8_copy_v1(borrowed.as_ptr(), out, failure) }
}
