use std::{ops::Range, sync::Arc};
use tessera::array_view::{ArrayView, ViewError, validate_layout};

#[test]
fn checked_layouts_cover_scalar_broadcast_bounds_and_overflow() {
    assert_eq!(validate_layout(6, 0, &[2, 3], &[3, 1]), Ok(()));
    assert_eq!(
        validate_layout(5, 0, &[2, 3], &[3, 1]),
        Err(ViewError::Bounds)
    );
    let owner = Arc::new(vec![10, 20, 30, 40]);
    let view = |at, strides, shape| ArrayView::from_owner(owner.clone(), at, strides, shape);
    assert_eq!(view(2, vec![], vec![]).unwrap().get(0), Some(&30));
    let repeated = view(2, vec![0], vec![3]).unwrap();
    assert_eq!(repeated.iter().copied().collect::<Vec<_>>(), [30; 3]);
    assert_eq!(repeated.as_slice(), None);
    assert_eq!(repeated.get(3), None);
    assert_eq!(view(0, vec![], vec![1]).unwrap_err(), ViewError::Rank);
    assert_eq!(view(4, vec![], vec![]).unwrap_err(), ViewError::Bounds);
    assert_eq!(view(2, vec![2], vec![2]).unwrap_err(), ViewError::Bounds);
    assert_eq!(
        view(0, vec![usize::MAX], vec![3]).unwrap_err(),
        ViewError::Overflow
    );
    assert_eq!(
        view(1, vec![usize::MAX], vec![2]).unwrap_err(),
        ViewError::Overflow
    );
    assert_eq!(
        view(0, vec![0, 0], vec![2, usize::MAX]).unwrap_err(),
        ViewError::Overflow
    );
    assert_eq!(
        view(0, vec![0, 0], vec![0, 16_777_217]).unwrap_err(),
        ViewError::ElementLimit(16_777_217)
    );
    assert_eq!(
        ArrayView::<i32>::from_vec(vec![2], vec![1]).unwrap_err(),
        ViewError::ShapeLength
    );

    let empty = view(4, vec![usize::MAX; 2], vec![3, 0]).unwrap();
    assert_eq!(empty.as_slice(), Some([].as_slice()));
    assert_eq!(empty.get(0), None);
    assert!(empty.slice(0, 1..3).unwrap().is_empty());
    assert_eq!(empty.swap_axes(0, 1).unwrap().shape(), [0, 3]);
    assert_eq!(view(5, vec![0], vec![0]).unwrap_err(), ViewError::Bounds);
    assert_eq!(empty.slice(2, 0..0).unwrap_err(), ViewError::Axis);
    assert_eq!(empty.slice(0, 0..4).unwrap_err(), ViewError::Slice);
    assert_eq!(
        empty.slice(0, Range { start: 2, end: 1 }).unwrap_err(),
        ViewError::Slice
    );
    assert_eq!(
        empty.reshape(vec![1]).unwrap_err(),
        ViewError::ReshapeLength
    );
}

#[test]
fn dense_slices_reshape_in_place_but_transposes_copy_logical_values() {
    let original = ArrayView::from_vec(vec![3, 4], (0..12).collect()).unwrap();
    let slice = original.slice(0, 1..3).unwrap();
    assert_eq!(slice.base_offset(), 4);
    assert_eq!(slice.strides(), [4, 1]);
    assert_eq!(slice.backing().len(), 12);
    let dense = slice.reshape(vec![8]).unwrap();
    assert!(original.shares_storage(&dense));
    assert_eq!(dense.as_slice().unwrap(), [4, 5, 6, 7, 8, 9, 10, 11]);
    let transposed = slice.swap_axes(0, 1).unwrap();
    assert!(slice.shares_storage(&transposed));
    assert!(transposed.reshape_view(vec![8]).unwrap().is_none());
    let packed = transposed.reshape(vec![8]).unwrap();
    assert!(!packed.shares_storage(&original));
    assert_eq!(packed.as_slice().unwrap(), [4, 8, 5, 9, 6, 10, 7, 11]);
}

#[test]
fn captures_and_pending_reads_keep_storage_alive_until_the_last_holder() {
    let owner = Arc::new(vec![7; 1024]);
    let weak = Arc::downgrade(&owner);
    let original = ArrayView::from_owner(owner, 0, vec![1], vec![1024]).unwrap();
    let slice = original.slice(0, 9..11).unwrap();
    let snapshot = slice.clone();
    let pending = slice.clone();
    let capture = move || slice.get(1).copied();
    let compact = snapshot.compact().unwrap();
    assert!(!compact.shares_storage(&snapshot));
    assert_eq!(compact.backing(), [7, 7]);
    drop((original, snapshot));
    assert_eq!(capture(), Some(7));
    drop(capture);
    assert!(weak.upgrade().is_some());
    // Transfer the pending read after every other original view has gone.
    assert_eq!(
        std::thread::spawn(move || pending.get(0).copied())
            .join()
            .unwrap(),
        Some(7)
    );
    assert!(weak.upgrade().is_none());
    assert_eq!(compact.get(1), Some(&7));
}
