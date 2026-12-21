#[allow(dead_code)] // Also built as a standalone module by the native runtime.
#[path = "../runtime/native_cpu/owners.rs"]
mod owners;

use owners::{Budget, Error, Scratch};
use std::{env, fs, path::Path, process::Command};

fn write_all(stage: &mut Scratch<'_, i64>, cells: impl ExactSizeIterator<Item = i64>) {
    let count = cells.len();
    assert_eq!(stage.spare_mut().len(), count);
    for (out, cell) in stage.spare_mut().iter_mut().zip(cells) {
        out.write(cell);
    }
    // Every spare element was written by this successful private kernel.
    unsafe { stage.commit_prefix(count) }.unwrap();
}

#[test]
fn individually_allocated_requests_match_the_two_buffer_payload_high_water() {
    const N: usize = 65_536;
    const TWO_BUFFERS: usize = 2 * N * size_of::<i64>();
    let budget = Budget::new(TWO_BUFFERS).unwrap();
    let admitted_input = vec![1i64; N];
    for iteration in 0..100 {
        let fail = iteration % 2 == 0;
        let result = budget.with_scratch(|scope| {
            let mut first = scope.stage(&[N])?;
            write_all(&mut first, admitted_input.iter().map(|&value| value + 3));
            let mut second = scope.stage(&[N])?;
            write_all(
                &mut second,
                first.borrow()?.iter().map(|&value| value * value),
            );
            if fail {
                return Err(Error::Bounds);
            }
            // The second buffer still belongs solely to this stage. Use it
            // in place after its pre-update value's last observable read.
            for (dest, src) in second
                .initialized_mut()
                .iter_mut()
                .zip(first.borrow()?.iter())
            {
                *dest += src;
            }
            drop(first);
            assert_eq!(budget.usage().live_bytes, TWO_BUFFERS / 2);
            Ok(second.borrow()?.iter().sum::<i64>())
        });
        assert_eq!(
            result,
            if fail {
                Err(Error::Bounds)
            } else {
                Ok(20 * N as i64)
            }
        );
        let usage = budget.usage();
        assert_eq!(usage.live_bytes, 0);
        assert_eq!(usage.peak_bytes, TWO_BUFFERS);
        assert_eq!(usage.allocations, 2 * (iteration + 1));
        assert_eq!(usage.allocations, usage.releases);
    }
}

#[test]
fn failed_request_resets_charges_and_an_explicitly_materialized_view_can_escape() {
    let budget = Budget::new(48).unwrap();
    budget.fail_allocation_after(1);
    let failed = budget.with_scratch(|scope| {
        let mut first = scope.stage::<i64>(&[4])?;
        first.push(10)?;
        assert_eq!(
            first.borrow().err(),
            Some(Error::OutputLength {
                initialized: 1,
                expected: 4
            }),
        );
        let _second = scope.stage::<i64>(&[2])?;
        Ok(())
    });
    assert_eq!(failed, Err(Error::Allocation));
    assert_eq!(budget.usage().live_bytes, 0);
    assert_eq!(budget.usage().allocations, 1);
    assert_eq!(budget.usage().releases, 1);
    let escaped = budget
        .with_scratch(|scope| {
            let mut temporary = scope.stage(&[4])?;
            write_all(&mut temporary, [1, 2, 3, 4].into_iter());
            temporary.borrow()?.slice(0, 1..3)?.compact(&budget)
        })
        .unwrap();
    assert_eq!(budget.usage().peak_bytes, 48);
    assert_eq!(budget.usage().live_bytes, 16);
    drop(budget);
    assert_eq!(escaped.borrow().as_slice(), Some([2, 3].as_slice()));
}

#[test]
fn rust_rejects_returning_a_private_scratch_allocation() {
    let temp = tempfile::tempdir().unwrap();
    let owners = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/owners.rs");
    let example = temp.path().join("escape.rs");
    fs::write(
        &example,
        format!(
            "#[path = {owners:?}]
mod owners;
fn main() {{
    let budget = owners::Budget::new(8).unwrap();
    let _escaped = budget.with_scratch(|scope| scope.stage::<i64>(&[1]).unwrap());
}}
"
        ),
    )
    .unwrap();
    let output = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .current_dir(temp.path())
        .args(["--edition=2024", "--emit=metadata"])
        .arg(&example)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("lifetime may not live long enough"),
        "{stderr}"
    );
}
