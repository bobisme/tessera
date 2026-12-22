//! Read what a linked executable asks of its host, as its loader would.
//!
//! The dynamic table and its strings are found through the program headers.
//! Section headers can disagree with those, and a loader ignores them.
use object::{
    LittleEndian as LE,
    elf::{self, FileHeader64, ProgramHeader64},
    read::elf::{Dyn, FileHeader, ProgramHeader, SectionHeader},
};
use std::{collections::BTreeSet, ops::Range};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Executable {
    pub(super) interpreter: Option<String>,
    /// Direct dependencies only.
    pub(super) libraries: BTreeSet<String>,
}

/// Dynamic entries that change which code a program loads.
const UNSAFE: [(u32, &str); 6] = [
    (elf::DT_RPATH, "RPATH"),
    (elf::DT_RUNPATH, "RUNPATH"),
    (elf::DT_AUDIT, "AUDIT"),
    (elf::DT_DEPAUDIT, "DEPAUDIT"),
    (elf::DT_FILTER, "FILTER"),
    (elf::DT_AUXILIARY, "AUXILIARY"),
];

const ACCELERATORS: [&str; 9] = [
    "libcuda",
    "libcudart",
    "libcublas",
    "libcudnn",
    "libcufft",
    "libcurand",
    "libcusolver",
    "libcusparse",
    "libnv",
];

type Segment = ProgramHeader64<LE>;

/// The bytes `start..start + size`, if they are inside `length` bytes.
fn range(start: u64, size: u64, length: u64) -> Option<Range<u64>> {
    let end = start.checked_add(size)?;
    (end <= length).then_some(start..end)
}

fn bytes(data: &[u8], start: u64, size: u64) -> Option<&[u8]> {
    let range = range(start, size, data.len() as u64)?;
    data.get(range.start as usize..range.end as usize)
}

/// The text up to the first NUL.
fn text(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|&byte| byte == 0)?;
    std::str::from_utf8(&bytes[..end]).ok()
}

struct Segments<'a> {
    data: &'a [u8],
    load: Vec<&'a Segment>,
}

impl<'a> Segments<'a> {
    /// The file bytes that a program sees at an address.
    fn at(&self, address: u64, size: u64) -> Option<&'a [u8]> {
        self.load.iter().find_map(|segment| {
            let offset = address.checked_sub(segment.p_vaddr(LE))?;
            range(offset, size, segment.p_filesz(LE))?;
            bytes(self.data, segment.p_offset(LE).checked_add(offset)?, size)
        })
    }

    /// The contents of a segment that must also be loaded where it says.
    fn contents(&self, segment: &Segment, name: &str) -> Result<&'a [u8], String> {
        let (offset, size) = (segment.p_offset(LE), segment.p_filesz(LE));
        let contents = bytes(self.data, offset, size);
        contents
            .filter(|contents| {
                let loaded = self.at(segment.p_vaddr(LE), size);
                loaded.is_some_and(|loaded| std::ptr::eq(loaded, *contents))
            })
            .ok_or_else(|| format!("linked executable does not load its {name} segment"))
    }
}

fn single<'a>(
    found: &mut Option<&'a Segment>,
    next: &'a Segment,
    name: &str,
) -> Result<(), String> {
    match found.replace(next) {
        None => Ok(()),
        Some(_) => Err(format!(
            "linked executable has more than one {name} segment"
        )),
    }
}

pub(super) fn inspect(data: &[u8]) -> Result<Executable, String> {
    let target = || "linked executable has incompatible ELF type, entry or target".to_owned();
    let damaged = |error: object::Error| format!("linked executable is damaged: {error}");
    let header = FileHeader64::<LE>::parse(data).map_err(|_| target())?;
    // 64-bit, little endian, current version; an executable or shared object.
    if data.get(4..7) != Some(&[2, 1, 1])
        || !matches!(header.e_type(LE), elf::ET_EXEC | elf::ET_DYN)
        || header.e_machine(LE) != elf::EM_X86_64
        || header.e_version(LE) != u32::from(elf::EV_CURRENT)
        || header.e_entry(LE) == 0
        || header.e_phnum(LE) == 0
    {
        return Err(target());
    }

    let mut segments = Segments {
        data,
        load: Vec::new(),
    };
    let (mut interpreter, mut dynamic, mut stack) = (None, None, None);
    let mut loaded = 0;
    for segment in header.program_headers(LE, data).map_err(damaged)? {
        let invalid = |what| format!("linked executable has a segment {what}");
        let (address, size) = (segment.p_vaddr(LE), segment.p_filesz(LE));
        if bytes(data, segment.p_offset(LE), size).is_none() {
            return Err(invalid("outside the file"));
        }
        match segment.p_type(LE) {
            elf::PT_LOAD => {
                let memory = segment.p_memsz(LE);
                let end = address.checked_add(memory);
                let end = end.ok_or_else(|| invalid("outside the address space"))?;
                if size > memory {
                    return Err(invalid("larger than its memory"));
                }
                // The format requires ascending order, so this finds every
                // overlap and gives an address one meaning.
                if address < loaded {
                    return Err(invalid("that overlaps an earlier one"));
                }
                loaded = end;
                segments.load.push(segment);
            }
            elf::PT_INTERP => single(&mut interpreter, segment, "interpreter")?,
            elf::PT_DYNAMIC => single(&mut dynamic, segment, "dynamic")?,
            elf::PT_GNU_STACK => single(&mut stack, segment, "stack")?,
            _ => {}
        }
    }
    // A program loads without section headers, but a linker writes them last,
    // so a table or section outside the file means that the file is cut short.
    for section in header.sections(LE, data).map_err(damaged)?.iter() {
        section.data(LE, data).map_err(damaged)?;
    }
    // Without this segment the C library asks for an executable stack.
    if stack.is_none_or(|stack| stack.p_flags(LE) & elf::PF_X != 0) {
        return Err("linked executable does not refuse an executable stack".into());
    }

    let interpreter = interpreter
        .map(|segment| {
            let contents = segments.contents(segment, "interpreter")?;
            let path = text(contents).filter(|path| path.len() + 1 == contents.len());
            let path = path.ok_or("invalid ELF interpreter")?;
            // Its directory depends on the host, its name on the target.
            if !path.starts_with('/') || !path.ends_with("/ld-linux-x86-64.so.2") {
                return Err(format!("unexpected ELF interpreter {path:?}"));
            }
            Ok(path.to_owned())
        })
        .transpose()?;
    let libraries = match dynamic {
        Some(segment) => libraries(&segments, segments.contents(segment, "dynamic")?)?,
        None => BTreeSet::new(),
    };
    Ok(Executable {
        interpreter,
        libraries,
    })
}

fn libraries(segments: &Segments<'_>, table: &[u8]) -> Result<BTreeSet<String>, String> {
    let invalid = || "invalid ELF dynamic table".to_owned();
    let count = table.len() / size_of::<elf::Dyn64<LE>>();
    let (entries, rest) =
        object::slice_from_bytes::<elf::Dyn64<LE>>(table, count).map_err(|()| invalid())?;
    let end = entries.iter().position(|entry| entry.d_tag(LE) == 0);
    let entries = &entries[..end.filter(|_| rest.is_empty()).ok_or_else(invalid)?];
    let mut names = Vec::new();
    let (mut strings, mut strings_size) = (None, None);
    for entry in entries {
        let (tag, value) = (entry.d_tag(LE), entry.d_val(LE));
        if let Some((_, name)) = UNSAFE
            .iter()
            .find(|(unsafe_tag, _)| u64::from(*unsafe_tag) == tag)
        {
            return Err(format!("unsafe ELF dynamic entry: {name}"));
        }
        let repeated = match u32::try_from(tag) {
            Ok(elf::DT_NEEDED) => {
                names.push(value);
                None
            }
            Ok(elf::DT_STRTAB) => strings.replace(value),
            Ok(elf::DT_STRSZ) => strings_size.replace(value),
            _ => None,
        };
        if repeated.is_some() {
            return Err(invalid());
        }
    }
    if names.is_empty() {
        return Ok(BTreeSet::new());
    }
    let strings = strings
        .zip(strings_size)
        .and_then(|(address, size)| segments.at(address, size))
        .ok_or_else(invalid)?;
    let mut libraries = BTreeSet::new();
    for offset in names {
        let name = usize::try_from(offset).ok();
        let name = name.and_then(|offset| text(strings.get(offset..)?));
        let name = name
            .filter(|name| !name.is_empty())
            .ok_or("invalid ELF dependency")?;
        let lower = name.to_ascii_lowercase();
        if ACCELERATORS.iter().any(|prefix| lower.starts_with(prefix)) {
            return Err(format!("CPU artifact unexpectedly depends on {name}"));
        }
        libraries.insert(name.to_owned());
    }
    Ok(libraries)
}

/// The mold linker leaves its name in the comment section.
pub(super) fn linked_by_mold(data: &[u8]) -> bool {
    let comment = || {
        let header = FileHeader64::<LE>::parse(data).ok()?;
        let sections = header.sections(LE, data).ok()?;
        let (_, section) = sections.section_by_name(LE, b".comment")?;
        section.data(LE, data).ok()
    };
    comment().is_some_and(|text| {
        text.split(|&byte| byte == 0)
            .any(|s| s.starts_with(b"mold "))
    })
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[path = "native_link_elf_tests.rs"]
mod tests;
