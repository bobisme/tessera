// Included in benchmark programs. Prints how many calls each sample timed,
// then the nanoseconds of every sample.
use super::NativeFailure;

const SAMPLES: usize = 10;
/// Long enough that reading the clock does not matter.
const SAMPLE_NS: u64 = 2_000_000;
const MOST_CALLS: usize = 1 << 22;
/// Every call gets its own copy of the inputs. Copy few enough at a time that
/// reading them does not wait for memory.
const BATCH: usize = 512;
const WARM_UP_NS: u64 = 20_000_000;
const TIME_NS: u64 = 100_000_000;

pub fn samples(
    mut batch: impl FnMut(usize) -> Result<u64, NativeFailure>,
) -> Result<String, NativeFailure> {
    let mut time = |calls: usize| -> Result<u64, NativeFailure> {
        let mut spent = 0;
        for start in (0..calls).step_by(BATCH) {
            spent += batch(BATCH.min(calls - start))?;
        }
        Ok(spent)
    };
    let mut calls = 1;
    let mut spent = 0u64;
    let mut last;
    loop {
        last = time(calls)?;
        spent = spent.saturating_add(last);
        if last < SAMPLE_NS && calls < MOST_CALLS {
            calls *= 2;
        } else if spent >= WARM_UP_NS || last < 1_000 {
            break; // Warm, or nothing is left to time.
        }
    }
    let count = (TIME_NS / last.max(1)).clamp(1, SAMPLES as u64);
    let mut output = calls.to_string();
    for _ in 0..count {
        output.push_str(&format!(" {}", time(calls)?));
    }
    Ok(output)
}
