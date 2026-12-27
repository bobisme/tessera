//! `library.rs` for the evaluator in a native program. The program contains these
//! functions already if it uses them, so the evaluator calls the same ones: the
//! results are the same, and nothing is there twice (bn-ox7c5). They follow the
//! word ABI of `runtime/native_cpu/launcher-v1.md`.
use icu_properties::{CodePointSetData, props::WhiteSpace};
use std::{borrow::Cow, slice, sync::OnceLock};

/// A function of the runtime: arguments, results and a failure that these never set.
pub type Function = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

/// The symbols, in the order of [`Table`].
pub const SYMBOLS: [&str; 23] = [
    "nc_f64_acos_v1",
    "nc_f64_asin_v1",
    "nc_f64_atan_v1",
    "nc_f64_atan2_v1",
    "nc_f64_cos_v1",
    "nc_f64_exp_v1",
    "nc_f64_ln_v1",
    "nc_f64_log10_v1",
    "nc_f64_log2_v1",
    "nc_f64_power_v1",
    "nc_f64_remainder_v1",
    "nc_f64_sin_v1",
    "nc_f64_tan_v1",
    "nc_f64_tanh_v1",
    "nc_unicode_lower_v1",
    "nc_unicode_upper_v1",
    "nc_unicode_is_letter_v1",
    "nc_unicode_is_upper_v1",
    "nc_unicode_is_lower_v1",
    "nc_unicode_normalize_v1",
    "nc_unicode_grapheme_offsets_v1",
    RELEASE,
    RELEASE_OFFSETS,
];
const RELEASE: &str = "nc_utf8_release_v1";
const RELEASE_OFFSETS: &str = "nc_seq_i64_release_v1";

/// The functions that a program contains. The build knows which ones its plan uses.
pub type Table = [Option<Function>; SYMBOLS.len()];

static TABLE: OnceLock<Table> = OnceLock::new();

/// Only the first table counts: a process runs one program.
pub(crate) fn provide(table: Table) {
    let _ = TABLE.set(table);
}

fn call<const N: usize>(symbol: &str, args: &[u64]) -> Result<[u64; N], String> {
    let function = SYMBOLS
        .iter()
        .position(|known| *known == symbol)
        .and_then(|at| TABLE.get()?[at])
        .ok_or_else(|| format!("this program was built without {symbol}"))?;
    let (mut out, mut failure) = ([0; N], [0; 3]);
    // SAFETY: whoever provided the table named functions of this ABI. The arguments
    // live until the call returns, and `N` is the number of results of the symbol.
    unsafe { function(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) };
    Ok(out)
}

/// A function that returns `(address, bytes, status)` and makes a new text.
fn text(symbol: &str, text: &str, more: &[u64]) -> Result<String, String> {
    let args = [&[text.as_ptr() as u64, text.len() as u64], more].concat();
    let [address, bytes, status] = call(symbol, &args)?;
    if status != 0 {
        return Err("host allocator refused native text result".into());
    }
    if bytes == 0 {
        return Ok(String::new());
    }
    // SAFETY: the function returned a text of its own, which is valid UTF-8 and
    // stays until it is released below.
    let made = unsafe {
        let made = slice::from_raw_parts(address as *const u8, bytes as usize);
        str::from_utf8_unchecked(made).to_owned()
    };
    call::<0>(RELEASE, &[address, bytes])?;
    Ok(made)
}

pub(super) fn lower(source: &str) -> Result<Cow<'_, str>, String> {
    text("nc_unicode_lower_v1", source, &[]).map(Cow::Owned)
}

pub(super) fn upper(source: &str) -> Result<Cow<'_, str>, String> {
    text("nc_unicode_upper_v1", source, &[]).map(Cow::Owned)
}

pub(super) fn is(property: &str, ch: char) -> Result<bool, String> {
    let symbol = match property {
        "letter" => "nc_unicode_is_letter_v1",
        "upper" => "nc_unicode_is_upper_v1",
        "lower" => "nc_unicode_is_lower_v1",
        // `trim` and `words` need this small set too.
        "space" => return Ok(CodePointSetData::new::<WhiteSpace>().contains(ch)),
        _ => return Err("unknown Unicode property".into()),
    };
    call(symbol, &[ch.into()]).map(|[has]| has != 0)
}

pub(super) fn normalize(form: i64, source: &str) -> Result<String, String> {
    if !(0..4).contains(&form) {
        return Err("unknown Unicode normalization form".into());
    }
    text("nc_unicode_normalize_v1", source, &[form as u64])
}

/// The extended graphemes.
pub(super) fn graphemes(source: &str) -> Result<impl Iterator<Item = &str>, String> {
    let mut starts = grapheme_starts(source)?.peekable();
    Ok(std::iter::from_fn(move || {
        let start = starts.next()?;
        let end = starts.peek().copied().unwrap_or(source.len());
        Some(&source[start..end])
    }))
}

/// Where each of them starts.
pub(super) fn grapheme_starts(source: &str) -> Result<impl Iterator<Item = usize>, String> {
    // The last offset is the end of the text.
    let args = [source.as_ptr() as u64, source.len() as u64];
    let [address, count, refused] = call("nc_unicode_grapheme_offsets_v1", &args)?;
    if refused != 0 {
        return Err("host allocator refused native collection storage".into());
    }
    // SAFETY: the function returned at least the offset of the end, in memory of its
    // own, which stays until it is released below.
    let offsets = unsafe { slice::from_raw_parts(address as *const u64, count as usize) };
    let starts: Vec<_> = (offsets[..offsets.len() - 1].iter())
        .map(|&at| at as usize)
        .collect();
    call::<0>(RELEASE_OFFSETS, &[address, count])?;
    Ok(starts.into_iter())
}

pub(super) fn real(name: &str, first: f64, second: f64) -> Result<f64, String> {
    let symbol = format!("nc_f64_{name}_v1");
    let (first, second) = (first.to_bits(), second.to_bits());
    let two = ["power", "atan2", "remainder"].contains(&name);
    let args = if two { &[first, second][..] } else { &[second] };
    // The text of a failure is never released.
    let [value, address, bytes] = call(&symbol, args)?;
    if bytes == 0 {
        return Ok(f64::from_bits(value));
    }
    // SAFETY: a failure has a text that stays until the process ends.
    Err(unsafe {
        let text = slice::from_raw_parts(address as *const u8, bytes as usize);
        str::from_utf8_unchecked(text).to_owned()
    })
}
