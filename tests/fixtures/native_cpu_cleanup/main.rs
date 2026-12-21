#[allow(dead_code)]
#[path = "../../../runtime/native_cpu/owners.rs"]
mod owners;

use owners::{Budget, Error, Scratch, ScratchScope, Stage, View};
use std::{cell::Cell, ptr};

const CELLS: usize = 65_536;
const BYTES: usize = CELLS * size_of::<i64>();
const SENTINEL: u64 = u64::MAX;

unsafe extern "C" {
    fn tessera_fn_0(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
}

struct Request<'scope> {
    budget: &'scope Budget,
    scope: ScratchScope<'scope>,
    outer: Option<Stage<i64>>,
    inner: Option<Scratch<'scope, i64>>,
    attempted_steps: usize,
    fail_step: Option<usize>,
    report_cleanup_error: bool,
    releases: Vec<usize>,
    cleanup_errors: Vec<usize>,
    copied: Option<View<i64>>,
}

// The fixture installs a pointer only for one synchronous, non-reentrant
// kernel invocation. Helpers borrow it exclusively until they return and do
// not retain scratch or callback addresses.
thread_local! {
    static ACTIVE: Cell<*mut ()> = const { Cell::new(ptr::null_mut()) };
}

fn request<R>(f: impl FnOnce(&mut Request<'_>) -> R) -> R {
    ACTIVE.with(|active| {
        let address = active.get();
        assert!(!address.is_null());
        // SAFETY: `run` installs a live, exclusive Request for this call.
        unsafe { f(&mut *address.cast::<Request<'_>>()) }
    })
}

fn attempt<T>(result: Result<T, Error>, slot: &mut Option<T>) -> u64 {
    assert!(slot.is_none());
    match result {
        Ok(value) => {
            *slot = Some(value);
            0
        }
        Err(Error::Allocation) => 1,
        Err(error) => panic!("unexpected allocation outcome: {error:?}"),
    }
}

fn publish_prefix(result: *mut u64, prefix: &mut [i64]) {
    assert_eq!(prefix.len(), 1);
    // SAFETY: The private object ABI provides two valid u64 result slots.
    unsafe {
        result.write(prefix.as_mut_ptr() as u64);
        result.add(1).write(1);
    }
}

fn check_prefix(args: *const u64, offset: usize, prefix: &mut [i64]) {
    // SAFETY: These helper signatures supply buffer words at this offset.
    unsafe {
        assert_eq!(args.add(offset).read(), prefix.as_mut_ptr() as u64);
        assert_eq!(args.add(offset + 1).read(), 1);
    }
}

#[unsafe(no_mangle)]
extern "C" fn try_outer_v1(_: *const u64, results: *mut u64, _: *mut u64) -> u32 {
    let failure = request(|req| {
        let stage = req.budget.stage(&[CELLS]).map(|mut stage| {
            stage.push(42).unwrap();
            stage
        });
        attempt(stage, &mut req.outer)
    });
    // SAFETY: The private object ABI provides one Boolean result word.
    unsafe { results.write(failure) };
    0
}

#[unsafe(no_mangle)]
extern "C" fn try_inner_v1(_: *const u64, results: *mut u64, _: *mut u64) -> u32 {
    let failure = request(|req| {
        let scratch = req.scope.stage(&[CELLS]).map(|mut scratch| {
            scratch.push(9).unwrap();
            scratch
        });
        attempt(scratch, &mut req.inner)
    });
    // SAFETY: The private object ABI provides one Boolean result word.
    unsafe { results.write(failure) };
    0
}

#[unsafe(no_mangle)]
extern "C" fn take_outer_v1(_: *const u64, results: *mut u64, _: *mut u64) -> u32 {
    request(|req| publish_prefix(results, req.outer.as_mut().unwrap().initialized_mut()));
    0
}

#[unsafe(no_mangle)]
extern "C" fn take_inner_v1(_: *const u64, results: *mut u64, _: *mut u64) -> u32 {
    request(|req| publish_prefix(results, req.inner.as_mut().unwrap().initialized_mut()));
    0
}

#[unsafe(no_mangle)]
extern "C" fn step_v1(args: *const u64, results: *mut u64, _: *mut u64) -> u32 {
    let failed = request(|req| {
        let outer = req.outer.as_mut().unwrap();
        let inner = req.inner.as_mut().unwrap();
        check_prefix(args, 0, outer.initialized_mut());
        check_prefix(args, 2, inner.initialized_mut());
        // Touch the live owners before a possible body failure. Only the
        // initialized prefix is made available as an SSA buffer.
        assert_eq!(outer.initialized_mut(), &[42]);
        inner.push(99).unwrap();
        let step = req.attempted_steps;
        req.attempted_steps += 1;
        if req.fail_step == Some(step) {
            return true;
        }
        if step == 1 {
            // Materialize an independent result while the scratch is live.
            let output = Budget::new(16).unwrap();
            let mut copy = output.stage(&[2]).unwrap();
            for &cell in inner.initialized_mut().iter() {
                copy.push(cell).unwrap();
            }
            req.copied = Some(copy.freeze().unwrap());
        }
        false
    });
    // SAFETY: The private object ABI provides one Boolean result word.
    unsafe { results.write(u64::from(failed)) };
    0
}

#[unsafe(no_mangle)]
extern "C" fn release_outer_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    request(|req| {
        assert!(req.inner.is_none(), "outer destroyed before inner");
        let mut outer = req.outer.take().unwrap();
        check_prefix(args, 0, outer.initialized_mut());
        drop(outer);
        req.releases.push(0);
        if req.report_cleanup_error {
            req.cleanup_errors.push(0);
        }
    });
    0
}

#[unsafe(no_mangle)]
extern "C" fn release_inner_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    request(|req| {
        assert!(req.outer.is_some(), "premature outer drop");
        let mut inner = req.inner.take().unwrap();
        assert_eq!(inner.initialized_mut(), &[9, 99]);
        check_prefix(args, 0, inner.initialized_mut());
        drop(inner);
        req.releases.push(req.attempted_steps);
        if req.report_cleanup_error && req.fail_step == req.attempted_steps.checked_sub(1) {
            req.cleanup_errors.push(req.attempted_steps);
        }
    });
    0
}

struct Outcome {
    result: Option<u64>,
    failure: Option<Failure>,
    releases: Vec<usize>,
    cleanup_errors: Vec<usize>,
    copied: Option<View<i64>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Kernel([u64; 3]),
    Cleanup(usize),
}

fn run(
    budget: &Budget,
    fail_allocation: Option<usize>,
    fail_step: Option<usize>,
    report_cleanup_error: bool,
) -> Outcome {
    if let Some(n) = fail_allocation {
        budget.fail_allocation_after(n);
    }
    let before = budget.usage();
    let outcome = budget.with_scratch(|scope| {
        let mut req = Request {
            budget,
            scope,
            outer: None,
            inner: None,
            attempted_steps: 0,
            fail_step,
            report_cleanup_error,
            releases: Vec::new(),
            cleanup_errors: Vec::new(),
            copied: None,
        };
        let mut output = SENTINEL;
        let mut failure = [SENTINEL; 3];
        let address = ptr::from_mut(&mut req).cast();
        ACTIVE.with(|active| assert!(active.replace(address).is_null()));
        // SAFETY: The fixture supplies disjoint, aligned word slots with
        // lifetimes covering the entire synchronous call.
        let status = unsafe { tessera_fn_0(ptr::null(), &mut output, failure.as_mut_ptr()) };
        ACTIVE.with(|active| active.set(ptr::null_mut()));
        assert!(
            req.outer.is_none() && req.inner.is_none(),
            "generated exit leaked"
        );
        assert_eq!(budget.usage().live_bytes, 0, "leak before scope teardown");
        assert!(status <= 1);
        if status == 1 {
            assert_eq!(output, SENTINEL, "failure wrote result words");
        } else {
            assert_eq!(failure, [SENTINEL; 3], "success wrote failure words");
        }
        // This fixture adapter collects secondary cleanup errors in encounter
        // order before publishing. A primary kernel failure remains intact.
        let primary = if status == 1 {
            Some(Failure::Kernel(failure))
        } else {
            req.cleanup_errors.first().copied().map(Failure::Cleanup)
        };
        let publish = primary.is_none();
        Outcome {
            result: publish.then_some(output),
            failure: primary,
            releases: req.releases,
            cleanup_errors: req.cleanup_errors,
            copied: req.copied.filter(|_| publish),
        }
    });
    let after = budget.usage();
    assert_eq!(
        after.allocations - before.allocations,
        outcome.releases.len()
    );
    assert_eq!(after.releases - before.releases, outcome.releases.len());
    outcome
}

fn main() {
    let budget = Budget::new(2 * BYTES).unwrap();
    for (allocation, step, record, releases) in [
        (Some(0), None, [0, 0, 0], &[0_usize; 0][..]),
        (Some(1), None, [1, 1, 0], &[0]),
        (Some(2), None, [1, 1, 1], &[1, 0]),
        (None, Some(0), [2, 1, 0], &[1, 0]),
        (None, Some(1), [2, 1, 1], &[1, 2, 0]),
    ] {
        let outcome = run(&budget, allocation, step, false);
        assert_eq!(outcome.failure, Some(Failure::Kernel(record)));
        assert_eq!(outcome.releases, releases);
        assert!(outcome.result.is_none() && outcome.copied.is_none());
    }
    let failed = run(&budget, None, Some(1), true);
    assert_eq!(failed.failure, Some(Failure::Kernel([2, 1, 1])));
    assert_eq!(failed.cleanup_errors, [2, 0]);
    let cleanup_only = run(&budget, None, None, true);
    assert_eq!(cleanup_only.failure, Some(Failure::Cleanup(0)));
    assert_eq!(cleanup_only.cleanup_errors, [0]);
    assert!(cleanup_only.result.is_none() && cleanup_only.copied.is_none());

    for _ in 0..100 {
        let failed = run(&budget, None, Some(1), false);
        assert_eq!(failed.releases, [1, 2, 0]);
        let success = run(&budget, None, None, false);
        assert_eq!(success.result, Some(42));
        assert_eq!(success.releases, [1, 2, 0]);
        assert_eq!(
            success.copied.unwrap().borrow().as_slice(),
            Some(&[9, 99][..])
        );
        assert_eq!(budget.usage().live_bytes, 0);
        assert_eq!(budget.usage().peak_bytes, 1_048_576);
    }
}
