//! Divide the constants that a linker merges (bn-h6exp).
//!
//! The compiler puts all short texts of a launcher into one section, and all
//! numbers of one size into another. So a program would have them all. Here each
//! constant goes to a section with others of the same owners, which
//! `build_pieces.rs` then treats like any other. What everybody needs stays where
//! it was, and a linker still merges that. Equal constants become one here,
//! because no linker does it between the new sections.
//!
//! [`compare`] tests the result without the owners: every reference must reach the
//! same bytes as before.
use super::{EVERYBODY, Launcher, Owners, unwinding};
use object::{
    LittleEndian as LE,
    elf::{self, FileHeader64, Rela64, SectionHeader64, Sym64},
    endian::{I64, U16, U32, U64},
    pod::{bytes_of, slice_from_bytes},
    read::elf::{Rela, SectionHeader, Sym},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::{
        Bound::{Excluded, Included},
        Range,
    },
};

type Section = SectionHeader64<LE>;
type Symbol = Sym64<LE>;
type Entry = Rela64<LE>;

const RELA: usize = size_of::<Entry>();
const SYMBOL: usize = size_of::<Symbol>();

fn merged(section: &Section) -> bool {
    let flags = u64::from(elf::SHF_MERGE | elf::SHF_ALLOC);
    section.sh_flags(LE) & flags == flags && section.sh_type(LE) == elf::SHT_PROGBITS
}

fn texts(section: &Section) -> bool {
    section.sh_flags(LE) & u64::from(elf::SHF_STRINGS) != 0
}

/// Of one constant. A section can have more, but a linker that merges it gives a
/// number no more than its size.
fn alignment(section: &Section) -> usize {
    let whole = section.sh_addralign(LE).max(1) as usize;
    if texts(section) {
        whole
    } else {
        whole.min(section.sh_entsize(LE) as usize)
    }
}

fn place(section: &Section) -> Range<usize> {
    let start = section.sh_offset(LE) as usize;
    start..start + section.sh_size(LE) as usize
}

/// The symbols and the relocations of an object.
struct Parts<'a> {
    launcher: Launcher<'a>,
    data: &'a [u8],
    table: usize,
    symbols: &'a [Symbol],
    /// Section of the relocations, and those.
    relocations: Vec<(usize, &'a [Entry])>,
}

impl<'a> Parts<'a> {
    fn parse(data: &'a [u8]) -> Result<Self, String> {
        let launcher = Launcher::parse(data)?;
        let sections = launcher.sections;
        let table = sections
            .iter()
            .position(|s| s.sh_type(LE) == elf::SHT_SYMTAB);
        let table = table.ok_or("launcher object: no symbols")?;
        let bad = |()| "launcher object: damaged table".to_owned();
        let symbols = &data[place(&sections[table])];
        let symbols = slice_from_bytes(symbols, symbols.len() / SYMBOL)
            .map_err(bad)?
            .0;
        let mut relocations = Vec::new();
        for (index, section) in sections.iter().enumerate() {
            if section.sh_type(LE) == elf::SHT_RELA {
                let entries = &data[place(section)];
                let entries = slice_from_bytes(entries, entries.len() / RELA);
                relocations.push((index, entries.map_err(bad)?.0));
            }
        }
        Ok(Self {
            launcher,
            data,
            table,
            symbols,
            relocations,
        })
    }

    /// Where a relocation points: a section, and where a constant is there. A
    /// reference by a name is to the constant that has the name. One by section is
    /// to a place. There an instruction with a number after the address, of up to
    /// four bytes, leaves the place open: it is one of the range.
    fn target(&self, entry: &Entry) -> Result<Option<(usize, Range<usize>)>, String> {
        let symbol = self.symbols.get(entry.r_sym(LE, false) as usize);
        let symbol = symbol.ok_or("launcher object: a relocation has no symbol")?;
        let section = symbol.st_shndx(LE);
        if section == elf::SHN_UNDEF || section >= elf::SHN_LORESERVE {
            return Ok(None);
        }
        let at = symbol.st_value(LE) as usize;
        let range = if symbol.st_type() != elf::STT_SECTION {
            at..at
        } else {
            let to = at.wrapping_add_signed(entry.r_addend(LE) as isize);
            match entry.r_type(LE, false) {
                elf::R_X86_64_64 => to..to,
                elf::R_X86_64_PC32 | elf::R_X86_64_PLT32 => to.wrapping_add(4)..to.wrapping_add(8),
                kind => {
                    if merged(&self.launcher.sections[usize::from(section)]) {
                        return Err(format!("a constant has a relocation of type {kind}"));
                    }
                    to..to
                }
            }
        };
        Ok(Some((usize::from(section), range)))
    }
}

/// A constant of a merged section, or a few neighbours that must stay together.
struct Constant {
    section: usize,
    place: Range<usize>,
    owners: Owners,
}

/// The new place of a constant: a section, its index in `Divided::sections` or
/// none for the old one, and an offset.
type Moved = (Option<usize>, usize);

/// Give each constant its owners.
fn constants(parts: &Parts<'_>) -> Result<Vec<Constant>, String> {
    let launcher = &parts.launcher;
    // Where constants begin.
    let mut starts: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (index, section) in launcher.sections.iter().enumerate() {
        if !merged(section) {
            continue;
        }
        let bytes = &parts.data[place(section)];
        let size = section.sh_entsize(LE) as usize;
        let found = if texts(section) {
            if size != 1 || bytes.last().is_some_and(|&byte| byte != 0) {
                return Err("launcher object: texts of an unknown kind".into());
            }
            let ends = (0..bytes.len()).filter(|&at| bytes[at] == 0);
            [0].into_iter()
                .chain(ends.map(|at| at + 1))
                .filter(|&at| at < bytes.len())
                .collect()
        } else {
            if size == 0 || !bytes.len().is_multiple_of(size) {
                return Err("launcher object: constants of an unknown size".into());
            }
            (0..bytes.len()).step_by(size).collect()
        };
        starts.insert(index, found);
    }
    // What a reference may reach stays together.
    let mut references: Vec<(usize, usize, usize)> = Vec::new();
    for (index, entries) in &parts.relocations {
        let from = launcher.sections[*index].sh_info(LE) as usize;
        let loaded = launcher.sections[from].sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0;
        for entry in *entries {
            let Some((to, range)) = parts.target(entry)? else {
                continue;
            };
            let Some(starts) = starts.get_mut(&to) else {
                continue;
            };
            if !loaded || unwinding(launcher.names[from]) || starts.is_empty() {
                return Err("launcher object: an unknown reference to a constant".into());
            }
            let first = *starts
                .range(..=range.start)
                .next_back()
                .ok_or("no constant")?;
            let within: Vec<_> = starts
                .range((Excluded(first), Included(range.end)))
                .copied()
                .collect();
            for start in within {
                starts.remove(&start);
            }
            references.push((from, to, range.start));
        }
    }
    let mut found = Vec::new();
    for (&section, starts) in &starts {
        let end = launcher.sections[section].sh_size(LE) as usize;
        let ends = starts.iter().copied().skip(1).chain([end]);
        found.extend(
            starts
                .iter()
                .copied()
                .zip(ends)
                .map(|(start, end)| Constant {
                    section,
                    place: start..end,
                    owners: 0,
                }),
        );
    }
    let known: BTreeMap<_, _> = (found.iter().enumerate())
        .map(|(index, constant)| ((constant.section, constant.place.start), index))
        .collect();
    let owners = launcher.owners()?;
    for (from, to, at) in references {
        let constant = known.range(..=(to, at)).next_back().ok_or("no constant")?.1;
        found[*constant].owners |= owners[from];
    }
    Ok(found)
}

/// Copy a launcher object, with a section for the constants of each set of owners.
pub(super) fn divide(data: &[u8]) -> Result<Vec<u8>, String> {
    let parts = Parts::parse(data)?;
    let old = parts.launcher.sections;
    let mut constants = constants(&parts)?;
    // Equal ones are one constant, of all their owners.
    let mut equal: HashMap<(usize, &[u8]), Owners> = HashMap::new();
    let bytes = |constant: &Constant| {
        let start = place(&old[constant.section]).start;
        &data[start + constant.place.start..start + constant.place.end]
    };
    for constant in &constants {
        *equal
            .entry((constant.section, bytes(constant)))
            .or_default() |= constant.owners;
    }
    for constant in &mut constants {
        constant.owners = equal[&(constant.section, bytes(constant))];
    }
    // Section and owners, and the contents.
    let mut sections: Vec<(usize, Owners, Vec<u8>)> = Vec::new();
    let mut index = HashMap::new();
    let mut stay: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut moved: BTreeMap<(usize, usize), Moved> = BTreeMap::new();
    let mut have: HashMap<(usize, &[u8]), Moved> = HashMap::new();
    for constant in &constants {
        let key = (constant.section, bytes(constant));
        let to = *have.entry(key).or_insert_with(|| {
            let group = (constant.section, constant.owners);
            let (section, contents) = if constant.owners == EVERYBODY {
                (None, stay.entry(constant.section).or_default())
            } else {
                let at = *index.entry(group).or_insert_with(|| {
                    sections.push((group.0, group.1, Vec::new()));
                    sections.len() - 1
                });
                (Some(at), &mut sections[at].2)
            };
            let align = alignment(&old[constant.section]);
            contents.resize(contents.len().next_multiple_of(align), 0);
            let at = contents.len();
            contents.extend_from_slice(key.1);
            (section, at)
        });
        moved.insert((constant.section, constant.place.start), to);
    }
    // The new place of an old one.
    let find = |section: usize, at: usize| -> Option<Moved> {
        let (&(of, start), &(to, new)) = moved.range(..=(section, at)).next_back()?;
        (of == section).then_some((to, new + (at - start)))
    };
    let first = old.len();
    let count = first + sections.len();
    if count >= usize::from(elf::SHN_LORESERVE) {
        return Err("launcher object: too many sections".into());
    }

    let mut out = data.to_vec();
    let word = |value: usize| U64::new(LE, value as u64);
    let mut headers = old.to_vec();
    for (section, header) in old.iter().enumerate().filter(|(_, s)| merged(s)) {
        // What stays is never more than there was.
        let contents = stay.remove(&section).unwrap_or_default();
        let start = place(header).start;
        out[start..start + contents.len()].copy_from_slice(&contents);
        headers[section].sh_size = word(contents.len());
    }
    for (section, _, contents) in &sections {
        out.resize(out.len().next_multiple_of(64), 0);
        let mut header = old[*section];
        header.sh_flags = U64::new(LE, u64::from(elf::SHF_ALLOC));
        header.sh_entsize = word(0);
        header.sh_offset = word(out.len());
        header.sh_size = word(contents.len());
        headers.push(header);
        out.extend_from_slice(contents);
    }

    // Local symbols come first, so those of the new sections go between.
    let locals = old[parts.table].sh_info(LE) as usize;
    let mut symbols = parts.symbols.to_vec();
    for symbol in &mut symbols {
        let section = usize::from(symbol.st_shndx(LE));
        let known = section < first && merged(&old[section]);
        if known && symbol.st_type() != elf::STT_SECTION {
            let (to, at) = find(section, symbol.st_value(LE) as usize).ok_or("a lost symbol")?;
            symbol.st_value = word(at);
            if let Some(to) = to {
                symbol.st_shndx = U16::new(LE, (first + to) as u16);
            }
        }
    }
    let more = (first..count).map(|section| Symbol {
        st_name: U32::new(LE, 0),
        st_info: elf::STT_SECTION,
        st_other: 0,
        st_shndx: U16::new(LE, section as u16),
        st_value: word(0),
        st_size: word(0),
    });
    symbols.splice(locals..locals, more);
    out.resize(out.len().next_multiple_of(8), 0);
    headers[parts.table].sh_offset = word(out.len());
    headers[parts.table].sh_size = word(symbols.len() * SYMBOL);
    headers[parts.table].sh_info = U32::new(LE, (locals + sections.len()) as u32);
    out.extend_from_slice(object::pod::bytes_of_slice(&symbols));
    let renumbered = |symbol: usize| {
        if symbol < locals {
            symbol
        } else {
            symbol + sections.len()
        }
    };
    for (index, header) in old.iter().enumerate() {
        match header.sh_type(LE) {
            elf::SHT_GROUP => {
                let symbol = renumbered(header.sh_info(LE) as usize);
                headers[index].sh_info = U32::new(LE, symbol as u32);
            }
            // It has numbers of symbols too.
            elf::SHT_SYMTAB_SHNDX => return Err("launcher object: more symbols".into()),
            _ => {}
        }
    }

    for (index, entries) in &parts.relocations {
        let start = place(&old[*index]).start;
        for (at, entry) in entries.iter().enumerate() {
            let mut symbol = entry.r_sym(LE, false) as usize;
            let mut entry = *entry;
            let target = parts.target(&entry)?;
            let by_section = parts.symbols[symbol].st_type() == elf::STT_SECTION;
            symbol = renumbered(symbol);
            if let Some((section, range)) = target
                && by_section
                && merged(&old[section])
            {
                let (to, new) = find(section, range.start).ok_or("a lost constant")?;
                let distance = new as i64 - range.start as i64;
                entry.r_addend = I64::new(LE, entry.r_addend(LE) + distance);
                if let Some(to) = to {
                    symbol = locals + to;
                }
            }
            let kind = u64::from(entry.r_type(LE, false));
            entry.r_info = U64::new(LE, (symbol as u64) << 32 | kind);
            let at = start + at * RELA;
            out[at..at + RELA].copy_from_slice(bytes_of(&entry));
        }
    }

    out.resize(out.len().next_multiple_of(8), 0);
    let mut header: FileHeader64<LE> = *parts.launcher.header;
    header.e_shoff = word(out.len());
    header.e_shnum = U16::new(LE, count as u16);
    out[..size_of_val(&header)].copy_from_slice(bytes_of(&header));
    out.extend_from_slice(object::pod::bytes_of_slice(&headers));
    compare(data, &out)?;
    // The pieces get their owners from the references again, so a mistake here
    // would only make programs larger, and nobody would notice.
    let owners = Launcher::parse(&out)?.owners()?;
    let meant = sections.iter().map(|(_, owners, _)| *owners);
    if !meant.eq(owners[first..].iter().copied()) {
        return Err("the constants were divided wrongly: other owners".into());
    }
    Ok(out)
}

/// Whether every relocation of the second object is of the same kind at the same
/// place as in the first, and reaches the same bytes or the same symbol.
pub(super) fn compare(before: &[u8], after: &[u8]) -> Result<(), String> {
    let (before, after) = (Parts::parse(before)?, Parts::parse(after)?);
    let wrong = |what: &str| Err(format!("the constants were divided wrongly: {what}"));
    if before.relocations.len() != after.relocations.len() {
        return wrong("relocations");
    }
    let name = |parts: &Parts<'_>, symbol: &Symbol| {
        let strings = parts.launcher.sections[parts.table].sh_link(LE) as usize;
        let strings = &parts.data[place(&parts.launcher.sections[strings])];
        super::string(strings, symbol.st_name(LE)).to_vec()
    };
    for ((index, old), (same, new)) in before.relocations.iter().zip(&after.relocations) {
        if index != same || old.len() != new.len() {
            return wrong("relocations");
        }
        for (old, new) in old.iter().zip(*new) {
            let kind = |entry: &Entry| (entry.r_offset(LE), entry.r_type(LE, false));
            let symbol =
                |parts: &Parts<'_>, entry: &Entry| parts.symbols[entry.r_sym(LE, false) as usize];
            let (was, is) = (symbol(&before, old), symbol(&after, new));
            if kind(old) != kind(new) || name(&before, &was) != name(&after, &is) {
                return wrong("a relocation");
            }
            let (from, to) = (before.target(old)?, after.target(new)?);
            let constant = |target: &Option<(usize, Range<usize>)>| {
                let section = target.as_ref().map(|t| &before.launcher.sections[t.0]);
                section.is_some_and(merged)
            };
            if !constant(&from) {
                if from != to || old.r_addend(LE) != new.r_addend(LE) {
                    return wrong("another reference");
                }
                continue;
            }
            let (Some((section, from)), Some((other, to))) = (from, to) else {
                return wrong("a missing constant");
            };
            let header = &before.launcher.sections[section];
            let all = &before.data[place(header)];
            let new = &after.data[place(&after.launcher.sections[other])];
            // To the end of what an instruction may read there.
            let end = |bytes: &[u8], at: usize| {
                if texts(header) {
                    let rest = bytes.get(at..)?;
                    Some(at + rest.iter().position(|&byte| byte == 0)? + 1)
                } else {
                    let size = header.sh_entsize(LE) as usize;
                    Some((at / size + 1) * size)
                }
            };
            let align = alignment(header);
            let same = after.launcher.sections[other].sh_addralign(LE) == header.sh_addralign(LE);
            if from.len() != to.len() || !same || from.start % align != to.start % align {
                return wrong("a constant");
            }
            for (from, to) in (from.start..=from.end).zip(to.start..=to.end) {
                // Behind the last constant there is nothing to compare.
                let Some(end) = end(all, from).filter(|&end| end <= all.len()) else {
                    continue;
                };
                if new.get(to..to + (end - from)) != Some(&all[from..end]) {
                    return wrong("other bytes");
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn wrong_constants_are_noticed(data: &[u8]) {
        let good = divide(data).unwrap();
        compare(data, &good).unwrap();
        let (before, after) = (Parts::parse(data).unwrap(), Parts::parse(&good).unwrap());
        let mut tried = [0; 3];
        let mut bad = good.clone();
        let mut change = |at: usize, kind: usize| {
            bad[at] ^= 1;
            assert!(compare(data, &bad).is_err(), "{at:#x} {kind}");
            bad[at] ^= 1;
            tried[kind] += 1;
        };
        let tables = before.relocations.iter().zip(&after.relocations);
        let entries = tables.flat_map(|((index, old), (_, new))| {
            let start = place(&after.launcher.sections[*index]).start;
            (old.iter().zip(*new).enumerate()).map(move |(at, both)| (start + at * RELA, both))
        });
        let known = entries.filter(|(_, (old, _))| {
            let target = before.target(old).unwrap();
            target.is_some_and(|(section, _)| merged(&before.launcher.sections[section]))
        });
        for (at, (_, new)) in known.step_by(41) {
            let (section, place_of) = after.target(new).unwrap().unwrap();
            let symbol = &after.symbols[new.r_sym(LE, false) as usize];
            if symbol.st_type() == elf::STT_SECTION {
                change(at + 16, 0); // Its number.
            }
            // Its symbol, or the constant.
            change(at + 12, 1);
            let start = place(&after.launcher.sections[section]).start;
            change(start + place_of.start, 2);
        }
        assert!(tried.iter().all(|&tried| tried > 5), "{tried:?}");
        numbers_behind_an_address(data);
    }

    /// An instruction with a number of four bytes after an address: its relocation
    /// is four bytes lower. If it names only the section, it looks like one to the
    /// constant before the right one, so both must stay together. The launchers
    /// hardly have such references, so this makes some.
    fn numbers_behind_an_address(data: &[u8]) {
        let parts = Parts::parse(data).unwrap();
        let sections = parts.launcher.sections;
        let numbers = |symbol: &Symbol| {
            let section = sections.get(usize::from(symbol.st_shndx(LE)))?;
            (merged(section) && !texts(section)).then_some(section)
        };
        let mut tried = 0;
        for (index, entries) in &parts.relocations {
            for (at, entry) in entries.iter().enumerate().step_by(53) {
                let symbol = &parts.symbols[entry.r_sym(LE, false) as usize];
                let relative = entry.r_type(LE, false) == elf::R_X86_64_PC32;
                let start = symbol.st_value(LE) as usize;
                let size = numbers(symbol).map_or(0, |s| s.sh_entsize(LE) as usize);
                let named = symbol.st_type() != elf::STT_SECTION;
                if !relative || !named || size == 0 || start < size {
                    continue;
                }
                let whole = parts.symbols.iter().position(|other| {
                    other.st_type() == elf::STT_SECTION && other.st_shndx(LE) == symbol.st_shndx(LE)
                });
                let Some(whole) = whole else {
                    continue; // Nothing can name this section.
                };
                let mut entry = *entry;
                let kind = u64::from(entry.r_type(LE, false));
                entry.r_info = U64::new(LE, (whole as u64) << 32 | kind);
                entry.r_addend = I64::new(LE, start as i64 - 8);
                let mut changed = data.to_vec();
                let place_of = place(&sections[*index]).start + at * RELA;
                changed[place_of..place_of + RELA].copy_from_slice(bytes_of(&entry));
                divide(&changed).unwrap();
                let found = constants(&Parts::parse(&changed).unwrap()).unwrap();
                let section = usize::from(symbol.st_shndx(LE));
                let mut of_section = found.iter().filter(|c| c.section == section);
                let either = of_section.find(|c| c.place.contains(&(start - 4))).unwrap();
                assert!(
                    either.place.contains(&start),
                    "{start:#x}: {:x?}",
                    either.place
                );
                tried += 1;
            }
        }
        assert!(tried > 5, "{tried}");
    }
}
