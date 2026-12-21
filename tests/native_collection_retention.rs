#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "../runtime/native_cpu/utf8_v1.rs"]
mod runtime;

#[test]
fn extracted_utf8_view_is_copied_before_the_input_can_die() {
    // This is the existing narrow UTF-8 adapter, not general Seq/Map support.
    // Each test has its own accounting thread.
    let mut source = "a😀z".as_bytes().to_vec();
    let mut view = [0; 3];
    let args = [source.as_ptr() as u64, source.len() as u64, 1, 2, 0];
    assert_eq!(
        unsafe {
            runtime::nc_utf8_slice_v1(args.as_ptr(), view.as_mut_ptr(), std::ptr::null_mut())
        },
        0
    );
    assert_eq!(view[1..], [4, 0]);
    assert_eq!(runtime::accounting::bytes(), (0, 0));
    let mut owner = [0; 3];
    assert_eq!(
        unsafe {
            runtime::nc_utf8_copy_v1(view.as_ptr(), owner.as_mut_ptr(), std::ptr::null_mut())
        },
        0
    );
    assert_eq!(owner[1..], [4, 0]);
    assert_eq!(runtime::accounting::counts(), (1, 0));
    assert_eq!(runtime::accounting::bytes(), (4, 4));
    source.fill(0);
    drop(source);
    assert_eq!(
        unsafe { std::slice::from_raw_parts(owner[0] as *const u8, owner[1] as usize) },
        "😀".as_bytes()
    );
    assert_eq!(
        unsafe {
            runtime::nc_utf8_release_v1(owner.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut())
        },
        0
    );
    assert_eq!(runtime::accounting::counts(), (1, 1));
    assert_eq!(runtime::accounting::release_calls(), 1);
    assert_eq!(runtime::accounting::bytes(), (0, 4));
}
