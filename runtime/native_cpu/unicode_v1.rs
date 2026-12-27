//! Root-locale Unicode case mapping using the interpreter's pinned ICU data.
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_properties::{
    CodePointSetData,
    props::{Alphabetic, Lowercase, Uppercase, WhiteSpace},
};
use std::{fmt, ptr};
use unicode_normalization::UnicodeNormalization;
use writeable::Writeable;

/// The number makes a type for each mapping. Otherwise `lower` and `upper` would
/// share one function of the case mapper, which is larger than what either needs.
struct FallibleString<const MAPPING: u8>(String);

impl<const MAPPING: u8> fmt::Write for FallibleString<MAPPING> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
        self.0.push_str(text);
        Ok(())
    }
}

/// Publish `(address, bytes, status)`: 2 if the input is not UTF-8, 3 if memory
/// was refused, as `utf8_v1` does.
unsafe fn publish<const MAPPING: u8>(
    args: *const u64,
    out: *mut u64,
    failure: *mut u64,
    write: impl FnOnce(&str, &mut FallibleString<MAPPING>) -> fmt::Result,
) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let Some(input) = (unsafe { super::utf8::text(address, bytes) }) else {
        unsafe { ptr::copy_nonoverlapping([0, 0, 2u64].as_ptr(), out, 3) };
        return 0;
    };
    let mut result = FallibleString::<MAPPING>(String::new());
    if write(input, &mut result).is_err() {
        unsafe { ptr::copy_nonoverlapping([0, 0, 3u64].as_ptr(), out, 3) };
        return 0;
    }
    let borrowed = [result.0.as_ptr() as u64, result.0.len() as u64];
    unsafe { super::utf8::nc_utf8_copy_v1(borrowed.as_ptr(), out, failure) }
}

/// The returned UTF-8 owner follows the copy/release contract in `utf8_v1`.
/// The caller admits readable input words and disjoint writable output words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_unicode_lower_v1(
    args: *const u64,
    out: *mut u64,
    failure: *mut u64,
) -> u32 {
    let lower = |text: &str, to: &mut FallibleString<0>| {
        let lower = CaseMapper::new();
        lower
            .lowercase(text, &LanguageIdentifier::UNKNOWN)
            .write_to(to)
    };
    unsafe { publish(args, out, failure, lower) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_unicode_upper_v1(
    args: *const u64,
    out: *mut u64,
    failure: *mut u64,
) -> u32 {
    let upper = |text: &str, to: &mut FallibleString<1>| {
        let upper = CaseMapper::new();
        upper
            .uppercase(text, &LanguageIdentifier::UNKNOWN)
            .write_to(to)
    };
    unsafe { publish(args, out, failure, upper) }
}

/// Whether the scalar in the first word has a property.
macro_rules! property {
    ($($name:ident $set:ty)*) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
            let has = CodePointSetData::new::<$set>().contains32(unsafe { args.read() } as u32);
            unsafe { out.write(u64::from(has)) };
            0
        }
    )*};
}
property! {
    nc_unicode_is_letter_v1 Alphabetic
    nc_unicode_is_upper_v1 Uppercase
    nc_unicode_is_lower_v1 Lowercase
    nc_unicode_is_space_v1 WhiteSpace
}

/// `(text, form)`: NFC, NFD, NFKC or NFKD.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_unicode_normalize_v1(
    args: *const u64,
    out: *mut u64,
    failure: *mut u64,
) -> u32 {
    let form = unsafe { args.add(2).read() };
    let normalize = |text: &str, to: &mut FallibleString<2>| {
        let mut put = |ch: char| fmt::Write::write_char(to, ch);
        match form {
            0 => text.nfc().try_for_each(&mut put),
            1 => text.nfd().try_for_each(&mut put),
            2 => text.nfkc().try_for_each(&mut put),
            _ => text.nfkd().try_for_each(&mut put),
        }
    };
    unsafe { publish(args, out, failure, normalize) }
}
