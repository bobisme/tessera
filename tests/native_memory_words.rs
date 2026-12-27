//! The scan for large Ints finds a word wherever a native program can keep one
//! (`runtime/native_cpu/memory_words_v1.rs`), and leaving out any kind of place
//! is noticed.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "../runtime/native_cpu/memory_words_v1.rs"]
#[allow(dead_code)]
mod memory_words_v1;
use corosensei::{Coroutine, CoroutineResult, stack::DefaultStack};
use memory_words_v1::{BAND, Notes, Omit, words_in_band};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    hint::black_box,
    process::Command,
    ptr,
};

/// The numbers are not constants, so that no other copy of the word exists.
/// Rust's test harness has more threads, so each case is a process of its own.
fn word(id: u32) -> u64 {
    BAND | u64::from(black_box(id) ^ 0x5a5a_0000)
}
const KEY: u32 = 0x5a5a_0000;

struct Found(Vec<(u32, usize)>);

fn scan(constants: bool, omit: Omit) -> Option<Found> {
    let hits = Notes::new(1 << 26)?;
    let mut count = 0;
    let seen = words_in_band(constants, &[&hits], omit, &mut |id, at| unsafe {
        hits.words().add(count * 2).write(u64::from(id));
        hits.words().add(count * 2 + 1).write(at as u64);
        count += 1;
    })?;
    assert_eq!(seen.hits, count);
    let list = unsafe { std::slice::from_raw_parts(hits.words(), count * 2) };
    Some(Found(list.chunks(2).map(|pair| (pair[0] as u32, pair[1] as usize)).collect()))
}

impl Found {
    /// Whether the word of `id` was found. `word` leaves it nowhere else.
    fn has(&self, id: u32) -> bool {
        self.0.iter().any(|&(found, _)| found == id ^ KEY)
    }

    fn at(&self, address: usize, id: u32) -> bool {
        self.0.contains(&(id ^ KEY, address))
    }
}

#[repr(align(8))]
struct Constant([u8; 16]);
/// A true value in the program's file, as in a table of constants.
static CONSTANT: Constant = Constant([7, 0, 0x5a, 0x5a, 0, 0, 0, 0x80, 1, 2, 3, 4, 5, 6, 7, 8]);
static mut WRITTEN: [u64; 2] = [1, 2];
static mut ZEROED: [u64; 4096] = [0; 4096];
thread_local! {
    static OWN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Hold a word only in a register that a call keeps, and run `call`.
#[inline(never)]
fn in_register<const N: usize>(id: u32, call: extern "C" fn(*mut Seen), out: &mut Seen) {
    let flipped = !word(id);
    // The word exists only inside, made from its complement.
    macro_rules! hold {
        ($register:literal) => {
            unsafe {
                std::arch::asm!(
                    concat!("push ", $register), concat!("mov ", $register, ", rsi"),
                    concat!("not ", $register),
                    "mov rax, rsp", "and rsp, -16", "push rax", "push rax", "call r11",
                    "pop rsp", concat!("pop ", $register),
                    inout("rsi") flipped => _, inout("r11") call => _, inout("rdi") ptr::from_mut(out) => _,
                    clobber_abi("C"),
                )
            }
        };
    }
    match N {
        0 => hold!("rbx"),
        1 => hold!("rbp"),
        2 => hold!("r12"),
        3 => hold!("r13"),
        4 => hold!("r14"),
        _ => hold!("r15"),
    }
}
#[derive(Default)]
struct Seen {
    found: Option<Found>,
    omit: Omit,
}
extern "C" fn scan_into(out: *mut Seen) {
    let out = unsafe { &mut *out };
    // Without registers, also without what the scan itself has saved of them.
    out.omit.above = if out.omit.registers { ptr::from_ref(out).addr() } else { 0 };
    out.found = scan(false, out.omit);
}

fn anonymous(bytes: usize, access: i32, more: i32) -> *mut u64 {
    let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | more;
    let at = unsafe { libc::mmap(ptr::null_mut(), bytes, access, flags, -1, 0) };
    assert_ne!(at, libc::MAP_FAILED);
    at.cast()
}
const BOTH: i32 = libc::PROT_READ | libc::PROT_WRITE;

/// Put a word into one kind of place and say whether the scan reports it.
fn place(name: &str, omit: Omit) -> bool {
    let id = 7;
    let find = |at: *const u64| {
        unsafe { at.cast_mut().write_volatile(word(id)) };
        let found = scan(false, omit).expect("a scan");
        black_box(unsafe { at.read_volatile() });
        found.at(at.addr(), id)
    };
    match name {
        "block" => find(Box::leak(Box::new(0u64))),
        "large block" => find(&raw mut vec![0u64; 1 << 20].leak()[777_777]),
        "last word of a large block" => {
            let block = vec![0u64; 1 << 20].leak();
            find(&raw mut block[(1 << 20) - 1])
        }
        "grown block" => {
            let mut words = vec![0u64; 100_000];
            words[99_999] = word(id);
            words.reserve_exact(3_000_000);
            let found = scan(false, omit).expect("a scan");
            found.at((&raw const words[99_999]).addr(), id)
        }
        "used again" => {
            drop(black_box(vec![1u64; 500]));
            find(&raw mut vec![0u64; 500].leak()[499])
        }
        // Slot 0 lies after the word that glibc keeps, so all offsets of 8 occur.
        "every offset of a page" => (0..512).all(|at| {
            let block = vec![0u64; 1024].leak();
            find(&raw mut block[at])
        }),
        "collections" => {
            let list: VecDeque<u64> = [1, word(1)].into();
            let map: BTreeMap<u64, u64> = [(word(2), word(3))].into();
            let hash: HashMap<u64, u64> = [(word(4), word(5))].into();
            let found = scan(false, omit).expect("a scan");
            black_box((&list, &map, &hash));
            (1..=5).all(|id| found.has(id))
        }
        "frame" => {
            let mut frame = [0u64; 32];
            find(&raw mut frame[17])
        }
        "register" => {
            let run = |hold: fn(u32, extern "C" fn(*mut Seen), &mut Seen)| {
                let mut out = Seen { found: None, omit };
                hold(9, scan_into, &mut out);
                out.found.expect("a scan").has(9)
            };
            run(in_register::<0>)
                & run(in_register::<1>)
                & run(in_register::<2>)
                & run(in_register::<3>)
                & run(in_register::<4>)
                & run(in_register::<5>)
        }
        "static" => find(unsafe { (&raw mut WRITTEN).cast::<u64>().add(1) }),
        "zeroed static" => find(unsafe { (&raw mut ZEROED).cast::<u64>().add(3000) }),
        "thread local" => {
            OWN.set(word(id));
            scan(false, omit).expect("a scan").has(id)
        }
        "constant" => {
            black_box(&CONSTANT);
            scan(true, omit).expect("a scan").at((&raw const CONSTANT).addr(), id)
        }
        // A suspended task: its frame, and a register that the switch saved.
        "stack of a task" => {
            let mut task = Coroutine::<(), (), bool>::with_stack(
                DefaultStack::new(1 << 20).unwrap(),
                move |yielder, ()| {
                    let frame = black_box([word(11), 3]);
                    let held = word(12);
                    yielder.suspend(());
                    black_box(&frame);
                    black_box(held) == word(12)
                },
            );
            assert!(matches!(task.resume(()), CoroutineResult::Yield(())));
            let found = scan(false, omit).expect("a scan");
            let good = matches!(task.resume(()), CoroutineResult::Return(true));
            good && found.has(11) && found.has(12)
        }
        // The scan runs on a task, and the word is on the process's stack.
        "stack below a task" => {
            let frame = black_box([word(13), 3]);
            let mut task = Coroutine::<(), (), Option<Found>>::with_stack(
                DefaultStack::new(1 << 20).unwrap(),
                move |_, ()| scan(false, omit),
            );
            let CoroutineResult::Return(found) = task.resume(()) else {
                return false;
            };
            black_box(&frame);
            found.expect("a scan").has(13)
        }
        // The mapping of recursive functions: large, mostly untouched, guarded.
        "sparse mapping" => {
            let at = anonymous(256 << 20, BOTH, libc::MAP_NORESERVE | libc::MAP_STACK);
            assert_eq!(unsafe { libc::mprotect(at.cast(), 1 << 20, libc::PROT_NONE) }, 0);
            find(unsafe { at.add((200 << 20) / 8) })
        }
        "swapped or dropped page" => {
            let at = anonymous(1 << 20, BOTH, 0);
            unsafe { at.write(word(id)) };
            // Asks the kernel to write it out. Without swap it stays.
            unsafe { libc::madvise(at.cast(), 1 << 20, libc::MADV_PAGEOUT) };
            scan(false, omit).expect("a scan").at(at.addr(), id)
        }
        "huge page" => {
            let at = anonymous(8 << 20, BOTH, 0);
            unsafe { libc::madvise(at.cast(), 8 << 20, libc::MADV_HUGEPAGE) };
            unsafe { ptr::write_bytes(at, 1, 1 << 20) };
            find(unsafe { at.add(700_001) })
        }
        "many mappings" => {
            // So many lines that the list needs several reads.
            let all: Vec<_> = (0..3000)
                .map(|n| anonymous(4096, if n % 2 == 0 { BOTH } else { libc::PROT_READ }, 0))
                .collect();
            for (n, at) in all.iter().step_by(2).enumerate() {
                unsafe { at.add(n % 512).write(word(n as u32 + 100)) };
            }
            let found = scan(false, omit).expect("a scan");
            (0..1500).all(|n| found.has(n + 100))
        }
        // What the scan must not report: its own notes, and what is below the
        // stack. A hit there only keeps an entry, but shows a wrong bound.
        "nothing" => !scan(false, omit).expect("a scan").has(0x77),
        _ => unreachable!("{name}"),
    }
}

/// Which places need what an omission leaves out.
const PLACES: [(&str, &str); 21] = [
    ("block", "brk"),
    ("large block", "anonymous"),
    ("last word of a large block", "anonymous"),
    ("grown block", "anonymous"),
    ("used again", "brk"),
    ("every offset of a page", "brk"),
    ("collections", "brk"),
    ("frame", "stack"),
    ("register", "registers"),
    ("static", "written"),
    // The end of the zeroed statics has no file behind it.
    ("zeroed static", "anonymous"),
    ("thread local", "anonymous"),
    ("constant", "constants"),
    ("stack of a task", "anonymous"),
    ("stack below a task", "stack"),
    ("sparse mapping", "anonymous"),
    ("swapped or dropped page", "anonymous"),
    ("huge page", "anonymous"),
    ("many mappings", "anonymous"),
    ("no list", ""),
    ("nothing", ""),
];

/// The harness of Rust runs tests in threads, and programs have one. So this has
/// its own: each case is a process.
fn main() {
    let Ok(name) = std::env::var("PLACE") else {
        let run = |omit: bool| -> Vec<&str> {
            let wrong = |&&(name, place): &&(&str, &str)| case(name, omit.then_some(place)) == omit;
            let used = PLACES.iter().filter(|(_, place)| !omit || !place.is_empty());
            used.filter(wrong).map(|(name, _)| *name).collect()
        };
        let (missed, kept) = (run(false), run(true));
        assert!(missed.is_empty(), "the scan missed {missed:?}");
        assert!(kept.is_empty(), "no omission was noticed for {kept:?}");
        println!("{} places found, and each omission was noticed", PLACES.len());
        return;
    };
    let omit = match std::env::var("OMIT").as_deref() {
        Ok("registers") => Omit { registers: true, ..Omit::default() },
        Ok(place) => Omit { place: Some(place.to_owned().leak()), ..Omit::default() },
        _ => Omit::default(),
    };
    if name == "no list" {
        // As in a program that its user may run, but not read.
        assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) }, 0);
        let refused = scan(false, omit).is_none() || unsafe { libc::geteuid() } == 0;
        println!("found {refused}");
        return;
    }
    println!("found {}", place(&name, omit));
}

fn case(name: &str, omit: Option<&str>) -> bool {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.env("PLACE", name);
    if let Some(omit) = omit {
        command.env("OMIT", omit);
    }
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {text}{errors}");
    text.contains("found true")
}
