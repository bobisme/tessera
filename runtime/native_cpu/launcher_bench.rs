//! Times one function of a program for `tessera bench` (bn-194k). The first
//! function makes the inputs. The second is called in a loop and borrows them.
//!
//! The program and this launcher were compiled apart, so neither compiler sees
//! that the results are not used, or what the inputs are.
use super::{
    Failure, Options, Outcome, Rejection, bytes_v1,
    flat_wire::FAILURE_WORDS,
    invalid, rows_v1, sequence_i64_v1, tessera_launcher_entry_v1, utf8_v1,
    wire::{self, BENCH_FAILURE, Lane},
};
use std::{ptr, time::Instant};

#[path = "../../src/bench_runtime.rs"]
mod runtime;
/// What `runtime` calls a failure of the program.
type NativeFailure = Rejection<'static>;

type Release = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

/// The number of words, and how to free the buffers among them.
struct Values {
    words: usize,
    owners: Vec<(usize, Release)>,
}

impl Values {
    fn new(lanes: &[Lane]) -> Self {
        let mut values = Self {
            words: 0,
            owners: vec![],
        };
        for lane in lanes {
            let release: Option<Release> = match lane {
                Lane::Word => None,
                Lane::Text => Some(utf8_v1::nc_utf8_release_v1),
                Lane::Bytes => Some(bytes_v1::nc_bytes_release_v1),
                Lane::Ints => Some(sequence_i64_v1::nc_seq_i64_release_v1),
                Lane::Rows => Some(rows_v1::nc_rows_release_v1),
            };
            values.owners.extend(release.map(|f| (values.words, f)));
            values.words += lane.words();
        }
        values
    }

    /// # Safety
    /// The words are those that a function returned, and are freed once.
    unsafe fn free(&self, words: &[u64]) {
        for &(at, release) in &self.owners {
            let owner = words[at..at + 2].as_ptr();
            unsafe { release(owner, ptr::null_mut(), ptr::null_mut()) };
        }
    }
}

/// Call the function whose number is the first word of `args`.
///
/// # Safety
/// The words match the verified signature of that function.
unsafe fn call(args: &[u64], results: &mut [u64]) -> Result<(), NativeFailure> {
    let mut failure = [0; FAILURE_WORDS];
    let status = unsafe {
        tessera_launcher_entry_v1(args.as_ptr(), results.as_mut_ptr(), failure.as_mut_ptr())
    };
    if status == 0 {
        return Ok(());
    }
    Err(failed(status, &failure))
}

/// `tessera bench` has the messages of the program and words the failure. With
/// the code for that, this form made every other program 1.4 KB larger.
#[cold]
fn failed(status: u32, failure: &[u64; FAILURE_WORDS]) -> NativeFailure {
    if status != 1 {
        return invalid().into();
    }
    let mut message = String::from(BENCH_FAILURE);
    for word in failure {
        message += " ";
        message += &word.to_string();
    }
    Failure::diagnostic(message).into()
}

pub(super) fn form(bytes: &'static [u8], _: Options<'_>) -> Outcome {
    let lanes = wire::decode_bench(bytes).ok_or_else(invalid)?;
    let [inputs, result] = lanes.each_ref().map(|lanes| Values::new(lanes));
    // The number of the measured function, and its arguments.
    let mut args = vec![0; 1 + inputs.words];
    // SAFETY: the compiler has compared the signatures with these lanes.
    unsafe { call(&[0], &mut args[1..])? };
    args[0] = 1;
    let mut words = vec![0; result.words];
    let output = runtime::samples(|calls| {
        let started = Instant::now();
        for _ in 0..calls {
            // SAFETY: as above. The inputs live until the last call.
            unsafe {
                call(&args, &mut words)?;
                result.free(&words);
            }
        }
        Ok(started.elapsed().as_nanos() as u64)
    })?;
    // SAFETY: nothing reads the inputs again.
    unsafe { inputs.free(&args[1..]) };
    Ok(output + "\n")
}
