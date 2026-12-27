//! Every word of the process that could stand for a large Int.
//!
//! A large Int is a word in the *band*, the lowest 2^32 of the 64-bit words. Words
//! are copied freely, so nothing counts them. This finds them instead: it
//! reads all memory that the program can write, as the kernel lists it, and the
//! registers that a call keeps. So it needs to know no stack, block or static
//! of the runtime by name, and none can be forgotten.
//!
//! It rests on four facts, each with a test:
//! - The process has one thread, so nothing changes meanwhile.
//! - An Int lies in memory as one aligned word. Nothing packs or splits it
//!   while the scan can run.
//! - All writable memory is in `/proc/self/maps`.
//! - A page that `/proc/self/pagemap` calls neither present nor swapped is zero,
//!   if no file is behind it.
//!
//! If the kernel does not answer, there is no result. The caller must then free
//! nothing, and must not begin to use the band.
use std::{
    ffi::{c_char, c_int, c_void},
    ptr,
};

pub(super) const BAND: u64 = 1 << 63;

unsafe extern "C" {
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn read(file: c_int, to: *mut c_void, bytes: usize) -> isize;
    fn pread(file: c_int, to: *mut c_void, bytes: usize, at: i64) -> isize;
    fn close(file: c_int) -> c_int;
    fn mmap(at: *mut c_void, size: usize, access: c_int, flags: c_int, file: c_int, from: i64) -> *mut c_void;
    fn munmap(at: *mut c_void, size: usize) -> c_int;
}
const CLOSE_ON_EXEC: c_int = 0o2000000;
const PAGE: usize = 4096;

/// Private memory that the scan passes over, because it holds the scan's own
/// notes. Only touched pages use memory.
pub(super) struct Notes {
    at: *mut u8,
    bytes: usize,
}

impl Notes {
    pub(super) fn new(bytes: usize) -> Option<Self> {
        // Private, anonymous, without a reservation.
        let at = unsafe { mmap(ptr::null_mut(), bytes, 1 | 2, 0x02 | 0x20 | 0x4000, -1, 0) };
        (at.addr() != usize::MAX).then_some(Self { at: at.cast(), bytes })
    }

    pub(super) fn words(&self) -> *mut u64 {
        self.at.cast()
    }

    fn range(&self) -> (usize, usize) {
        (self.at.addr(), self.at.addr() + self.bytes)
    }
}

impl Drop for Notes {
    fn drop(&mut self) {
        unsafe { munmap(self.at.cast(), self.bytes) };
    }
}

/// A file that closes itself. Reads go on after a signal.
struct File(c_int);

impl File {
    fn open(path: &std::ffi::CStr) -> Option<Self> {
        let file = unsafe { open(path.as_ptr(), CLOSE_ON_EXEC) };
        (file >= 0).then_some(Self(file))
    }

    /// Up to `bytes` bytes, from `from` or where the last read ended.
    fn read(&self, to: *mut u8, bytes: usize, from: Option<usize>) -> Option<usize> {
        loop {
            let got = match from {
                Some(from) => unsafe { pread(self.0, to.cast(), bytes, from as i64) },
                None => unsafe { read(self.0, to.cast(), bytes) },
            };
            if got >= 0 {
                return Some(got as usize);
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return None;
            }
        }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        unsafe { close(self.0) };
    }
}

/// What a scan leaves out. Only tests leave something out, to see that each
/// place matters.
#[derive(Clone, Copy, Default)]
pub(super) struct Omit {
    pub(super) registers: bool,
    /// Begin at this address on the current stack.
    pub(super) above: usize,
    /// A mapping that begins with this name, or `anonymous`, `brk`, `file`.
    pub(super) place: Option<&'static str>,
}

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Seen {
    pub(super) regions: usize,
    pub(super) bytes: usize,
    pub(super) hits: usize,
}

/// Bytes of the notes that a scan uses itself: the text of the maps, then the
/// words about pages.
const LINES: usize = 64 << 10;
const PAGES: usize = 4096;
const OWN: usize = LINES + PAGES * 8;

/// Report every aligned word in the band, with its address. `constants` also
/// reads what the program can only read, which matters for true values.
/// `hit` must not allocate. `others` are the caller's notes, which are passed
/// over. `None` if the kernel does not say everything.
#[inline(never)]
pub(super) fn words_in_band(
    constants: bool,
    others: &[&Notes],
    omit: Omit,
    hit: &mut dyn FnMut(u32, usize),
) -> Option<Seen> {
    // What the caller keeps in registers over this call. Rust can use them from
    // here on, and would save them somewhere on this stack, or not at all.
    let mut kept = [0u64; 6];
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!(
            "mov [{at}], rbx", "mov [{at} + 8], rbp", "mov [{at} + 16], r12",
            "mov [{at} + 24], r13", "mov [{at} + 32], r14", "mov [{at} + 40], r15",
            at = in(reg) kept.as_mut_ptr(), options(nostack, preserves_flags),
        );
    }
    let mut seen = Seen::default();
    if !omit.registers {
        for word in &kept {
            if word >> 32 == BAND >> 32 {
                seen.hits += 1;
                hit(*word as u32, 0);
            }
        }
    }
    kept.fill(0);
    std::hint::black_box(&kept);
    let own = Notes::new(OWN)?;
    let mut scan = Scan {
        memory: File::open(c"/proc/self/mem")?,
        pages: File::open(c"/proc/self/pagemap"),
        own: &own,
        others,
        constants,
        omit,
        here: 0,
        program: 0,
        seen,
        hit,
    };
    scan.all()?;
    Some(scan.seen)
}

struct Scan<'a> {
    /// Without it, every page is read.
    pages: Option<File>,
    /// To ask whether a page can be read.
    memory: File,
    own: &'a Notes,
    others: &'a [&'a Notes],
    constants: bool,
    omit: Omit,
    /// An address in the frame of this scan. Below it, its stack is not in use.
    here: usize,
    /// The inode of the program's own file.
    program: u64,
    seen: Seen,
    hit: &'a mut dyn FnMut(u32, usize),
}

/// One line of the maps.
struct Region<'a> {
    start: usize,
    end: usize,
    access: &'a [u8],
    inode: u64,
    name: &'a [u8],
}

impl<'a> Region<'a> {
    fn parse(line: &'a [u8]) -> Option<Self> {
        let mut fields = line.splitn(6, |&byte| byte == b' ');
        let mut range = fields.next()?.split(|&byte| byte == b'-').map(|text| number(text, 16));
        let (start, end) = (range.next()??, range.next()??);
        let access = fields.next()?;
        let inode = number(fields.nth(2)?, 10)? as u64;
        let name = fields.next().unwrap_or_default().trim_ascii_start();
        (access.len() == 4 && start < end).then_some(Self { start, end, access, inode, name })
    }
}

fn number(text: &[u8], base: usize) -> Option<usize> {
    text.iter().try_fold(0usize, |n, &byte| {
        let digit = (byte as char).to_digit(base as u32)? as usize;
        n.checked_mul(base)?.checked_add(digit)
    })
}

impl Scan<'_> {
    #[inline(never)]
    fn all(&mut self) -> Option<()> {
        let here = 0u64;
        self.here = (&raw const here).addr().max(self.omit.above);
        let maps = File::open(c"/proc/self/maps")?;
        let text = self.own.at;
        let (mut held, mut found_here) = (0, false);
        loop {
            // The list stays the same meanwhile, because nothing maps memory.
            let got = maps.read(unsafe { text.add(held) }, LINES - held, None)?;
            held += got;
            let mut from = 0;
            loop {
                let left = unsafe { std::slice::from_raw_parts(text.add(from), held - from) };
                let Some(end) = left.iter().position(|&byte| byte == b'\n') else {
                    break;
                };
                let region = Region::parse(&left[..end])?;
                found_here |= (region.start..region.end).contains(&self.here);
                self.region(&region)?;
                from += end + 1;
            }
            if got == 0 {
                // All lines were whole, and the list was about this process.
                return (from == held && found_here).then_some(());
            }
            if from == 0 && held == LINES {
                return None;
            }
            unsafe { ptr::copy(text.add(from), text, held - from) };
            held -= from;
        }
    }

    fn region(&mut self, region: &Region<'_>) -> Option<()> {
        // The program's file comes first, as its headers.
        let named = region.name.starts_with(b"/");
        if self.program == 0 && named {
            self.program = region.inode;
        }
        if region.name.starts_with(b"[v") || region.access[0] != b'r' {
            return Some(());
        }
        let writable = region.access[1] == b'w';
        let constant = self.constants && region.access[2] != b'x' && named && region.inode == self.program;
        if !writable && !constant {
            return Some(());
        }
        if self.omitted(region, named) {
            return Some(());
        }
        let mut start = region.start;
        // Below the pointer, the stack of the process is not in use. The kernel
        // can join any other stack with a mapping below it, so it is read whole.
        if region.name == b"[stack]" && (region.start..region.end).contains(&self.here) {
            start = self.here & !7;
        }
        // Cut out the notes. They are whole mappings, but the kernel can join
        // them with a neighbor.
        loop {
            let own = std::iter::once(self.own).chain(self.others.iter().copied());
            let next = own.map(Notes::range).filter(|&(_, end)| end > start).min();
            let Some((from, end)) = next.filter(|&(from, _)| from < region.end) else {
                break;
            };
            self.part(start, from.max(start), named)?;
            start = end;
        }
        self.seen.regions += 1;
        self.part(start, region.end, named)
    }

    fn omitted(&self, region: &Region<'_>, named: bool) -> bool {
        let Some(place) = self.omit.place else {
            return false;
        };
        let stack = (region.start..region.end).contains(&self.here);
        match place {
            "here" => stack,
            "stack" => region.name == b"[stack]",
            "brk" => region.name == b"[heap]",
            "anonymous" => region.name.is_empty() && !stack,
            "written" => named && region.access[1] == b'w',
            "constants" => named && region.access[1] != b'w',
            _ => false,
        }
    }

    /// Read the touched pages of `start..end`.
    fn part(&mut self, mut start: usize, end: usize, file: bool) -> Option<()> {
        // An untouched page of a file is not zero.
        if file {
            self.words(start, end);
            return Some(());
        }
        if self.pages.is_none() {
            self.unsure(start, end);
            return Some(());
        }
        let list = unsafe { self.own.at.add(LINES) }.cast::<u64>();
        while start < end {
            let first = start / PAGE;
            let count = (end.div_ceil(PAGE) - first).min(PAGES);
            let pages = self.pages.as_ref().expect("checked above");
            if pages.read(list.cast(), count * 8, Some(first * 8)) != Some(count * 8) {
                self.pages = None;
                self.unsure(start, end);
                return Some(());
            }
            // Present, or swapped. The kernel also calls a guard page swapped.
            let present = |at| unsafe { list.add(at).read() } >> 63 != 0;
            let touched = |at| unsafe { list.add(at).read() } >> 62 != 0;
            let mut at = 0;
            while at < count {
                let from = at;
                while at < count && present(at) {
                    at += 1;
                }
                let place = |at: usize| ((first + at) * PAGE).max(start).min(end);
                if at > from {
                    self.words(place(from), place(at));
                } else {
                    if touched(at) {
                        self.unsure(place(at), place(at + 1));
                    }
                    at += 1;
                }
            }
            start = ((first + count) * PAGE).min(end);
        }
        Some(())
    }

    /// Read the pages that the program itself can read. No Int is in others.
    fn unsure(&mut self, start: usize, end: usize) {
        let mut at = start;
        while at < end {
            let next = (at / PAGE + 1) * PAGE;
            let mut byte = 0u8;
            if self.memory.read(&mut byte, 1, Some(at)) == Some(1) {
                self.words(at, next.min(end));
            }
            at = next;
        }
    }

    /// `start` and `end` are aligned to words.
    fn words(&mut self, start: usize, end: usize) {
        self.seen.bytes += end.saturating_sub(start);
        let mut at = start;
        #[cfg(target_arch = "x86_64")]
        unsafe {
            use std::arch::x86_64::*;
            if at < end && at % 16 != 0 {
                self.word(at);
                at += 8;
            }
            let band = _mm_set1_epi32((BAND >> 32) as i32);
            while at + 64 <= end {
                let from = at as *const __m128i;
                // The upper halves of two words each.
                let [a, b, c, d] = [0, 1, 2, 3].map(|i| _mm_load_si128(from.add(i)));
                let low = _mm_shuffle_ps::<0b11_01_11_01>(_mm_castsi128_ps(a), _mm_castsi128_ps(b));
                let high = _mm_shuffle_ps::<0b11_01_11_01>(_mm_castsi128_ps(c), _mm_castsi128_ps(d));
                let low = _mm_cmpeq_epi32(_mm_castps_si128(low), band);
                let high = _mm_cmpeq_epi32(_mm_castps_si128(high), band);
                if _mm_movemask_epi8(_mm_or_si128(low, high)) != 0 {
                    for i in 0..8 {
                        self.word(at + i * 8);
                    }
                }
                at += 64;
            }
        }
        while at < end {
            self.word(at);
            at += 8;
        }
    }

    #[inline]
    fn word(&mut self, at: usize) {
        let word = unsafe { (at as *const u64).read_volatile() };
        if word >> 32 == BAND >> 32 {
            self.seen.hits += 1;
            (self.hit)(word as u32, at);
        }
    }
}
