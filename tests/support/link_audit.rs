//! Compare an executable from the builtin linker with one that a real linker
//! made from the same objects (bn-2gbg). Addresses differ, so everything is
//! compared by meaning: which function or constant each relocated place
//! reaches, what is loaded with which permissions, and what the loader is told.
use object::{
    LittleEndian as LE, elf,
    read::elf::{Dyn, FileHeader, ProgramHeader, Rela, SectionHeader, Sym, SymbolTable},
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Header = elf::FileHeader64<LE>;
type Section = elf::SectionHeader64<LE>;
type Symbol = elf::Sym64<LE>;

fn name(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What an address or a slot of the global offset table leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Address(u64),
    /// A symbol of a shared library, and its version.
    Import(String, String),
}

/// Type, import with its version, and addend.
type Relocation = (u32, Option<(String, String)>, u64);

struct Linked<'a> {
    label: &'a str,
    data: &'a [u8],
    header: &'a Header,
    segments: &'a [elf::ProgramHeader64<LE>],
    names: HashMap<String, Vec<u64>>,
    at: HashMap<u64, Vec<String>>,
    /// Run-time relocations by place: type, import and addend.
    relocations: BTreeMap<u64, Relocation>,
    dynamic: Vec<(u64, u64)>,
    needed: BTreeSet<String>,
}

impl<'a> Linked<'a> {
    fn parse(label: &'a str, data: &'a [u8]) -> Self {
        let header = Header::parse(data).unwrap();
        let segments = header.program_headers(LE, data).unwrap();
        let sections = header.sections(LE, data).unwrap();
        let (mut names, mut at) = (HashMap::new(), HashMap::new());
        let table = sections.symbols(LE, data, elf::SHT_SYMTAB).unwrap();
        for (index, symbol) in table.enumerate() {
            if [elf::STT_FUNC, elf::STT_OBJECT, elf::STT_NOTYPE].contains(&symbol.st_type())
                && symbol.st_shndx(LE) != elf::SHN_UNDEF
            {
                let text = name(table.symbol_name(LE, symbol).unwrap());
                let address = symbol.st_value(LE);
                names
                    .entry(text.clone())
                    .or_insert_with(Vec::new)
                    .push(address);
                at.entry(address).or_insert_with(Vec::new).push(text);
                // A symbol's section must contain it, for tools that ask.
                if symbol.st_shndx(LE) < elf::SHN_LORESERVE && symbol.st_type() != 0 {
                    let section = table.symbol_section(LE, symbol, index).unwrap().unwrap();
                    let section = sections.section(section).unwrap();
                    let range = section.sh_addr(LE)..=section.sh_addr(LE) + section.sh_size(LE);
                    assert!(range.contains(&address), "{label}: {symbol:?}");
                }
            }
        }
        let imports = sections.symbols(LE, data, elf::SHT_DYNSYM).unwrap();
        let versions = sections.versions(LE, data).unwrap();
        let mut relocations = BTreeMap::new();
        for section in sections.iter() {
            let loaded = section.sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0;
            let Some((entries, _)) = section.rela(LE, data).unwrap().filter(|_| loaded) else {
                continue;
            };
            for entry in entries {
                let import = entry.symbol(LE, false).map(|index| {
                    let symbol = imports.symbol(index).unwrap();
                    let version = versions.as_ref().and_then(|versions| {
                        let index = versions.version_index(LE, index);
                        versions.version(index).unwrap()
                    });
                    let version = version.map_or(String::new(), |v| name(v.name()));
                    (name(imports.symbol_name(LE, symbol).unwrap()), version)
                });
                let value = (entry.r_type(LE, false), import, entry.r_addend(LE) as u64);
                assert!(relocations.insert(entry.r_offset(LE), value).is_none());
            }
        }
        let (entries, strings) = sections.dynamic(LE, data).unwrap().unwrap();
        let strings = sections.strings(LE, data, strings).unwrap();
        let entries = entries.iter().map(|e| (e.d_tag(LE), e.d_val(LE)));
        let dynamic: Vec<_> = entries.take_while(|e| e.0 != 0).collect();
        let needed = dynamic
            .iter()
            .filter(|e| e.0 == u64::from(elf::DT_NEEDED))
            .map(|e| name(strings.get(e.1 as u32).unwrap()))
            // GNU ld names the loader; mold leaves it to the interpreter.
            .filter(|library| library != "ld-linux-x86-64.so.2")
            .collect();
        Self {
            label,
            data,
            header,
            segments,
            names,
            at,
            relocations,
            dynamic,
            needed,
        }
    }

    fn segment(&self, address: u64) -> &elf::ProgramHeader64<LE> {
        let found = self.segments.iter().find(|s| {
            s.p_type(LE) == elf::PT_LOAD
                && (s.p_vaddr(LE)..s.p_vaddr(LE) + s.p_memsz(LE)).contains(&address)
        });
        found.unwrap_or_else(|| panic!("{}: {address:#x} is not loaded", self.label))
    }

    fn bytes(&self, address: u64, size: usize) -> &'a [u8] {
        let segment = self.segment(address);
        let at = (address - segment.p_vaddr(LE) + segment.p_offset(LE)) as usize;
        &self.data[at..at + size]
    }

    fn operand(&self, place: u64) -> u64 {
        let value = i32::from_le_bytes(self.bytes(place, 4).try_into().unwrap());
        place.wrapping_add_signed(i64::from(value))
    }

    fn slot(&self, slot: u64) -> Target {
        match self.relocations.get(&slot) {
            Some((elf::R_X86_64_RELATIVE, None, address)) => Target::Address(*address),
            Some((elf::R_X86_64_GLOB_DAT | elf::R_X86_64_JUMP_SLOT, Some((name, version)), 0)) => {
                Target::Import(name.clone(), version.clone())
            }
            other => panic!("{}: slot {slot:#x} has {other:?}", self.label),
        }
    }

    /// Follow a jump through the global offset table, as in a call of a
    /// shared library, and the jump that opens an image.
    fn follow(&self, address: u64) -> Target {
        let code = self.bytes(address, 5);
        // A call table can start with a branch target marker.
        let marked = code[..4] == [0xf3, 0x0f, 0x1e, 0xfa];
        let mut start = address + if marked { 4 } else { 0 };
        // mold also stores the entry's number: `mov $n,%r11d`.
        if self.bytes(start, 2) == [0x41, 0xbb] {
            start += 6;
        }
        if self.bytes(start, 2) == [0xff, 0x25] {
            return self.slot(self.operand(start + 2) + 4);
        }
        let named =
            |a: u64, name: &str| self.at.get(&a).is_some_and(|n| n.iter().any(|n| n == name));
        if code[0] == 0xe9 {
            let next = self.operand(address + 1) + 4;
            for opening in ["tessera_launcher_entry_v1", "tessera_task_entry_v1"] {
                if named(address, opening) && named(next, opening) {
                    return Target::Address(next);
                }
            }
        }
        Target::Address(address)
    }

    /// What the operand at a relocated place reaches, without its addend.
    fn target(&self, place: u64, kind: u32, addend: i64) -> Target {
        let symbol = self.operand(place).wrapping_add_signed(-addend);
        match kind {
            elf::R_X86_64_PC32 | elf::R_X86_64_PLT32 => self.follow(symbol),
            elf::R_X86_64_GOTPCREL | elf::R_X86_64_GOTPCRELX | elf::R_X86_64_REX_GOTPCRELX => {
                match *self.bytes(place - 2, 2) {
                    [0x8d, _] | [0x67, 0xe8] => self.follow(symbol),
                    [0x8b, _] | [0xff, 0x15] => match self.slot(symbol) {
                        Target::Address(address) => self.follow(address),
                        import => import,
                    },
                    ref code => panic!("{}: {code:x?} at {place:#x}", self.label),
                }
            }
            _ => panic!("relocation type {kind}"),
        }
    }

    fn dynamic(&self, tag: u32) -> Option<u64> {
        let found = self.dynamic.iter().find(|e| e.0 == u64::from(tag));
        found.map(|e| e.1)
    }

    /// The functions that run before `main` or after it.
    fn array(&self, start: u32, size: u32) -> Vec<Vec<String>> {
        let start = self.dynamic(start).unwrap_or(0);
        let places = (0..self.dynamic(size).unwrap_or(0) / 8).map(|i| start + i * 8);
        let functions = places.map(|place| match self.slot(place) {
            Target::Address(address) => self.at[&address].clone(),
            import => panic!("{import:?}"),
        });
        functions.collect()
    }

    /// Whether nothing can change an address once the program runs.
    fn protected(&self, address: u64) -> bool {
        let relro = self
            .segments
            .iter()
            .find(|s| s.p_type(LE) == elf::PT_GNU_RELRO);
        let relro = relro.expect("relro");
        // The loader protects whole pages.
        let end = (relro.p_vaddr(LE) + relro.p_memsz(LE)) / 4096 * 4096;
        self.segment(address).p_flags(LE) & elf::PF_W == 0
            || (relro.p_vaddr(LE) / 4096 * 4096..end).contains(&address)
    }
}

struct Object<'a> {
    data: &'a [u8],
    sections: object::read::elf::SectionTable<'a, Header>,
    symbols: SymbolTable<'a, Header>,
}

impl<'a> Object<'a> {
    fn parse(data: &'a [u8]) -> Self {
        let sections = Header::parse(data).unwrap().sections(LE, data).unwrap();
        let symbols = sections.symbols(LE, data, elf::SHT_SYMTAB).unwrap();
        Self {
            data,
            sections,
            symbols,
        }
    }

    fn name(&self, symbol: &Symbol) -> String {
        name(self.symbols.symbol_name(LE, symbol).unwrap())
    }

    /// Loaded sections with their relocations.
    fn relocated(&self) -> Vec<(usize, &'a [elf::Rela64<LE>])> {
        let mut found = Vec::new();
        for section in self.sections.iter() {
            if let Some((entries, _)) = section.rela(LE, self.data).unwrap() {
                let index = section.info_link(LE);
                let of = self.sections.section(index).unwrap();
                let unwind = self.sections.section_name(LE, of).unwrap() == b".eh_frame";
                if of.sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0 && !unwind {
                    found.push((index.0, entries));
                }
            }
        }
        found
    }

    fn section(&self, index: usize) -> &'a Section {
        self.sections.section(object::SectionIndex(index)).unwrap()
    }
}

/// What was compared, so that a caller can see that it was not nothing.
#[derive(Default, Debug)]
pub struct Compared {
    pub references: usize,
    pub calls: usize,
    /// Sections that the reference left out, since nothing uses them.
    pub dropped: usize,
    pub bytes: usize,
}

/// Panic with the first difference between `finished` and `reference`.
pub fn audit(
    image: &[u8],
    finished: &[u8],
    reference: &[u8],
    program: &[&[u8]],
    launcher: &[u8],
) -> Compared {
    let files = [
        Linked::parse("builtin", finished),
        Linked::parse("reference", reference),
    ];
    let mut compared = Compared::default();
    for object in program {
        sections(&files, &Object::parse(object), &mut compared);
    }
    launcher_references(&files, &Object::parse(launcher), &mut compared);
    loaded(&files);
    unchanged(image, finished);
    compared
}

/// Every reference in the program's own sections, and their other bytes.
fn sections(files: &[Linked<'_>; 2], object: &Object<'_>, compared: &mut Compared) {
    // Where each file has each section: through a symbol, or else through the
    // first reference to it.
    let mut bases: [BTreeMap<usize, u64>; 2] = Default::default();
    // A real linker drops a function that nothing calls. Ours keeps it.
    let mut dropped = BTreeSet::new();
    for (file, bases) in files.iter().zip(&mut bases) {
        for symbol in object.symbols.iter() {
            let index = usize::from(symbol.st_shndx(LE));
            let global = symbol.st_bind() == elf::STB_GLOBAL && symbol.st_shndx(LE) != 0;
            if global {
                let name = object.name(symbol);
                let Some(addresses) = file.names.get(&name) else {
                    assert_eq!(file.label, "reference", "{name} is missing");
                    dropped.insert(index);
                    continue;
                };
                let program = addresses
                    .iter()
                    .filter(|&&a| file.follow(a) == Target::Address(a));
                let [address] = program.collect::<Vec<_>>()[..] else {
                    panic!("{}: {name} is at {addresses:x?}", file.label);
                };
                let base = address - symbol.st_value(LE);
                assert_eq!(*bases.entry(index).or_insert(base), base, "{name}");
            }
        }
    }
    let mut waiting = object.relocated();
    let mut done = BTreeMap::new();
    while !waiting.is_empty() {
        let known = |index: &usize| bases.iter().all(|b| b.contains_key(index));
        let Some(next) = waiting.iter().position(|(index, _)| known(index)) else {
            break;
        };
        let (index, entries) = waiting.remove(next);
        for entry in entries {
            reference(files, object, &mut bases, index, entry);
            compared.references += 1;
        }
        done.insert(index, entries);
    }
    for (index, _) in &waiting {
        assert!(dropped.contains(index), "nothing reaches section {index}");
    }
    for index in bases[0].keys().copied().collect::<Vec<_>>() {
        // References add a section to both files, so this one has none.
        if !bases[1].contains_key(&index) {
            assert!(dropped.contains(&index), "section {index}");
            compared.dropped += 1;
            continue;
        }
        let section = object.section(index);
        let mut want = section.data(LE, object.data).unwrap().to_vec();
        let entries = done.get(&index).copied().unwrap_or_default();
        let code = section.sh_flags(LE) & u64::from(elf::SHF_EXECINSTR) != 0;
        for (file, bases) in files.iter().zip(&bases) {
            let mut have = file.bytes(bases[&index], want.len()).to_vec();
            for bytes in [&mut have, &mut want] {
                for entry in entries {
                    let kind = entry.r_type(LE, false);
                    let plain = kind == elf::R_X86_64_PC32 || kind == elf::R_X86_64_PLT32;
                    let at = entry.r_offset(LE) as usize;
                    bytes[at - if plain { 0 } else { 2 }..at + 4].fill(0);
                }
            }
            assert!(have == want, "{}: section {index} differs", file.label);
            let flags = file.segment(bases[&index]).p_flags(LE);
            assert_eq!(flags & elf::PF_X != 0, code, "{}: {index}", file.label);
            assert!(file.protected(bases[&index]), "{}: {index}", file.label);
        }
        compared.bytes += want.len();
    }
}

/// One reference must reach the same thing in both files.
fn reference(
    files: &[Linked<'_>; 2],
    object: &Object<'_>,
    bases: &mut [BTreeMap<usize, u64>; 2],
    index: usize,
    entry: &elf::Rela64<LE>,
) {
    let symbol = object
        .symbols
        .symbol(entry.symbol(LE, false).unwrap())
        .unwrap();
    let label = object.name(symbol);
    let (kind, addend) = (entry.r_type(LE, false), entry.r_addend(LE));
    let reached = [0, 1].map(|i| {
        let place = bases[i][&index] + entry.r_offset(LE);
        files[i].target(place, kind, addend)
    });
    if symbol.st_shndx(LE) == elf::SHN_UNDEF {
        for (file, target) in files.iter().zip(&reached) {
            let same = match target {
                Target::Address(address) => file.at[address].contains(&label),
                Target::Import(import, _) => *import == label,
            };
            assert!(same, "{}: {label} reaches {target:?}", file.label);
        }
        if let [Target::Import(_, ours), Target::Import(_, theirs)] = &reached {
            // glibc 2.35 renamed `hypot`; the older name has equal results and
            // lets a program run on glibc 2.34.
            if label != "hypot" {
                assert_eq!(ours, theirs, "version of {label}");
            }
        } else {
            let addresses = reached.iter().all(|t| matches!(t, Target::Address(_)));
            assert!(addresses, "{label}: {reached:?}");
        }
        return;
    }
    let target = usize::from(symbol.st_shndx(LE));
    let section = object.section(target);
    let merged = section.sh_flags(LE) & u64::from(elf::SHF_MERGE) != 0;
    let data = section.data(LE, object.data).unwrap();
    for (i, reached) in reached.iter().enumerate() {
        let &Target::Address(address) = reached else {
            panic!("{}: {label} is an import", files[i].label);
        };
        if merged {
            // Equal constants can share a place, so compare the constant.
            let plain = kind == elf::R_X86_64_PC32 && symbol.st_type() == elf::STT_SECTION;
            let extra = if plain { (addend + 4) as u64 } else { 0 };
            let start = (symbol.st_value(LE) + extra) as usize;
            let size = if section.sh_flags(LE) & u64::from(elf::SHF_STRINGS) != 0 {
                data[start..].iter().position(|&b| b == 0).unwrap() + 1
            } else {
                section.sh_entsize(LE) as usize
            };
            // `reached` excludes the addend, except for its first part.
            let address = address + extra;
            let found = files[i].bytes(address, size);
            assert_eq!(found, &data[start..start + size], "{}", files[i].label);
        } else {
            let base = address - symbol.st_value(LE);
            assert_eq!(*bases[i].entry(target).or_insert(base), base, "{label}");
        }
    }
}

/// Every place where the launcher uses the program.
fn launcher_references(files: &[Linked<'_>; 2], launcher: &Object<'_>, compared: &mut Compared) {
    let mut functions: HashMap<usize, Vec<(u64, u64, String)>> = HashMap::new();
    for symbol in launcher.symbols.iter() {
        if symbol.st_type() == elf::STT_FUNC && symbol.st_shndx(LE) != elf::SHN_UNDEF {
            let entry = (
                symbol.st_value(LE),
                symbol.st_size(LE),
                launcher.name(symbol),
            );
            functions
                .entry(symbol.st_shndx(LE).into())
                .or_default()
                .push(entry);
        }
    }
    for (index, entries) in launcher.relocated() {
        for entry in entries {
            let symbol = entry.symbol(LE, false).unwrap();
            let symbol = launcher.symbols.symbol(symbol).unwrap();
            let label = launcher.name(symbol);
            let undefined = symbol.st_shndx(LE) == elf::SHN_UNDEF;
            if !undefined || !(label.starts_with("tessera_") || label == "main") {
                continue;
            }
            let offset = entry.r_offset(LE);
            let inside = functions.get(&index).into_iter().flatten();
            let mut inside = inside.filter(|f| (f.0..f.0 + f.1).contains(&offset));
            let (start, _, function) = inside.next().expect("a reference outside a function");
            let reached = files.each_ref().map(|file| {
                // A linker drops functions that this program cannot reach.
                let [address] = file.names.get(function)?[..] else {
                    return None;
                };
                let place = address + offset - start;
                let target = file.target(place, entry.r_type(LE, false), -4);
                let Target::Address(target) = target else {
                    panic!("{}: {label} is an import", file.label);
                };
                assert!(file.at[&target].contains(&label), "{}: {label}", file.label);
                assert_eq!(file.follow(target), Target::Address(target));
                Some(())
            });
            if reached == [Some(()), Some(())] {
                compared.calls += 1;
            }
        }
    }
}

/// What the loader is told.
fn loaded(files: &[Linked<'_>; 2]) {
    let [ours, theirs] = files;
    assert_eq!(ours.needed, theirs.needed, "libraries");
    for (start, size) in [
        (elf::DT_INIT_ARRAY, elf::DT_INIT_ARRAYSZ),
        (elf::DT_FINI_ARRAY, elf::DT_FINI_ARRAYSZ),
        (elf::DT_PREINIT_ARRAY, elf::DT_PREINIT_ARRAYSZ),
    ] {
        assert_eq!(ours.array(start, size), theirs.array(start, size));
    }
    // Ours also binds everything at start. Nothing else may be new or gone.
    let tags = |file: &Linked<'_>| -> BTreeSet<u64> { file.dynamic.iter().map(|e| e.0).collect() };
    let optional = [elf::DT_FLAGS, elf::DT_FLAGS_1, elf::DT_RELACOUNT].map(u64::from);
    let different: Vec<_> = tags(ours)
        .symmetric_difference(&tags(theirs))
        .filter(|tag| !optional.contains(tag))
        .copied()
        .collect();
    assert!(different.is_empty(), "dynamic entries {different:x?}");
    let flags = ours.dynamic(elf::DT_FLAGS_1).unwrap();
    assert_eq!(flags, u64::from(elf::DF_1_NOW | elf::DF_1_PIE));
    let imports = |file: &Linked<'_>| -> BTreeMap<String, String> {
        let used = file.relocations.values().filter_map(|r| r.1.clone());
        used.filter(|(name, _)| name != "hypot").collect()
    };
    let (own, real) = (imports(ours), imports(theirs));
    for (name, version) in &real {
        assert_eq!(own.get(name), Some(version), "import {name}");
    }
    let unresolved: Vec<_> = own
        .keys()
        .filter(|name| name.starts_with("tessera_"))
        .collect();
    assert!(unresolved.is_empty(), "{unresolved:?}");
    for file in files {
        let label = file.label;
        assert_eq!(file.at[&file.header.e_entry(LE)], ["_start"], "{label}");
        let kinds = |kind| file.segments.iter().filter(move |s| s.p_type(LE) == kind);
        let mut end = 0;
        for segment in kinds(elf::PT_LOAD) {
            let both = elf::PF_W | elf::PF_X;
            assert_ne!(segment.p_flags(LE) & both, both, "{label}");
            assert!(segment.p_vaddr(LE) >= end, "{label}: segment order");
            end = segment.p_vaddr(LE) + segment.p_memsz(LE);
            assert_eq!(segment.p_vaddr(LE) % 4096, segment.p_offset(LE) % 4096);
        }
        let stack: Vec<_> = kinds(elf::PT_GNU_STACK).map(|s| s.p_flags(LE)).collect();
        assert_eq!(stack, [elf::PF_R | elf::PF_W], "{label}: stack");
        for (place, (kind, import, _)) in &file.relocations {
            assert!(file.segment(*place).p_flags(LE) & elf::PF_W != 0, "{label}");
            // Our call table is bound at start and then read-only.
            let ours = label == "builtin" || *kind == elf::R_X86_64_GLOB_DAT;
            if import.is_some() && ours {
                assert!(file.protected(*place), "{label}: {place:#x} {import:?}");
            }
        }
    }
    assert!(
        !ours
            .relocations
            .values()
            .any(|(kind, import, _)| { *kind == elf::R_X86_64_RELATIVE && import.is_some() })
    );
}

/// The image's loaded bytes stay, except where a program must connect. A piece
/// that the program leaves out has only the pattern, so far as it is there.
fn unchanged(image: &[u8], finished: &[u8]) {
    let header = Header::parse(image).unwrap();
    let sections = header.sections(LE, image).unwrap();
    let headers = header.e_phoff(LE) + u64::from(header.e_phnum(LE)) * 56;
    let mut allowed: Vec<_> = std::iter::once(0..headers).collect();
    for section in sections.iter() {
        let kinds = [
            elf::SHT_DYNAMIC,
            elf::SHT_RELA,
            elf::SHT_GNU_VERNEED,
            elf::SHT_GNU_VERSYM,
        ];
        if kinds.contains(&section.sh_type(LE)) {
            let start = section.sh_offset(LE);
            allowed.push(start..start + section.sh_size(LE));
        }
    }
    let after = Header::parse(finished).unwrap();
    let kept = after.sections(LE, finished).unwrap();
    let kept: BTreeSet<_> = kept
        .iter()
        .map(|section| kept.section_name(LE, section).unwrap())
        .collect();
    let mut left_out = Vec::new();
    for section in sections.iter() {
        let name = sections.section_name(LE, section).unwrap();
        if name.starts_with(b"tessera.") && !kept.contains(name) {
            let start = section.sh_offset(LE);
            let code = section.sh_flags(LE) & u64::from(elf::SHF_EXECINSTR) != 0;
            let pattern = if code { 0xcc } else { 0xa5 };
            left_out.push((start..start + section.sh_size(LE), pattern));
        }
    }
    let table = sections.symbols(LE, image, elf::SHT_SYMTAB).unwrap();
    let segments = header.program_headers(LE, image).unwrap();
    let load = || segments.iter().filter(|s| s.p_type(LE) == elf::PT_LOAD);
    for symbol in table.iter() {
        let name = table.symbol_name(LE, symbol).unwrap();
        let opening = [&b"tessera_launcher_entry_v1"[..], b"tessera_task_entry_v1"];
        if opening.contains(&name) && symbol.st_size(LE) == 5 {
            let address = symbol.st_value(LE);
            let segment = load().rfind(|s| s.p_vaddr(LE) <= address).unwrap();
            let start = address - segment.p_vaddr(LE) + segment.p_offset(LE) + 1;
            allowed.push(start..start + 4);
        }
    }
    for segment in after.program_headers(LE, finished).unwrap() {
        let (address, size) = (segment.p_vaddr(LE), segment.p_filesz(LE));
        let own = |s: &&elf::ProgramHeader64<LE>| {
            (s.p_vaddr(LE)..s.p_vaddr(LE) + s.p_filesz(LE)).contains(&address)
        };
        // The others belong to the program.
        let Some(before) = load()
            .find(own)
            .filter(|_| segment.p_type(LE) == elf::PT_LOAD)
        else {
            continue;
        };
        assert_eq!(before.p_flags(LE), segment.p_flags(LE));
        let start = before.p_offset(LE) + address - before.p_vaddr(LE);
        for at in 0..size {
            let (old, new) = (start + at, segment.p_offset(LE) + at);
            if let Some((_, pattern)) = left_out.iter().find(|(r, _)| r.contains(&old)) {
                assert_eq!(finished[new as usize], *pattern, "left out {old:#x}");
                continue;
            }
            if image[old as usize] != finished[new as usize] {
                // The file header names the sections and headers.
                let known = old < 64 || allowed.iter().any(|r| r.contains(&old));
                assert!(known, "changed {old:#x}");
            }
        }
    }
}

/// Copies of a finished file with one fault each.
/// `linked` is the same program from the system linker, which imports only what
/// the program uses. The finished file also has the imports of code that it left
/// out, and nothing depends on those.
pub fn faults(finished: &[u8], linked: &[u8], kernel: &[u8]) -> Vec<(String, Vec<u8>)> {
    let file = Linked::parse("faulty", finished);
    let used = Linked::parse("linked", linked);
    let used: BTreeSet<_> = (used.relocations.values())
        .filter_map(|(_, import, _)| Some(import.as_ref()?.0.clone()))
        .collect();
    let mut faults = Vec::new();
    let mut fault = |name: &str, at: usize, value: &[u8]| {
        let mut data = finished.to_vec();
        data[at..at + value.len()].copy_from_slice(value);
        faults.push((name.to_owned(), data));
    };
    let place = |address: u64| {
        let segment = file.segment(address);
        (address - segment.p_vaddr(LE) + segment.p_offset(LE)) as usize
    };
    let start = file.names["tessera_fn_0"][0];
    // The first, middle and last reference of the kernel reach other places.
    let object = Object::parse(kernel);
    let (index, entries) = object.relocated()[0];
    let mut symbols = object.symbols.iter();
    let symbol = symbols.find(|s| object.name(s) == "tessera_fn_0").unwrap();
    assert_eq!(usize::from(symbol.st_shndx(LE)), index);
    for entry in [0, entries.len() / 2, entries.len() - 1] {
        let at = place(start - symbol.st_value(LE) + entries[entry].r_offset(LE));
        fault(&format!("reference {entry}"), at, &[finished[at] ^ 16]);
    }
    fault("kernel code", place(start), &[finished[place(start)] ^ 1]);
    let constant = place(file.names["tessera_launcher_metadata_size_v1"][0]);
    fault("constant", constant, &[finished[constant] ^ 1]);
    let mut openings = file.names["tessera_launcher_entry_v1"].iter().copied();
    let opening = openings.find(|&a| file.follow(a) != Target::Address(a));
    let at = place(opening.unwrap()) + 1;
    fault("opening", at, &[finished[at] ^ 1]);
    let headers = file.header.e_phoff(LE) as usize;
    for (index, segment) in file.segments.iter().enumerate() {
        let range = segment.p_vaddr(LE)..segment.p_vaddr(LE) + segment.p_memsz(LE);
        let at = headers + index * 56 + 4;
        match segment.p_type(LE) {
            elf::PT_LOAD if range.contains(&start) => fault("writable code", at, &[7]),
            elf::PT_GNU_STACK => fault("executable stack", at, &[7]),
            elf::PT_GNU_RELRO => fault("short RELRO", at + 36, &0u64.to_le_bytes()),
            _ => {}
        }
    }
    let metadata = file.names["tessera_launcher_metadata_v1"][0];
    let sections = file.header.sections(LE, finished).unwrap();
    for section in sections.iter() {
        let loaded = section.sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0;
        let Some((entries, _)) = section.rela(LE, finished).unwrap().filter(|_| loaded) else {
            continue;
        };
        let start = section.sh_offset(LE) as usize;
        let mut imports = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let at = start + index * 24;
            if entry.r_addend(LE) as u64 == metadata {
                fault("address of the metadata", at + 16, &[finished[at + 16] ^ 1]);
            }
            let import = file.relocations.get(&entry.r_offset(LE));
            let import = import.and_then(|(_, import, _)| import.as_ref());
            if let Some(symbol) = entry.symbol(LE, false)
                && import.is_some_and(|(name, _)| used.contains(name))
            {
                imports.push((at + 12, symbol.0 as u32));
            }
        }
        if let [(at, _), (_, other), ..] = imports[..] {
            fault("import", at, &other.to_le_bytes());
        }
    }
    faults
}
