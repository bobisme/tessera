#[allow(dead_code)] // Also built as a standalone module by the native runtime.
#[path = "../runtime/native_cpu/owners.rs"]
mod owners;

use owners::{Borrowed, Budget, ELEMENT_LIMIT, Error, Layout, View};
use std::ptr;
use tessera::array_view::ArrayView;

#[test]
fn canonical_abi_admission_and_internal_strides_follow_the_reference() {
    let values = [10i64, 20, 30, 40, 50, 60];
    let bytes = size_of_val(&values);
    for (offset, shape, strides) in [
        (0, &[2, 3][..], &[3, 1][..]),
        (1, &[2, 2], &[3, 1]),
        (0, &[3, 2], &[1, 3]),
        (1, &[2, 2], &[0, 0]),
        (4, &[], &[]),
        (6, &[3, 0, 2], &[0, 2, 1]),
    ] {
        let borrow = Borrowed::from_slice(&values, offset, shape, strides).unwrap();
        let oracle = ArrayView::from_owner(
            values.to_vec().into(),
            offset,
            strides.to_vec(),
            shape.to_vec(),
        )
        .unwrap();
        assert!(borrow.iter().eq(oracle.iter()));
        assert_eq!(borrow.as_slice(), oracle.as_slice());
        assert_eq!(borrow.get(borrow.layout().len()), None);
    }
    let canonical = unsafe { Borrowed::from_abi(values.as_ptr(), bytes, 1, &[3], &[1]) }.unwrap();
    assert_eq!(canonical.as_slice(), Some(&values[1..4]));
    let empty =
        unsafe { Borrowed::<i64>::from_abi(ptr::null(), 0, 0, &[3, 0, 2], &[0, 2, 1]) }.unwrap();
    assert_eq!(empty.as_slice(), Some([].as_slice()));
    assert_eq!(empty.slice(0, 1..3).unwrap().layout().offset(), 0);
    assert_eq!(empty.slice(0, 1..3).unwrap().layout().shape(), [2, 0, 2]);

    // These raw descriptors fail before constructing a payload reference.
    let bad = [
        (
            values.as_ptr(),
            bytes,
            0,
            &[3, 2][..],
            &[1, 3][..],
            Error::Noncanonical,
        ),
        (values.as_ptr(), bytes - 1, 0, &[1], &[1], Error::ByteSize),
        (
            values.as_ptr().cast::<u8>().wrapping_add(1).cast(),
            8,
            0,
            &[1],
            &[1],
            Error::Alignment,
        ),
        (ptr::null(), 8, 0, &[1], &[1], Error::Null),
        (values.as_ptr(), bytes, 6, &[], &[], Error::Bounds),
    ];
    for (data, bytes, offset, shape, strides, error) in bad {
        assert_eq!(
            unsafe { Borrowed::from_abi(data, bytes, offset, shape, strides) }.err(),
            Some(error),
        );
    }
    let wraps = ptr::without_provenance::<u8>(usize::MAX - 3);
    assert_eq!(
        unsafe { Borrowed::from_abi(wraps, 8, 0, &[1], &[1]) }.err(),
        Some(Error::Overflow)
    );

    assert_eq!(Layout::dense(&[1; 9]), Err(Error::Rank));
    assert_eq!(
        Layout::dense(&[0, ELEMENT_LIMIT + 1]),
        Err(Error::ElementLimit(ELEMENT_LIMIT + 1))
    );
    assert_eq!(Layout::dense(&[2, usize::MAX]), Err(Error::Overflow));
    assert_eq!(
        Layout::checked(6, 0, &[3], &[usize::MAX]),
        Err(Error::Overflow)
    );
    assert_eq!(Layout::checked(6, 7, &[0], &[1]), Err(Error::Bounds));
}

fn source(budget: &Budget) -> View<i64> {
    Borrowed::from_slice(&[10i64, 20, 30, 40, 50, 60], 0, &[2, 3], &[3, 1])
        .unwrap()
        .compact(budget)
        .unwrap()
}

#[test]
fn overlapping_slices_and_repeated_compact_charge_each_backing_once() {
    let budget = Budget::new(80).unwrap();
    let base = source(&budget);
    let left = base.slice(1, 0..2).unwrap();
    let right = base.slice(1, 1..3).unwrap();
    let captured = right.try_retain().unwrap();
    assert!(left.shares_storage(&right));
    assert_eq!(left.borrow().get(1), right.borrow().get(0));
    assert_eq!(right.borrow().as_slice(), None);
    assert_eq!(budget.usage().allocations, 1);
    assert_eq!(budget.usage().live_bytes, 48);
    assert!(left.try_into_stage().is_err());
    for _ in 0..10 {
        let copy = right.borrow().compact(&budget).unwrap();
        assert!(!right.shares_storage(&copy));
        assert_eq!(copy.borrow().as_slice(), Some([20, 30, 50, 60].as_slice()));
        assert_eq!(budget.usage().live_bytes, 80);
    }
    assert_eq!(budget.usage().peak_bytes, 80);
    assert_eq!(budget.usage().releases, 10);
    drop((base, right));
    assert_eq!(budget.usage().live_bytes, 48);
    let last = std::thread::spawn(move || captured.borrow().iter().copied().sum::<i64>());
    assert_eq!(last.join().unwrap(), 160);
    assert_eq!(budget.usage().live_bytes, 0);
    assert_eq!(budget.usage().allocations, budget.usage().releases);

    let escaped = source(&budget).slice(1, 1..2).unwrap();
    drop(budget);
    assert_eq!(
        escaped.borrow().iter().copied().collect::<Vec<_>>(),
        [20, 50]
    );
}

#[test]
fn quota_and_both_allocation_failures_unwind_before_result_publication() {
    let budget = Budget::new(79).unwrap();
    let base = source(&budget);
    let view = base.slice(1, 1..3).unwrap();
    let before = budget.usage();
    assert_eq!(
        view.borrow().compact(&budget).err(),
        Some(Error::Quota {
            observed: 80,
            permitted: 79
        }),
    );
    assert_eq!(budget.usage(), before);
    assert_eq!(
        budget.stage::<i64>(&[0, ELEMENT_LIMIT + 1]).err(),
        Some(Error::ElementLimit(ELEMENT_LIMIT + 1))
    );
    assert_eq!(budget.usage(), before);

    let budget = Budget::new(80).unwrap();
    let base = source(&budget);
    let view = base.slice(1, 1..3).unwrap();
    budget.fail_allocation_after(0);
    assert_eq!(
        view.borrow().compact(&budget).err(),
        Some(Error::Allocation)
    );
    assert_eq!(budget.usage().live_bytes, 48);
    assert_eq!(budget.usage().allocations, 1);
    budget.fail_allocation_after(1);
    assert_eq!(
        view.borrow().compact(&budget).err(),
        Some(Error::Allocation)
    );
    assert_eq!(budget.usage().live_bytes, 48);
    assert_eq!(budget.usage().allocations, 2);
    assert_eq!(budget.usage().releases, 1);
    assert_eq!(
        view.borrow().iter().copied().collect::<Vec<_>>(),
        [20, 30, 50, 60]
    );

    let mut stage = budget.stage::<i64>(&[2]).unwrap();
    stage.spare_mut()[0].write(7);
    unsafe { stage.commit_prefix(1) }.unwrap();
    assert_eq!(
        stage.freeze().err(),
        Some(Error::OutputLength {
            initialized: 1,
            expected: 2
        })
    );
    assert_eq!(budget.usage().live_bytes, 48);
    drop((base, view));
    assert_eq!(budget.usage().live_bytes, 0);
    assert_eq!(budget.usage().allocations, budget.usage().releases);
}

#[test]
fn full_last_use_can_reuse_its_charge_but_an_alias_or_partial_view_cannot() {
    let budget = Budget::new(48).unwrap();
    let base = source(&budget);
    let alias = base.slice(1, 0..2).unwrap();
    let base = base
        .try_into_stage()
        .err()
        .expect("alias keeps the owner shared");
    drop(alias);
    let partial = base.slice(0, 1..2).unwrap();
    drop(base);
    assert!(partial.try_into_stage().is_err());

    let base = source(&budget);
    let mut stage = base.try_into_stage().ok().expect("sole full owner");
    stage.initialized_mut()[0] += 1;
    assert_eq!(budget.usage().peak_bytes, 48);
    let result = stage.freeze().unwrap();
    assert_eq!(result.borrow().as_slice().unwrap()[0], 11);
    assert_eq!(budget.usage().allocations, 2);
    drop(result);
    assert_eq!(budget.usage().releases, 2);
}
