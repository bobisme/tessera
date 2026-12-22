//! The runtime's owners of raw bytes, under an allocator that checks each
//! release and resize against the layout that was allocated.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    ptr,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

#[allow(dead_code)]
#[path = "../runtime/native_cpu/bytes_v1.rs"]
mod bytes_v1;
/// Counts the text that the decoder makes. This test needs no count.
mod utf8_v1 {
    pub mod accounting {
        pub fn acquire(_: usize) {}
        pub fn grow(_: usize) {}
        pub fn deny() -> bool {
            false
        }
    }
}
use bytes_v1::{nc_bytes_copy_v1, nc_bytes_extend_v1, nc_bytes_release_v1, take};

const HEADER: usize = 16;

/// Keeps the size of each allocation in front of it.
struct Checked;

static MOVES: AtomicUsize = AtomicUsize::new(0);

/// `None` for an alignment that bytes never need.
fn padded(layout: Layout) -> Option<Layout> {
    (layout.align() <= HEADER)
        .then(|| Layout::from_size_align(layout.size() + HEADER, HEADER).unwrap())
}

unsafe impl GlobalAlloc for Checked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(padded) = padded(layout) else {
            return unsafe { System.alloc(layout) };
        };
        unsafe {
            let start = System.alloc(padded);
            start.cast::<usize>().write(layout.size());
            start.add(HEADER)
        }
    }

    unsafe fn dealloc(&self, address: *mut u8, layout: Layout) {
        let Some(padded) = padded(layout) else {
            return unsafe { System.dealloc(address, layout) };
        };
        unsafe {
            let start = address.sub(HEADER);
            if start.cast::<usize>().read() != layout.size() {
                std::process::abort();
            }
            System.dealloc(start, padded);
        }
    }

    unsafe fn realloc(&self, address: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        MOVES.fetch_add(1, Relaxed);
        unsafe {
            let new = self.alloc(Layout::from_size_align(size, layout.align()).unwrap());
            ptr::copy_nonoverlapping(address, new, size.min(layout.size()));
            self.dealloc(address, layout);
            new
        }
    }
}

#[global_allocator]
static ALLOCATOR: Checked = Checked;

fn view(words: &[u64]) -> &[u8] {
    if words[1] == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(words[0] as *const u8, words[1] as usize) }
}

fn extend(owner: [u64; 2], part: &[u8]) -> [u64; 2] {
    let [address, len] = owner;
    let args = [address, len, part.as_ptr() as u64, part.len() as u64];
    let mut out = [0; 3];
    unsafe { nc_bytes_extend_v1(args.as_ptr(), out.as_mut_ptr(), ptr::null_mut()) };
    assert_eq!(out[2], 0);
    [out[0], out[1]]
}

fn copy(owner: [u64; 2]) -> [u64; 2] {
    let mut out = [0; 3];
    unsafe { nc_bytes_copy_v1(owner.as_ptr(), out.as_mut_ptr(), ptr::null_mut()) };
    assert_eq!(out[2], 0);
    [out[0], out[1]]
}

fn release(owner: [u64; 2]) {
    unsafe { nc_bytes_release_v1(owner.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
}

// One test, because the count of moves is shared.
#[test]
fn owners_keep_their_layout_and_grow_in_place() {
    for len in (0..200).chain([1000, 4095, 4096, 4097, 65_536, 65_537]) {
        let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
        // A vector may hold more than it uses, or nothing at all.
        for spare in [0, 1, 100] {
            let mut vector = Vec::with_capacity(len + spare);
            vector.extend_from_slice(&bytes);
            let owner = take(vector).unwrap();
            let other = copy(owner);
            for part in [0, 1, 31, 500] {
                let grown = extend(copy(owner), &bytes[..part.min(len)]);
                assert_eq!(view(&grown), [&bytes[..], &bytes[..part.min(len)]].concat());
                release(grown);
            }
            release(owner);
            assert_eq!(view(&other), bytes);
            release(other);
        }
    }

    let before = MOVES.load(Relaxed);
    let mut owner = [0, 0];
    for at in 0..1_000_000 {
        owner = extend(owner, &[at as u8]);
    }
    assert!((0..1_000_000).all(|at| view(&owner)[at] == at as u8));
    release(owner);
    let moves = MOVES.load(Relaxed) - before;
    assert!(moves < 100, "{moves} moves for a million appends");
}
