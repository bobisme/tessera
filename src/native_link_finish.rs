//! Finish an executable without a linker (bn-2gbg).
//!
//! A distribution links each launcher once, with a normal toolchain, into an
//! *image*: a complete position-independent executable that lacks only the
//! program (`runtime/native_cpu/build_images.rs`). A build appends the
//! program's code and constants as two segments and connects both sides:
//!
//! - the image calls the program through *openings*, jumps whose targets are
//!   filled in here;
//! - it finds the program's constants through imports, whose relocations are
//!   given the address that is now known;
//! - the program calls the runtime, and the C library through the image's
//!   `tessera_import_*` functions.
//!
//! An image has every function of the runtime. Those that only some programs
//! use lie in *pieces*, sections whose names say which groups of functions need
//! them (`runtime/native_cpu/build_pieces.rs`). A build leaves out the pieces that
//! its program does not need, in whole pages. Addresses stay as they are, so such a
//! file has gaps, and no page inside them is mapped. What follows a gap keeps its
//! place within a page. So it can share a page of the file with what lies before
//! the gap, and has it in memory at two addresses.
//!
//! Constants with addresses in them are different. The loader fills those in and
//! then protects the whole region with one call, which fails if something in it is
//! not mapped. So a gap there is memory that has zeros and is not in the file. The
//! relocations of such a piece go too. One that stays and points into a part that
//! the program leaves out is an error.
//!
//! Unless a build asks for them, the unwinding tables of the runtime and the names
//! of its inner functions go too. Only debuggers and profilers read them: a panic
//! aborts, and nothing else walks a stack. Then neighbouring pieces are also one
//! section, because their headers and names were larger than some pieces.
//!
//! Only what Tessera's own emitters write is accepted. Everything else, such
//! as writable data or constructors, is an error, never a different program.
use crate::native_ssa::launcher::wire::{self, Form};
use object::{
    LittleEndian as LE,
    elf::{
        self, Dyn64, FileHeader64, ProgramHeader64, Rela64, SectionHeader64, Sym64, Vernaux,
        Verneed,
    },
    endian::{U16, U32, U64},
    pod::{Pod, bytes_of, from_bytes, slice_from_bytes},
    read::elf::{Dyn, FileHeader, ProgramHeader, Rela, SectionHeader, Sym},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

type Result<T> = std::result::Result<T, String>;
type Section = SectionHeader64<LE>;
type Symbol = Sym64<LE>;

/// The oldest glibc that finished programs run on. An image that needs a newer
/// one is refused when the distribution is made.
pub const OLDEST_GLIBC: (u32, u32) = (2, 34);
/// The newest interface of libgcc_s that an image may need: GCC 4.2, of 2007.
const NEWEST_LIBGCC: (u32, u32) = (4, 2);

/// The stand-in for the program when an image is linked. It is never shipped.
const STUB: &[u8] = b"libtessera_app.so";
const MATH: &[u8] = b"libm.so.6";
/// An image reaches the C library for a program through `PREFIX` + name.
const PREFIX: &[u8] = b"tessera_import_";
const IMPORTS: [&[u8]; 8] = [
    b"memcpy", b"memmove", b"memset", b"memcmp", b"bcmp", b"exp", b"expf", b"hypot",
];
/// The imports from libm, which other programs do not load.
pub(super) const MATH_IMPORTS: [&[u8]; 3] = [b"exp", b"expf", b"hypot"];
/// The forms of a launcher, one of which a program names.
const FORM: &[u8] = b"tessera_launcher_form_";
/// Functions of the program that an image can call.
const OPENINGS: [&[u8]; 2] = [b"tessera_launcher_entry_v1", b"tessera_task_entry_v1"];
/// The groups of each function: `NAME HEX` lines.
const FUNCTIONS: &[u8] = b".tessera.functions";
/// A piece: `PREFIX` + kind + `.` + the groups that need it, in hex.
const PIECE: &[u8] = b"tessera.";
/// An image for tests has this section. What a program does not need then stays in
/// the file, filled with [`FILL`], so that a use of it shows. Zeros could pass for
/// an empty text.
const FILLED: &[u8] = b".tessera.filled";
/// No address, no length and no number that a test expects. Code gets `int3`.
const FILL: [u8; 2] = [0xa5, 0xcc];
/// Notes that only reserve program headers.
const SPARE: &[u8] = b".note.tessera.";
/// Unwinding tables, which lie side by side.
const TABLES: [&[u8]; 4] = [
    b".eh_frame_hdr",
    b".eh_frame",
    b".sframe",
    b".gcc_except_table",
];
/// `jmp rel32` before its target is known.
const OPENING: [u8; 5] = [0xe9, 0, 0, 0, 0];

/// LLVM's list of symbols whose address matters. It is a hint for linkers.
const SHT_LLVM_ADDRSIG: u32 = 0x6fff_4c03;

const PAGE: u64 = 4096;
/// Far above any real size, so that sums of checked sizes cannot overflow.
const LIMIT: u64 = 1 << 30;

/// What a program consists of. It has no writable data.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Constants,
    Code,
}

impl Part {
    fn name(self) -> &'static [u8] {
        match self {
            Self::Constants => b".rodata.program",
            Self::Code => b".text.program",
        }
    }

    fn flags(self) -> (u32, u32) {
        match self {
            Self::Constants => (elf::PF_R, elf::SHF_ALLOC),
            Self::Code => (elf::PF_R | elf::PF_X, elf::SHF_ALLOC | elf::SHF_EXECINSTR),
        }
    }
}

fn text(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

fn bad_image(what: impl std::fmt::Display) -> String {
    format!("invalid launcher image: {what}")
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) -> Result<()> {
    let place = at
        .checked_add(value.len())
        .and_then(|end| bytes.get_mut(at..end));
    place
        .ok_or("a change is outside the file")?
        .copy_from_slice(value);
    Ok(())
}

fn read<T: Pod>(bytes: &[u8], at: usize) -> Option<T> {
    Some(*from_bytes::<T>(bytes.get(at..)?).ok()?.0)
}

/// The text at an offset of a string table.
fn string(table: &[u8], at: u32) -> Option<&[u8]> {
    let rest = table.get(at as usize..)?;
    Some(&rest[..rest.iter().position(|&byte| byte == 0)?])
}

/// The place in the file of a section's contents.
fn place(section: &Section, file: &[u8]) -> Option<Range<usize>> {
    let start = section.sh_offset(LE);
    let end = start.checked_add(section.sh_size(LE))?;
    (end <= file.len() as u64).then_some(start as usize..end as usize)
}

fn table<'a, T: Pod>(section: &Section, file: &'a [u8]) -> Option<&'a [T]> {
    let bytes = &file[place(section, file)?];
    let (table, rest) = slice_from_bytes(bytes, bytes.len() / size_of::<T>()).ok()?;
    rest.is_empty().then_some(table)
}

struct Image<'a> {
    data: &'a [u8],
    header: &'a FileHeader64<LE>,
    segments: &'a [ProgramHeader64<LE>],
    sections: &'a [Section],
    /// The end of the last loaded byte. What follows is not loaded and moves.
    loaded: usize,
    /// The end of the image in memory.
    end: u64,
    symbols: &'a [Symbol],
    strings: &'a [u8],
    /// Global definitions.
    defined: HashMap<&'a [u8], &'a Symbol>,
    imports: &'a [Symbol],
    import_names: &'a [u8],
    /// The groups of each function that a program can call.
    functions: HashMap<&'a [u8], Groups>,
    /// Section and groups.
    pieces: Vec<(usize, Groups)>,
    /// The sections of [`TABLES`].
    tables: Vec<usize>,
    /// Loaded sections that every program has whole, with what only some of them
    /// use: the table through which code finds others, and variables.
    shared: Vec<Range<u64>>,
    filled: bool,
}

/// The groups of functions that a program uses, as bits.
type Groups = u128;

impl<'a> Image<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        let header = FileHeader64::<LE>::parse(data).map_err(bad_image)?;
        if header.e_type(LE) != elf::ET_DYN || header.e_machine(LE) != elf::EM_X86_64 {
            return Err(bad_image(
                "it is not an x86-64 position-independent executable",
            ));
        }
        let segments = header.program_headers(LE, data).map_err(bad_image)?;
        let sections = header.section_headers(LE, data).map_err(bad_image)?;
        let (mut loaded, mut end) = (0, 0);
        for segment in segments.iter().filter(|s| s.p_type(LE) == elf::PT_LOAD) {
            let (address, size) = (segment.p_vaddr(LE), segment.p_memsz(LE));
            let file = segment.p_offset(LE).checked_add(segment.p_filesz(LE));
            let file = file.filter(|&end| end <= data.len() as u64);
            if address < end || address > LIMIT || size > LIMIT || file.is_none() {
                return Err(bad_image("its segments are damaged"));
            }
            end = address + size;
            loaded = loaded.max(file.unwrap_or(0) as usize);
        }
        let only = |kind: u32| {
            let mut found = sections.iter().filter(|s| s.sh_type(LE) == kind);
            let first = found.next().filter(|_| found.next().is_none());
            first.ok_or_else(|| bad_image(format!("it needs one section of type {kind}")))
        };
        let symbols_of = |kind: u32| {
            let section = only(kind)?;
            let strings = sections.get(section.sh_link(LE) as usize);
            let strings = strings.and_then(|s| Some(&data[place(s, data)?]));
            let symbols = table::<Symbol>(section, data).zip(strings);
            symbols.ok_or_else(|| bad_image("a symbol table is damaged"))
        };
        let (symbols, strings) = symbols_of(elf::SHT_SYMTAB)?;
        let (imports, import_names) = symbols_of(elf::SHT_DYNSYM)?;
        let mut defined = HashMap::with_capacity(symbols.len());
        for symbol in symbols {
            if symbol.st_shndx(LE) != elf::SHN_UNDEF && symbol.st_bind() != elf::STB_LOCAL {
                let name = string(strings, symbol.st_name(LE));
                defined.insert(
                    name.ok_or_else(|| bad_image("a symbol has no name"))?,
                    symbol,
                );
            }
        }
        let hex = |text: &[u8]| Groups::from_str_radix(std::str::from_utf8(text).ok()?, 16).ok();
        let names = sections.get(usize::from(header.e_shstrndx(LE)));
        let names = names.and_then(|s| Some(&data[place(s, data)?]));
        let names = names.ok_or_else(|| bad_image("it has no section names"))?;
        let (mut functions, mut pieces) = (HashMap::new(), Vec::new());
        let mut tables = Vec::new();
        let (mut shared, mut filled) = (Vec::new(), false);
        for (index, section) in sections.iter().enumerate() {
            let name = string(names, section.sh_name(LE)).unwrap_or_default();
            if name == FUNCTIONS {
                let lines = place(section, data).map(|place| data[place].split(|&b| b == b'\n'));
                for line in lines.into_iter().flatten().filter(|line| !line.is_empty()) {
                    let entry = line.iter().position(|&byte| byte == b' ');
                    let entry = entry.and_then(|at| Some((&line[..at], hex(&line[at + 1..])?)));
                    let (name, groups) =
                        entry.ok_or_else(|| bad_image("its list of functions is damaged"))?;
                    functions.insert(name, groups);
                }
            } else if name.starts_with(PIECE) {
                let groups = name.rsplit(|&byte| byte == b'.').next().and_then(hex);
                let groups = groups.ok_or_else(|| bad_image("a piece names no groups"))?;
                pieces.push((index, groups));
            } else if TABLES.contains(&name) {
                tables.push(index);
            } else if [&b".got"[..], b".data"].contains(&name) {
                shared.push(addresses(section));
            }
            filled |= name == FILLED;
        }
        Ok(Self {
            data,
            header,
            segments,
            sections,
            functions,
            pieces,
            tables,
            shared,
            filled,
            loaded,
            end,
            symbols,
            strings,
            defined,
            imports,
            import_names,
        })
    }

    fn name(&self, section: usize) -> Result<&'a [u8]> {
        let names = self.sections.get(usize::from(self.header.e_shstrndx(LE)));
        let names = names.and_then(|s| Some(&self.data[place(s, self.data)?]));
        let name = names.and_then(|names| string(names, self.sections[section].sh_name(LE)));
        name.ok_or_else(|| bad_image("it has no section names"))
    }

    fn sections(&self, kind: u32) -> impl Iterator<Item = &'a Section> {
        self.sections.iter().filter(move |s| s.sh_type(LE) == kind)
    }

    /// The place in the file of an address.
    fn offset(&self, address: u64) -> Result<usize> {
        let mut found = self.segments.iter().filter_map(|segment| {
            let at = address.checked_sub(segment.p_vaddr(LE))?;
            let inside = segment.p_type(LE) == elf::PT_LOAD && at < segment.p_filesz(LE);
            inside.then(|| (segment.p_offset(LE) + at) as usize)
        });
        found
            .next()
            .ok_or_else(|| bad_image("an address is outside its segments"))
    }

    /// Whether a dynamic symbol is one that the program supplies.
    fn program_import(&self, symbol: &Symbol) -> Option<&'a [u8]> {
        let name = string(self.import_names, symbol.st_name(LE))?;
        let undefined = symbol.st_shndx(LE) == elf::SHN_UNDEF;
        (undefined && name.starts_with(b"tessera_")).then_some(name)
    }

    /// Openings by name, with the place in the file of each jump.
    fn openings(&self) -> Result<Vec<(&'static [u8], &'a Symbol, usize)>> {
        let mut found = Vec::new();
        for name in OPENINGS {
            if let Some(&symbol) = self.defined.get(name)
                && symbol.st_size(LE) == OPENING.len() as u64
            {
                let at = self.offset(symbol.st_value(LE))?;
                if self.data.get(at..at + OPENING.len()) == Some(&OPENING) {
                    found.push((name, symbol, at));
                }
            }
        }
        Ok(found)
    }

    /// Program headers that a program can use. Notes are for tools, and
    /// build_images.rs adds some to be replaced.
    fn spare(&self) -> usize {
        self.segments.iter().filter(|s| spare(s)).count()
    }

    /// The sections that a program with these groups does not need. The unwinding
    /// tables are among them if it does not keep `symbols`.
    fn unused(&self, used: Groups, symbols: bool) -> BTreeSet<usize> {
        let unused = self.pieces.iter().filter(|(_, groups)| groups & used == 0);
        let mut unused: BTreeSet<_> = unused.map(|&(index, _)| index).collect();
        if !symbols {
            unused.extend(&self.tables);
        }
        unused
    }

    /// The part of the file that the loader makes read-only.
    fn protected(&self) -> Range<u64> {
        let kind = |s: &&ProgramHeader64<LE>| s.p_type(LE) == elf::PT_GNU_RELRO;
        let found = self.segments.iter().find(kind);
        found.map_or(0..0, |s| s.p_offset(LE)..s.p_offset(LE) + s.p_filesz(LE))
    }

    /// At most `count` ranges of the file, the largest ones, that have only these
    /// sections, or the part of a table that is `free`. Each has a page or more.
    fn gaps(&self, unused: &BTreeSet<usize>, free: Range<usize>, count: usize) -> Result<Vec<Gap>> {
        let protected = self.protected();
        let mut ranges = Vec::new();
        for &index in unused {
            let section = &self.sections[index];
            let place = place(section, self.data);
            let place = place.ok_or_else(|| bad_image("a piece is outside the file"))?;
            // It must lie in one segment, where no program can write.
            let inside = self.segments.iter().any(|segment| {
                let start = segment.p_offset(LE);
                let constant = segment.p_flags(LE) & elf::PF_W == 0
                    && segment.p_filesz(LE) == segment.p_memsz(LE);
                let relro =
                    protected.start <= place.start as u64 && place.end as u64 <= protected.end;
                segment.p_type(LE) == elf::PT_LOAD
                    && (constant || relro)
                    && start <= place.start as u64
                    && place.end as u64 <= start + segment.p_filesz(LE)
                    && section.sh_addr(LE).checked_sub(segment.p_vaddr(LE))
                        == Some(place.start as u64 - start)
            });
            if !inside {
                return Err(bad_image("a piece is not in read-only memory"));
            }
            ranges.push((index, place));
        }
        ranges.sort_by_key(|(_, range)| range.start);
        let mut gaps: Vec<Range<usize>> = Vec::new();
        let mut before = None;
        for (index, range) in ranges {
            // Between neighbours there is only padding. Any other section that
            // lies between two pieces is needed, however small it is.
            match gaps.last_mut() {
                Some(last) if before == index.checked_sub(1) => last.end = range.end,
                _ => gaps.push(range),
            }
            before = Some(index);
        }
        gaps.push(free);
        let mut gaps: Vec<_> = gaps.into_iter().map(Gap).collect();
        gaps.retain(|gap| gap.cut() > 0);
        gaps.sort_by_key(|gap| std::cmp::Reverse(gap.cut()));
        gaps.truncate(count);
        gaps.sort_by_key(|gap| gap.0.start);
        Ok(gaps)
    }
}

/// A range of an image that no segment of a finished file has.
struct Gap(Range<usize>);

impl Gap {
    /// How much shorter it makes the file. Offsets in the file and addresses stay
    /// equal within a page.
    fn cut(&self) -> usize {
        self.0.len() / PAGE as usize * PAGE as usize
    }
}

/// The addresses of a section.
fn addresses(section: &Section) -> Range<u64> {
    let start = section.sh_addr(LE);
    start..start.saturating_add(section.sh_size(LE))
}

fn spare(segment: &ProgramHeader64<LE>) -> bool {
    let kind = segment.p_type(LE);
    kind == elf::PT_NULL || kind == elf::PT_NOTE
}

/// Where an unwinder looks for its tables.
fn describes_tables(segment: &ProgramHeader64<LE>) -> bool {
    const PT_GNU_SFRAME: u32 = 0x6474_e554;
    let kind = segment.p_type(LE);
    kind == elf::PT_GNU_EH_FRAME || kind == PT_GNU_SFRAME
}

/// What a finished file leaves out of its image.
struct Cut {
    /// Sections whose names and symbols go.
    sections: BTreeSet<usize>,
    /// In order.
    gaps: Vec<Gap>,
    /// Whether the unwinding tables and the names of inner functions stay.
    symbols: bool,
    /// Pieces that are part of another section, with that one.
    joined: BTreeMap<usize, usize>,
}

impl Cut {
    /// Where a place of the uncut file is now.
    fn moved(&self, at: usize) -> usize {
        let before = self.gaps.iter().take_while(|gap| gap.0.end <= at);
        at - before.map(Gap::cut).sum::<usize>()
    }

    /// The new index of a section that stays.
    fn index(&self, section: usize) -> usize {
        let section = *self.joined.get(&section).unwrap_or(&section);
        let gone = self.sections.range(..section).count() + self.joined.range(..section).count();
        section - gone
    }

    /// Make one section of the pieces of one kind that lie side by side in the
    /// file, with what little the program does not need between them.
    fn join(&mut self, image: &Image<'_>, sections: &mut [Section]) -> Result<()> {
        // The first one, its kind, and the last piece that was seen.
        let mut open: Option<(usize, &[u8], usize)> = None;
        for &(index, _) in &image.pieces {
            let (start, name) = (sections[index].sh_offset(LE), image.name(index)?);
            // `tessera.code` of `tessera.code.0000000f`.
            let dot = name.iter().rposition(|&byte| byte == b'.').unwrap_or(0);
            let kind = &name[..dot];
            let beside = open.filter(|&(first, of, last)| {
                let from = sections[first].sh_offset(LE) as usize;
                let cut = |gap: &Gap| from <= gap.0.start && gap.0.end <= start as usize;
                of == kind && last + 1 == index && !self.gaps.iter().any(cut)
            });
            let kept = !self.sections.contains(&index);
            open = match beside {
                Some((first, ..)) => {
                    if kept {
                        let end = start + sections[index].sh_size(LE);
                        let size = end - sections[first].sh_offset(LE);
                        sections[first].sh_size = U64::new(LE, size);
                        self.joined.insert(index, first);
                    }
                    Some((first, kind, index))
                }
                None => kept.then_some((index, kind, index)),
            };
        }
        Ok(())
    }
}

struct Object<'a> {
    data: &'a [u8],
    sections: &'a [Section],
    symbols: &'a [Symbol],
    strings: &'a [u8],
    /// Loaded sections: index to address and place in the output.
    placed: BTreeMap<usize, (u64, usize)>,
}

impl<'a> Object<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        let bad = |e: object::Error| format!("invalid object: {e}");
        let header = FileHeader64::<LE>::parse(data).map_err(bad)?;
        if header.e_type(LE) != elf::ET_REL || header.e_machine(LE) != elf::EM_X86_64 {
            return Err("invalid object: it is not an x86-64 relocatable".into());
        }
        let sections = header.section_headers(LE, data).map_err(bad)?;
        let mut tables = sections.iter().filter(|s| s.sh_type(LE) == elf::SHT_SYMTAB);
        let (symbols, strings) = tables
            .next()
            .filter(|_| tables.next().is_none())
            .and_then(|section| {
                let strings = sections.get(section.sh_link(LE) as usize)?;
                Some((table(section, data)?, &data[place(strings, data)?]))
            })
            .ok_or("invalid object: it needs one symbol table")?;
        Ok(Self {
            data,
            sections,
            symbols,
            strings,
            placed: BTreeMap::new(),
        })
    }

    /// The sections that a program loads. Every section must be of a known
    /// kind: a linker gives a meaning to many others, such as constructors.
    fn parts(&self, names: &[u8]) -> Result<Vec<(Part, usize)>> {
        let mut parts = Vec::new();
        for (index, section) in self.sections.iter().enumerate().skip(1) {
            let name = string(names, section.sh_name(LE)).ok_or("invalid object: section name")?;
            let refuse = |what| Err(format!("unsupported {what} section {}", text(name)));
            let (kind, flags) = (section.sh_type(LE), section.sh_flags(LE));
            if flags & u64::from(elf::SHF_ALLOC) == 0 {
                let known = [
                    elf::SHT_PROGBITS,
                    elf::SHT_SYMTAB,
                    elf::SHT_STRTAB,
                    elf::SHT_RELA,
                    SHT_LLVM_ADDRSIG,
                ];
                if !known.contains(&kind) {
                    return refuse(format!("type {kind:#x} in"));
                }
                if name == b".note.GNU-stack" && flags & u64::from(elf::SHF_EXECINSTR) != 0 {
                    return Err("an object asks for an executable stack".into());
                }
                continue;
            }
            if flags & u64::from(elf::SHF_TLS) != 0 {
                return refuse("thread-local".into());
            }
            if flags & u64::from(elf::SHF_WRITE) != 0 {
                // Emitters write empty .data and .bss sections.
                if section.sh_size(LE) == 0 && (name == b".data" || name == b".bss") {
                    continue;
                }
                return refuse("writable".into());
            }
            // Kernels never unwind: the launchers abort on a panic. LLVM still
            // describes the frames of one that calls the runtime, for debuggers.
            // bn-3lop7: those tables are left out.
            let unwind = [elf::SHT_PROGBITS, elf::SHT_X86_64_UNWIND].contains(&kind);
            if name == b".eh_frame" && unwind {
                continue;
            }
            let is = |base: &[u8]| {
                let rest = name.strip_prefix(base);
                rest.is_some_and(|rest| rest.is_empty() || rest[0] == b'.')
            };
            let code = flags & u64::from(elf::SHF_EXECINSTR) != 0;
            let part = match code {
                true if is(b".text") => Part::Code,
                false if is(b".rodata") => Part::Constants,
                _ => return refuse("loaded".into()),
            };
            let known = elf::SHF_ALLOC | elf::SHF_EXECINSTR | elf::SHF_MERGE | elf::SHF_STRINGS;
            if kind != elf::SHT_PROGBITS || flags & !u64::from(known) != 0 {
                return refuse(format!("type {kind:#x} flags {flags:#x} in"));
            }
            if section.sh_addralign(LE) > PAGE || section.sh_size(LE) > LIMIT {
                return refuse("oversized".into());
            }
            parts.push((part, index));
        }
        Ok(parts)
    }

    fn name(&self, symbol: &Symbol) -> Result<&'a [u8]> {
        let name = string(self.strings, symbol.st_name(LE));
        name.ok_or_else(|| "invalid object: symbol name".into())
    }

    /// The address of a symbol that this object defines.
    fn address(&self, symbol: &Symbol) -> Result<u64> {
        let section = usize::from(symbol.st_shndx(LE));
        let known = [
            elf::STT_NOTYPE,
            elf::STT_OBJECT,
            elf::STT_FUNC,
            elf::STT_SECTION,
        ];
        let known = known.contains(&symbol.st_type());
        let found = self.placed.get(&section).filter(|_| known);
        let inside = |size| symbol.st_value(LE) <= size;
        match found.filter(|_| inside(self.sections[section].sh_size(LE))) {
            Some(&(address, _)) => Ok(address + symbol.st_value(LE)),
            None => Err(format!(
                "unsupported symbol {} of type {} in section {section}",
                text(self.name(symbol)?),
                symbol.st_type()
            )),
        }
    }
}

/// The program after its sections have addresses.
struct Program<'a> {
    objects: Vec<Object<'a>>,
    /// Part, place in the file, address and size.
    segments: Vec<(Part, usize, u64, usize)>,
    defined: HashMap<&'a [u8], u64>,
}

impl<'a> Program<'a> {
    /// Append the sections of each object to `out`.
    fn place(image: &Image<'_>, objects: &[&'a [u8]], out: &mut Vec<u8>) -> Result<Self> {
        let mut found = Vec::new();
        let mut parsed = Vec::new();
        for (index, data) in objects.iter().enumerate() {
            let object = Object::parse(data)?;
            let header = FileHeader64::<LE>::parse(*data).map_err(|e| e.to_string())?;
            let names = object.sections.get(usize::from(header.e_shstrndx(LE)));
            let names = names.and_then(|s| Some(&data[place(s, data)?]));
            let parts = object.parts(names.ok_or("invalid object: section names")?)?;
            found.extend(
                parts
                    .into_iter()
                    .map(|(part, section)| (part, index, section)),
            );
            parsed.push(object);
        }
        // Sections keep their order within a part, so equal inputs give equal
        // files.
        found.sort_by_key(|&(part, ..)| part);
        let mut segments = Vec::new();
        let mut address = image.end;
        for group in found.chunk_by(|a, b| a.0 == b.0) {
            // Equal page offsets in the file and in memory need no padding.
            out.resize(out.len().next_multiple_of(64), 0);
            let start = out.len();
            address = address.next_multiple_of(PAGE) + start as u64 % PAGE;
            for &(_, object, index) in group {
                let object = &mut parsed[object];
                let section = &object.sections[index];
                let align = section.sh_addralign(LE).max(1);
                if !align.is_power_of_two() {
                    return Err("invalid object: section alignment".into());
                }
                out.resize(out.len().next_multiple_of(align as usize), 0);
                let at = out.len();
                let bytes =
                    place(section, object.data).ok_or("invalid object: section contents")?;
                out.extend_from_slice(&object.data[bytes]);
                // Empty sections too: a program can take their address.
                let placed = (address + (at - start) as u64, at);
                object.placed.insert(index, placed);
            }
            let size = out.len() - start;
            if size > 0 {
                segments.push((group[0].0, start, address, size));
                address += size as u64;
            }
        }
        let mut program = Self {
            objects: parsed,
            segments,
            defined: HashMap::new(),
        };
        program.define(image)?;
        Ok(program)
    }

    /// Collect global definitions. Each name has one meaning.
    fn define(&mut self, image: &Image<'_>) -> Result<()> {
        let openings = image.openings()?;
        let foreign: BTreeSet<_> = image
            .imports
            .iter()
            .filter(|symbol| image.program_import(symbol).is_none())
            .filter_map(|symbol| string(image.import_names, symbol.st_name(LE)))
            .collect();
        for object in &self.objects {
            for symbol in object.symbols.iter().skip(1) {
                if symbol.st_shndx(LE) == elf::SHN_UNDEF || symbol.st_bind() == elf::STB_LOCAL {
                    continue;
                }
                let name = object.name(symbol)?;
                if symbol.st_bind() != elf::STB_GLOBAL {
                    return Err(format!("unsupported weak or unique symbol {}", text(name)));
                }
                let address = object.address(symbol)?;
                let opening = openings.iter().any(|&(opening, ..)| opening == name);
                let taken = image.defined.contains_key(name) && !opening || foreign.contains(name);
                if self.defined.insert(name, address).is_some() || taken {
                    return Err(format!("duplicate symbol {}", text(name)));
                }
            }
        }
        Ok(())
    }

    fn find(&self, name: &[u8]) -> Result<u64> {
        let found = self.defined.get(name).copied();
        found.ok_or_else(|| format!("the program does not define {}", text(name)))
    }

    /// Fill in every address inside the program. Returns whether it needs libm,
    /// and the groups of the functions that it uses.
    fn relocate(&self, image: &Image<'_>, out: &mut [u8]) -> Result<(bool, Groups)> {
        let (mut math, mut used) = (false, 0);
        for object in &self.objects {
            for section in object.sections {
                let kind = section.sh_type(LE);
                if kind != elf::SHT_RELA {
                    continue;
                }
                let index = section.sh_info(LE) as usize;
                let Some(&(address, start)) = object.placed.get(&index) else {
                    continue;
                };
                let size = object.sections[index].sh_size(LE);
                let entries = table::<Rela64<LE>>(section, object.data);
                for entry in entries.ok_or("invalid object: relocations")? {
                    let symbol = object.symbols.get(entry.r_sym(LE, false) as usize);
                    let symbol = symbol.ok_or("invalid object: relocation symbol")?;
                    let target = if symbol.st_shndx(LE) != elf::SHN_UNDEF {
                        object.address(symbol)?
                    } else {
                        let name = object.name(symbol)?;
                        if symbol.st_bind() != elf::STB_GLOBAL {
                            return Err(format!("unsupported weak reference {}", text(name)));
                        }
                        match self.defined.get(name) {
                            Some(&address) => address,
                            None => {
                                math |= MATH_IMPORTS.contains(&name);
                                let (address, groups) = supplied(image, name)?;
                                used |= groups;
                                address
                            }
                        }
                    };
                    let offset = entry.r_offset(LE);
                    if offset.checked_add(4).is_none_or(|end| end > size) {
                        return Err("a relocation is outside its section".into());
                    }
                    let at = start + offset as usize;
                    let (code, before) = out.split_at_mut(at);
                    let code = if offset >= 2 {
                        &mut code[at - 2..]
                    } else {
                        &mut []
                    };
                    match (entry.r_type(LE, false), code) {
                        (elf::R_X86_64_PC32 | elf::R_X86_64_PLT32, _) => {}
                        // `mov symbol@GOTPCREL(%rip),%reg` loads an address that
                        // is now known: `lea symbol(%rip),%reg`.
                        (
                            elf::R_X86_64_GOTPCREL | elf::R_X86_64_REX_GOTPCRELX,
                            [op @ 0x8b, mode],
                        ) if *mode & 0xc7 == 5 && entry.r_addend(LE) == -4 => *op = 0x8d,
                        // `call *symbol@GOTPCREL(%rip)`: `addr32 call symbol`.
                        (elf::R_X86_64_GOTPCRELX, code @ [0xff, 0x15])
                            if entry.r_addend(LE) == -4 =>
                        {
                            code.copy_from_slice(&[0x67, 0xe8]);
                        }
                        (kind, _) => return Err(format!("unsupported relocation type {kind}")),
                    }
                    let value = relative(target, entry.r_addend(LE), address + offset)?;
                    put(before, 0, &value)?;
                }
            }
        }
        Ok((math, used))
    }
}

/// `target - place` as a signed 32-bit operand.
fn relative(target: u64, addend: i64, place: u64) -> Result<[u8; 4]> {
    let distance = target.wrapping_add_signed(addend).wrapping_sub(place) as i64;
    let distance = i32::try_from(distance).map_err(|_| "a relocation is out of range")?;
    Ok(distance.to_le_bytes())
}

/// A function of the runtime or the C library that a program may call, with the
/// groups that it belongs to.
fn supplied(image: &Image<'_>, name: &[u8]) -> Result<(u64, Groups)> {
    let mut groups = 0;
    let found = if name.starts_with(b"nc_") || name.starts_with(FORM) {
        image.defined.get(name)
    } else if IMPORTS.contains(&name) {
        image.defined.get(&*[PREFIX, name].concat())
    } else {
        None
    };
    let found = found
        .filter(|symbol| symbol.st_type() == elf::STT_FUNC && symbol.st_bind() == elf::STB_GLOBAL);
    if found.is_some() && !IMPORTS.contains(&name) {
        let listed = image.functions.get(name);
        groups = *listed
            .ok_or_else(|| bad_image(format!("it does not say what {} needs", text(name))))?;
    }
    found
        .map(|symbol| (symbol.st_value(LE), groups))
        .ok_or_else(|| {
            format!(
                "undefined symbol {}: the builtin linker supplies only Tessera's runtime; \
             a program that needs other C code needs cc, with --linker system or mold",
                text(name)
            )
        })
}

/// Connect a launcher image and a program's objects into an executable, with the
/// unwinding tables and the names of all functions of the runtime if it keeps
/// `symbols`. The program's own functions always have names.
pub fn finish(image: &[u8], objects: &[&[u8]], symbols: bool) -> Result<Vec<u8>> {
    let image = Image::parse(image)?;
    let size = image.data.len() + objects.iter().map(|o| o.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size + 4096);
    out.extend_from_slice(&image.data[..image.loaded]);
    let program = Program::place(&image, objects, &mut out)?;
    let (math, used) = program.relocate(&image, &mut out)?;
    open(&image, &program, &mut out)?;
    let mut sections = image.sections.to_vec();
    let math = math || calls_math(&image)?;
    drop_libraries(&image, &mut out, &mut sections, math)?;
    let room = image.spare().checked_sub(program.segments.len());
    let room = room.ok_or_else(|| bad_image("it has no room for the program's segments"))?;
    let unused = image.unused(used, symbols);
    let free = drop_relocations(&image, &unused, &mut out, &mut sections)?;
    let gaps = if image.filled {
        fill(&image, &unused, &mut out)?;
        Vec::new()
    } else {
        image.gaps(&unused, free, room)?
    };
    let mut cut = Cut {
        sections: unused,
        gaps,
        symbols,
        joined: BTreeMap::new(),
    };
    if !symbols && !image.filled {
        cut.join(&image, &mut sections)?;
    }
    for gap in cut.gaps.iter().rev() {
        out.drain(gap.0.start..gap.0.start + gap.cut());
    }
    write_segments(&image, &program, &cut, &mut out)?;
    cut.sections.extend(helpers(&image));
    write_sections(&image, &program, &cut, &mut out, sections)?;
    Ok(out)
}

/// Sections that only this file reads.
fn helpers(image: &Image<'_>) -> impl Iterator<Item = usize> {
    let names = image.sections.get(usize::from(image.header.e_shstrndx(LE)));
    let names = names.and_then(|s| Some(&image.data[place(s, image.data)?]));
    let sections = image.sections.iter().enumerate();
    let found = sections.filter(move |(_, section)| {
        let name = names.and_then(|names| string(names, section.sh_name(LE)));
        let helper = |name: &[u8]| [FUNCTIONS, FILLED].contains(&name) || name.starts_with(SPARE);
        name.is_some_and(helper)
    });
    found.map(|(index, _)| index)
}

/// Let the image reach the program.
fn open(image: &Image<'_>, program: &Program<'_>, out: &mut [u8]) -> Result<()> {
    for (name, symbol, at) in image.openings()? {
        let target = program.find(name)?;
        let value = relative(target, -4, symbol.st_value(LE) + 1)?;
        put(out, at + 1, &value)?;
    }
    for section in image.sections(elf::SHT_RELA) {
        let entries = table::<Rela64<LE>>(section, image.data);
        let entries = entries.ok_or_else(|| bad_image("a relocation table is damaged"))?;
        for (index, entry) in entries.iter().enumerate() {
            let symbol = image.imports.get(entry.r_sym(LE, false) as usize);
            let symbol = symbol.ok_or_else(|| bad_image("a relocation has no symbol"))?;
            let Some(name) = image.program_import(symbol) else {
                continue;
            };
            // A lazy entry could not become a plain address: a loader that
            // profiles or audits calls refuses those in the call table.
            if entry.r_type(LE, false) != elf::R_X86_64_GLOB_DAT {
                return Err(bad_image("it calls the program without an opening"));
            }
            let entry = Rela64::<LE> {
                r_offset: entry.r_offset,
                r_info: U64::new(LE, u64::from(elf::R_X86_64_RELATIVE)),
                r_addend: object::endian::I64::new(LE, program.find(name)? as i64),
            };
            let at = section.sh_offset(LE) as usize + index * size_of_val(&entry);
            put(out, at, bytes_of(&entry))?;
        }
    }
    Ok(())
}

/// Remove the stand-in library, and libm from a program that does not use it.
fn drop_libraries(
    image: &Image<'_>,
    out: &mut [u8],
    sections: &mut [Section],
    math: bool,
) -> Result<()> {
    let damaged = || bad_image("its dynamic table is damaged");
    let section = image
        .sections(elf::SHT_DYNAMIC)
        .next()
        .ok_or_else(damaged)?;
    let entries = table::<Dyn64<LE>>(section, image.data).ok_or_else(damaged)?;
    let mut kept = entries.to_vec();
    let mut dropped = 0;
    kept.retain(|entry| {
        let name = (entry.d_tag(LE) == u64::from(elf::DT_NEEDED))
            .then(|| string(image.import_names, entry.d_val(LE) as u32))
            .flatten();
        let unused = name == Some(STUB) || !math && name == Some(MATH);
        dropped += usize::from(unused);
        !unused
    });
    if dropped != 2 - usize::from(math) {
        return Err(bad_image("it does not name the libraries to remove"));
    }
    if !math {
        let versions = drop_version(image, out, sections)?;
        for entry in &mut kept {
            if entry.d_tag(LE) == u64::from(elf::DT_VERNEEDNUM) {
                entry.d_val = U64::new(LE, versions);
            }
        }
    }
    // The table ends at its first empty entry.
    let empty = Dyn64 {
        d_tag: U64::new(LE, 0),
        d_val: U64::new(LE, 0),
    };
    kept.resize(entries.len(), empty);
    let start = section.sh_offset(LE) as usize;
    for (index, entry) in kept.iter().enumerate() {
        put(out, start + index * size_of_val(entry), bytes_of(entry))?;
    }
    Ok(())
}

/// Take the relocations of the sections that a program leaves out from the table
/// of the loader. Returns the part of the file that the table no longer needs.
///
/// This also checks how the image was divided, without its groups: a constant that
/// stays must not have the address of something that does not.
fn drop_relocations(
    image: &Image<'_>,
    unused: &BTreeSet<usize>,
    out: &mut [u8],
    sections: &mut [Section],
) -> Result<Range<usize>> {
    let damaged = || bad_image("its relocations are damaged");
    let dynamic = image.sections(elf::SHT_DYNAMIC).next();
    let dynamic = dynamic.and_then(|s| Some((s, table::<Dyn64<LE>>(s, image.data)?)));
    let (dynamic, tags) = dynamic.ok_or_else(damaged)?;
    let tag = |tag: u32| {
        let found = tags.iter().find(|entry| entry.d_tag(LE) == u64::from(tag));
        found.map(|entry| entry.d_val(LE))
    };
    let (start, size) = (tag(elf::DT_RELA), tag(elf::DT_RELASZ));
    let index = image.sections.iter().position(|section| {
        let place = (Some(section.sh_addr(LE)), Some(section.sh_size(LE)));
        section.sh_type(LE) == elf::SHT_RELA && place == (start, size)
    });
    let index = index.ok_or_else(damaged)?;
    let place = place(&image.sections[index], image.data).ok_or_else(damaged)?;
    const SIZE: usize = size_of::<Rela64<LE>>();
    // As the program has changed them.
    let entries = slice_from_bytes::<Rela64<LE>>(&out[place.clone()], place.len() / SIZE);
    let entries = entries.map_err(|()| damaged())?.0.to_vec();

    let mut left: Vec<_> = unused
        .iter()
        .map(|&s| addresses(&image.sections[s]))
        .collect();
    left.sort_by_key(|range| range.start);
    let gone = |address: u64| {
        let next = left.partition_point(|range| range.end <= address);
        left.get(next).is_some_and(|range| range.contains(&address))
    };
    let relative = |entry: &Rela64<LE>| entry.r_type(LE, false) == elf::R_X86_64_RELATIVE;
    // The loader takes so many of the first ones to be of this type.
    let first = tag(elf::DT_RELACOUNT).unwrap_or(0) as usize;
    if entries.len() < first || !entries[..first].iter().all(relative) {
        return Err(damaged());
    }
    let (mut kept, mut kept_first) = (Vec::with_capacity(entries.len()), 0);
    for (index, entry) in entries.iter().enumerate() {
        let at = entry.r_offset(LE);
        if gone(at) {
            continue;
        }
        // Only code that is gone reads such an entry of a shared section.
        let shared = image.shared.iter().any(|range| range.contains(&at));
        if relative(entry) && !shared && gone(entry.r_addend(LE) as u64) {
            return Err(bad_image(format!(
                "what stays at {at:#x} has the address {:#x}, which the program leaves out",
                entry.r_addend(LE)
            )));
        }
        kept_first += usize::from(index < first);
        kept.push(*entry);
    }
    let used = kept.len() * SIZE;
    let free = place.start + used..place.end;
    put(out, place.start, object::pod::bytes_of_slice(&kept))?;
    out[free.clone()].fill(0);
    sections[index].sh_size = U64::new(LE, used as u64);
    // The libraries that go have moved the entries.
    let start = dynamic.sh_offset(LE) as usize;
    for at in (start..start + size_of_val(tags)).step_by(size_of::<Dyn64<LE>>()) {
        let mut entry: Dyn64<LE> = read(out, at).ok_or_else(damaged)?;
        let value = match entry.d_tag(LE) as u32 {
            elf::DT_RELASZ => used,
            elf::DT_RELACOUNT => kept_first,
            _ => continue,
        };
        entry.d_val = U64::new(LE, value as u64);
        put(out, at, bytes_of(&entry))?;
    }
    Ok(free)
}

/// Make a use of the pieces that a program leaves out show, for tests.
fn fill(image: &Image<'_>, unused: &BTreeSet<usize>, out: &mut [u8]) -> Result<()> {
    for (index, _) in &image.pieces {
        if unused.contains(index) {
            let section = &image.sections[*index];
            let place = place(section, image.data).and_then(|place| out.get_mut(place));
            let code = section.sh_flags(LE) & u64::from(elf::SHF_EXECINSTR) != 0;
            place
                .ok_or_else(|| bad_image("a piece is outside the file"))?
                .fill(FILL[usize::from(code)]);
        }
    }
    Ok(())
}

/// How much of an image is loaded. The rest are names, which few programs keep.
pub(crate) fn loaded_size(data: &[u8]) -> Result<usize> {
    let header = FileHeader64::<LE>::parse(data).map_err(bad_image)?;
    let segments = header.program_headers(LE, data).map_err(bad_image)?;
    let loaded = segments.iter().filter(|s| s.p_type(LE) == elf::PT_LOAD);
    Ok(loaded.map(|s| s.p_filesz(LE) as usize).sum())
}

/// Whether the launcher itself calls libm, as the one with the evaluator does. For a
/// program, an image only has weak imports.
fn calls_math(image: &Image<'_>) -> Result<bool> {
    let needed = needed_versions(image)?;
    let math = needed.iter().filter(|need| need.library == MATH);
    let math: Vec<u16> = math.flat_map(|need| &need.versions).map(|v| v.0).collect();
    let Some(of) = image.sections(elf::SHT_GNU_VERSYM).next() else {
        return Ok(false);
    };
    let versions = table::<U16<LE>>(of, image.data);
    let versions = versions.ok_or_else(|| bad_image("its version table is damaged"))?;
    let mut imports = versions.iter().zip(image.imports);
    Ok(imports.any(|(version, import)| {
        math.contains(&version.get(LE)) && import.st_bind() != elf::STB_WEAK
    }))
}

/// Forget the versions that the image needs from libm. A loader insists on
/// every library that has some. Returns how many libraries are left.
fn drop_version(image: &Image<'_>, out: &mut [u8], sections: &mut [Section]) -> Result<u64> {
    let damaged = || bad_image("its version table is damaged");
    let needed = needed_versions(image)?;
    let index = needed.iter().position(|need| need.library == MATH);
    let index = index.ok_or_else(damaged)?;
    // The first one cannot be skipped, and no linker puts libm there.
    let before = index.checked_sub(1).ok_or_else(damaged)?;
    let next = needed.get(index + 1);
    let next = next.map_or(0, |next| (next.at - needed[before].at) as u32);
    let field = std::mem::offset_of!(Verneed<LE>, vn_next);
    put(out, needed[before].at + field, &next.to_le_bytes())?;
    for section in sections.iter_mut() {
        if section.sh_type(LE) == elf::SHT_GNU_VERNEED {
            section.sh_info = U32::new(LE, needed.len() as u32 - 1);
        }
    }
    let of = image
        .sections(elf::SHT_GNU_VERSYM)
        .next()
        .ok_or_else(damaged)?;
    let versions = table::<U16<LE>>(of, image.data).ok_or_else(damaged)?;
    for (symbol, version) in versions.iter().enumerate() {
        let version = version.get(LE);
        if needed[index].versions.iter().any(|v| v.0 == version) {
            let import = image.imports.get(symbol).ok_or_else(damaged)?;
            if import.st_bind() != elf::STB_WEAK {
                return Err(bad_image("it needs libm itself"));
            }
            // Any version: the import is weak, so it stays empty.
            let at = of.sh_offset(LE) as usize + symbol * 2;
            put(out, at, &elf::VER_NDX_GLOBAL.to_le_bytes())?;
        }
    }
    Ok(needed.len() as u64 - 1)
}

/// The versions that an image needs from one library.
struct Needed<'a> {
    /// The place of the record in the file.
    at: usize,
    library: &'a [u8],
    /// The number that symbols use, and the name.
    versions: Vec<(u16, &'a [u8])>,
}

fn needed_versions<'a>(image: &Image<'a>) -> Result<Vec<Needed<'a>>> {
    let damaged = || bad_image("its version table is damaged");
    let Some(section) = image.sections(elf::SHT_GNU_VERNEED).next() else {
        return Ok(Vec::new());
    };
    let mut at = section.sh_offset(LE) as usize;
    let mut found = Vec::new();
    // Offsets only grow, so a damaged table ends too.
    loop {
        let need: Verneed<LE> = read(image.data, at).ok_or_else(damaged)?;
        let name = |at: U32<LE>| string(image.import_names, at.get(LE)).ok_or_else(damaged);
        let mut versions = Vec::new();
        let mut next = at + need.vn_aux.get(LE) as usize;
        for _ in 0..need.vn_cnt.get(LE) {
            let version: Vernaux<LE> = read(image.data, next).ok_or_else(damaged)?;
            versions.push((version.vna_other.get(LE), name(version.vna_name)?));
            next += version.vna_next.get(LE) as usize;
        }
        found.push(Needed {
            at,
            library: name(need.vn_file)?,
            versions,
        });
        match need.vn_next.get(LE) as usize {
            0 => return Ok(found),
            next => at += next,
        }
    }
}

/// Write the program headers: the image's own, those of a segment with gaps in
/// parts, and the program's after them. A loader requires ascending order.
fn write_segments(
    image: &Image<'_>,
    program: &Program<'_>,
    cut: &Cut,
    out: &mut [u8],
) -> Result<()> {
    let word = |value: u64| U64::new(LE, value);
    let last = image
        .segments
        .iter()
        .rposition(|s| s.p_type(LE) == elf::PT_LOAD);
    let mut headers = Vec::with_capacity(image.segments.len());
    for (index, segment) in image.segments.iter().enumerate() {
        let start = segment.p_offset(LE) as usize;
        if segment.p_type(LE) == elf::PT_LOAD {
            let mut part = |from: usize, to: usize, memory: u64| {
                let mut header = *segment;
                let address = segment.p_vaddr(LE) + (from - start) as u64;
                header.p_offset = word(cut.moved(from) as u64);
                header.p_vaddr = word(address);
                header.p_paddr = word(address);
                header.p_filesz = word((to - from) as u64);
                header.p_memsz = word(memory);
                if memory > 0 {
                    headers.push(header);
                }
            };
            let end = start + segment.p_filesz(LE) as usize;
            // Here the loader protects the gaps too, so they have memory.
            let writable = segment.p_flags(LE) & elf::PF_W != 0;
            let mut from = start;
            let gaps = cut.gaps.iter().map(|gap| &gap.0);
            for gap in gaps.filter(|gap| start <= gap.start && gap.end <= end) {
                if writable && gap.start == from {
                    // Loaders differ in what they do with a part of only zeros.
                    return Err(bad_image("its writable segment begins with a gap"));
                }
                // The page where the next part begins belongs to that part.
                let next = gap.end / PAGE as usize * PAGE as usize;
                let memory = if writable { next } else { gap.start };
                part(from, gap.start, (memory - from) as u64);
                from = gap.end;
            }
            let memory = segment.p_memsz(LE) - (from - start) as u64;
            part(from, end, memory);
        } else if !spare(segment) && (cut.symbols || !describes_tables(segment)) {
            let mut header = *segment;
            header.p_offset = word(cut.moved(start) as u64);
            if segment.p_type(LE) == elf::PT_GNU_RELRO {
                let end = cut.moved(start + segment.p_filesz(LE) as usize);
                header.p_filesz = word((end - cut.moved(start)) as u64);
            }
            headers.push(header);
        }
        if Some(index) == last {
            for &(part, offset, address, size) in &program.segments {
                headers.push(ProgramHeader64::<LE> {
                    p_type: U32::new(LE, elf::PT_LOAD),
                    p_flags: U32::new(LE, part.flags().0),
                    p_offset: word(cut.moved(offset) as u64),
                    p_vaddr: word(address),
                    p_paddr: word(address),
                    p_filesz: word(size as u64),
                    p_memsz: word(size as u64),
                    p_align: word(PAGE),
                });
            }
        }
    }
    let count = headers.len();
    if count > image.segments.len() {
        return Err(bad_image("it has no room for the program's segments"));
    }
    for header in &mut headers {
        if header.p_type(LE) == elf::PT_PHDR {
            let size = word((count * size_of::<ProgramHeader64<LE>>()) as u64);
            (header.p_filesz, header.p_memsz) = (size, size);
        }
    }
    // The rest of the table is empty.
    let mut table = object::pod::bytes_of_slice(&headers).to_vec();
    table.resize(size_of_val(image.segments), 0);
    put(out, image.header.e_phoff(LE) as usize, &table)?;
    let field = std::mem::offset_of!(FileHeader64<LE>, e_phnum);
    put(out, field, &(count as u16).to_le_bytes())
}

/// Write what debuggers, profilers and other tools read: the image's sections
/// that are not loaded, the program's sections and one symbol table for both.
fn write_sections(
    image: &Image<'_>,
    program: &Program<'_>,
    cut: &Cut,
    out: &mut Vec<u8>,
    mut sections: Vec<Section>,
) -> Result<()> {
    let names_index = usize::from(image.header.e_shstrndx(LE));
    let first = sections.len();
    let gone = |index: &usize| cut.sections.contains(index) || cut.joined.contains_key(index);
    let parts: BTreeSet<_> = cut.joined.values().collect();
    let mut names = vec![0];
    for (index, section) in sections.iter_mut().enumerate().skip(1) {
        if !gone(&index) {
            let mut name = image.name(index)?;
            if parts.contains(&index) {
                let dot = name.iter().rposition(|&byte| byte == b'.');
                name = &name[..dot.unwrap_or(name.len())];
            }
            section.sh_name = U32::new(LE, names.len() as u32);
            names.extend(name);
            names.push(0);
        }
    }
    for &(part, offset, address, size) in &program.segments {
        let word = |value: u64| U64::new(LE, value);
        let half = |value: u32| U32::new(LE, value);
        sections.push(Section {
            sh_name: half(names.len() as u32),
            sh_type: half(elf::SHT_PROGBITS),
            sh_flags: word(u64::from(part.flags().1)),
            sh_addr: word(address),
            sh_offset: word(cut.moved(offset) as u64),
            sh_size: word(size as u64),
            sh_link: half(0),
            sh_info: half(0),
            sh_addralign: word(1),
            sh_entsize: word(0),
        });
        names.extend(part.name());
        names.push(0);
    }
    let (symbols, locals, strings) = symbols(image, program, cut, first)?;
    let table = |kind: u32| sections.iter().position(|s| s.sh_type(LE) == kind);
    let symbols_index = table(elf::SHT_SYMTAB).ok_or("no symbols")?;
    let strings_index = sections[symbols_index].sh_link(LE) as usize;
    sections[symbols_index].sh_info = U32::new(LE, locals);
    for (index, section) in sections.iter_mut().enumerate().take(first).skip(1) {
        let loaded = section.sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0;
        if gone(&index) {
            continue;
        }
        if loaded || section.sh_type(LE) == elf::SHT_NOBITS {
            let offset = cut.moved(section.sh_offset(LE) as usize);
            section.sh_offset = U64::new(LE, offset as u64);
            continue;
        }
        let bytes = if index == symbols_index {
            object::pod::bytes_of_slice(&symbols)
        } else if index == strings_index {
            &strings
        } else if index == names_index {
            &names
        } else {
            let at = place(section, image.data);
            &image.data[at.ok_or_else(|| bad_image("a section is outside the file"))?]
        };
        out.resize(out.len().next_multiple_of(8), 0);
        section.sh_offset = U64::new(LE, out.len() as u64);
        section.sh_size = U64::new(LE, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }
    out.resize(out.len().next_multiple_of(8), 0);
    let stays = |(index, _): &(usize, Section)| !gone(index);
    let sections = sections.into_iter().enumerate().filter(stays);
    let sections: Vec<_> = sections
        .map(|(_, mut section)| {
            let link = cut.index(section.sh_link(LE) as usize);
            section.sh_link = U32::new(LE, link as u32);
            if section.sh_flags(LE) & u64::from(elf::SHF_INFO_LINK) != 0 {
                let info = cut.index(section.sh_info(LE) as usize);
                section.sh_info = U32::new(LE, info as u32);
            }
            section
        })
        .collect();
    let mut header = *image.header;
    header.e_shstrndx = U16::new(LE, cut.index(names_index) as u16);
    // Written with the segments.
    let count = std::mem::offset_of!(FileHeader64<LE>, e_phnum);
    header.e_phnum = read(out, count).ok_or("no file header")?;
    header.e_shoff = U64::new(LE, out.len() as u64);
    header.e_shnum = U16::new(LE, sections.len() as u16);
    out.extend_from_slice(object::pod::bytes_of_slice(&sections));
    put(out, 0, bytes_of(&header))
}

/// Symbols with the local ones first, how many those are, and their names.
fn symbols(
    image: &Image<'_>,
    program: &Program<'_>,
    cut: &Cut,
    first: usize,
) -> Result<(Vec<Symbol>, u32, Vec<u8>)> {
    let mut strings = Vec::with_capacity(image.strings.len());
    strings.push(0);
    let (mut locals, mut globals) = (Vec::new(), Vec::new());
    for (index, symbol) in image.symbols.iter().enumerate() {
        // A table starts with an empty symbol. The global names are those that
        // programs and the C library use.
        if !cut.symbols && index > 0 && symbol.st_bind() == elf::STB_LOCAL {
            continue;
        }
        let name = string(image.strings, symbol.st_name(LE)).unwrap_or_default();
        let supplied = program.defined.contains_key(name) && symbol.st_bind() != elf::STB_LOCAL;
        if supplied && symbol.st_shndx(LE) == elf::SHN_UNDEF {
            continue;
        }
        let section = symbol.st_shndx(LE);
        let mut symbol = *symbol;
        if section < elf::SHN_LORESERVE {
            if cut.sections.contains(&usize::from(section)) {
                continue;
            }
            symbol.st_shndx = U16::new(LE, cut.index(section.into()) as u16);
        }
        symbol.st_name = U32::new(LE, 0);
        if !name.is_empty() {
            symbol.st_name = U32::new(LE, strings.len() as u32);
            strings.extend(name);
            strings.push(0);
        }
        if supplied {
            // An opening: the name now belongs to the program's function.
            symbol.st_info = (elf::STB_LOCAL << 4) | symbol.st_type();
        }
        if symbol.st_bind() == elf::STB_LOCAL {
            locals.push(symbol);
        } else {
            globals.push(symbol);
        }
    }
    for object in &program.objects {
        for symbol in object.symbols.iter().skip(1) {
            let name = object.name(symbol)?;
            let kind = symbol.st_type();
            let skip = kind == elf::STT_SECTION || kind == elf::STT_FILE;
            if skip || name.is_empty() || symbol.st_shndx(LE) == elf::SHN_UNDEF {
                continue;
            }
            let address = object.address(symbol)?;
            let section = program
                .segments
                .iter()
                .position(|&(_, _, start, size)| (start..=start + size as u64).contains(&address));
            let section = section.ok_or("a symbol is outside the program")?;
            let mut symbol = *symbol;
            symbol.st_name = U32::new(LE, strings.len() as u32);
            symbol.st_shndx = U16::new(LE, cut.index(first + section) as u16);
            symbol.st_value = U64::new(LE, address);
            strings.extend(name);
            strings.push(0);
            if symbol.st_bind() == elf::STB_LOCAL {
                locals.push(symbol);
            } else {
                globals.push(symbol);
            }
        }
    }
    let count = locals.len() as u32;
    locals.append(&mut globals);
    Ok((locals, count, strings))
}

/// Check a new image when a distribution is made: what it needs from the host,
/// how it is protected, and that a small program can be connected to it.
pub fn check_image(data: &[u8]) -> Result<()> {
    let image = Image::parse(data)?;
    let needed = needed_versions(&image)?;
    let versions = image.sections(elf::SHT_GNU_VERSYM).next();
    let versions = versions.and_then(|s| table::<U16<LE>>(s, data));
    for (library, number, version) in needed
        .iter()
        .flat_map(|need| need.versions.iter().map(|v| (need.library, v.0, v.1)))
    {
        let parts = |prefix: &str| {
            let version = std::str::from_utf8(version).ok()?.strip_prefix(prefix)?;
            let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
            Some((parts.next()??, parts.next()??))
        };
        let old_enough = parts("GLIBC_").is_some_and(|v| v <= OLDEST_GLIBC)
            || parts("GCC_").is_some_and(|v| v <= NEWEST_LIBGCC);
        if !old_enough {
            let users = image.imports.iter().zip(versions.unwrap_or_default());
            let users = users.filter(|(_, v)| v.get(LE) == number);
            let users: Vec<_> = users
                .filter_map(|(symbol, _)| string(image.import_names, symbol.st_name(LE)))
                .map(text)
                .collect();
            return Err(bad_image(format!(
                "{} needs {} of {}, but programs must run with glibc {}.{}; \
                 make the distribution on a system with an older C library",
                users.join(", "),
                text(version),
                text(library),
                OLDEST_GLIBC.0,
                OLDEST_GLIBC.1
            )));
        }
    }
    let segment = |kind| image.segments.iter().any(|s| s.p_type(LE) == kind);
    let dynamic = image.sections(elf::SHT_DYNAMIC).next();
    let dynamic = dynamic.and_then(|s| table::<Dyn64<LE>>(s, data));
    let flags = dynamic.unwrap_or_default().iter();
    let mut flags = flags.filter(|entry| entry.d_tag(LE) == u64::from(elf::DT_FLAGS_1));
    let wanted = u64::from(elf::DF_1_NOW | elf::DF_1_PIE);
    if !segment(elf::PT_GNU_RELRO) || !flags.any(|entry| entry.d_val(LE) & wanted == wanted) {
        return Err(bad_image("it is not bound and protected at start"));
    }
    for form in Form::ALL {
        supplied(&image, form.symbol().as_bytes()).map_err(bad_image)?;
    }
    if supplied(&image, b"nc_effect_text_v1").is_ok() {
        supplied(&image, Form::FlatStop.symbol().as_bytes()).map_err(bad_image)?;
    } else {
        supplied(&image, Form::Bench.symbol().as_bytes()).map_err(bad_image)?;
    }
    // A program with one group of functions keeps every section that names it,
    // and everything that is not a piece.
    let groups: BTreeSet<_> = image.functions.values().copied().collect();
    let groups = groups.into_iter();
    for (groups, symbols) in groups.flat_map(|groups| [(groups, true), (groups, false)]) {
        let unused = image.unused(groups, symbols);
        let (mut out, mut sections) = (data[..image.loaded].to_vec(), image.sections.to_vec());
        let free = drop_relocations(&image, &unused, &mut out, &mut sections)?;
        let gaps = image.gaps(&unused, free, usize::MAX)?;
        for (index, section) in sections.iter().enumerate() {
            let loaded = section.sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0;
            let needed = loaded && section.sh_type(LE) != elf::SHT_NOBITS;
            if needed && !unused.contains(&index) {
                let place = place(section, data).ok_or_else(|| bad_image("a section"))?;
                if gaps
                    .iter()
                    .any(|Gap(g)| g.start < place.end && place.start < g.end)
                {
                    return Err(bad_image("a gap reaches into a section that stays"));
                }
            }
        }
    }
    let [kernel, metadata] = sample()?;
    for symbols in [true, false] {
        let finished = finish(data, &[&kernel, &metadata], symbols)?;
        super::executable::inspect(&finished)?;
    }
    Ok(())
}

/// The objects of a program with one function that only returns.
fn sample() -> Result<[Vec<u8>; 2]> {
    use crate::native_ssa::launcher::object::{SecondRun, Shim, write};
    use object::{SymbolFlags, SymbolKind, SymbolScope, write};
    let mut kernel = write::Object::new(
        object::BinaryFormat::Elf,
        object::Architecture::X86_64,
        object::Endianness::Little,
    );
    let section = kernel.section_id(write::StandardSection::Text);
    kernel.append_section_data(section, &[0x31, 0xc0, 0xc3], 16); // xor %eax,%eax; ret
    kernel.add_symbol(write::Symbol {
        name: b"tessera_fn_0".to_vec(),
        value: 0,
        size: 3,
        kind: SymbolKind::Text,
        scope: SymbolScope::Dynamic,
        weak: false,
        section: write::SymbolSection::Section(section),
        flags: SymbolFlags::None,
    });
    let kernel = kernel.write().map_err(|e| e.to_string())?;
    // Most launchers do not read this.
    let second_run = SecondRun {
        plan: vec![],
        symbols: vec![],
    };
    let metadata = write(Shim::Entry(0), Some(&[]), wire::MAGIC, Some(&second_run))?;
    Ok([kernel, metadata])
}
