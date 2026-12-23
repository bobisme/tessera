//! Write the metadata object that connects a kernel to its launcher. The
//! object holds the launcher's table and one shim, and no program code.
use object::{
    Architecture, BinaryFormat, Endianness, SectionFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope, elf,
    write::{Object, Relocation, SectionId, Symbol, SymbolId, SymbolSection},
};

/// How the launcher reaches the kernel's functions.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Shim {
    /// Forward every call to one function.
    Entry(usize),
    /// The first argument word selects one of this many functions.
    Select(usize),
    /// Define `main` for the task driver, with a table of the distances from
    /// itself to this many functions.
    Tasks(usize),
}

/// `jmp rel32`, whose target the linker fills in.
const JUMP: [u8; 5] = [0xe9, 0, 0, 0, 0];
/// `mov $2,%eax; ret`: the status of an invalid function.
const INVALID: [u8; 6] = [0xb8, 2, 0, 0, 0, 0xc3];

struct Writer(Object<'static>);

impl Writer {
    fn define(
        &mut self,
        name: &str,
        kind: SymbolKind,
        section: SectionId,
        value: u64,
        size: usize,
    ) {
        self.symbol(name, kind, SymbolSection::Section(section), value, size);
    }

    fn undefined(&mut self, name: &str) -> SymbolId {
        self.symbol(name, SymbolKind::Unknown, SymbolSection::Undefined, 0, 0)
    }

    fn symbol(
        &mut self,
        name: &str,
        kind: SymbolKind,
        section: SymbolSection,
        value: u64,
        size: usize,
    ) -> SymbolId {
        self.0.add_symbol(Symbol {
            name: name.into(),
            value,
            size: size as u64,
            kind,
            scope: SymbolScope::Dynamic,
            weak: false,
            section,
            flags: SymbolFlags::None,
        })
    }

    fn relocate(&mut self, section: SectionId, offset: usize, symbol: SymbolId) {
        // A jump is relative to the end of its four-byte operand.
        self.relocation(section, offset, symbol, -4, elf::R_X86_64_PLT32);
    }

    /// Store the distance to a symbol from `before` bytes before the place.
    fn relocate_from(&mut self, section: SectionId, offset: usize, symbol: SymbolId, before: i64) {
        self.relocation(section, offset, symbol, before, elf::R_X86_64_PC32);
    }

    fn relocation(
        &mut self,
        section: SectionId,
        offset: usize,
        symbol: SymbolId,
        addend: i64,
        r_type: u32,
    ) {
        let relocation = Relocation {
            offset: offset as u64,
            symbol,
            addend,
            flags: object::RelocationFlags::Elf { r_type },
        };
        self.0
            .add_relocation(section, relocation)
            .expect("ELF relocations need no conversion");
    }
}

/// `bodies` are the functions of spawned tasks, which the first argument word
/// of a second symbol selects.
pub(crate) fn write(
    shim: Shim,
    bodies: Option<&[usize]>,
    metadata: &[u8],
) -> Result<Vec<u8>, String> {
    let object = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let mut out = Writer(object);
    let section =
        |out: &mut Writer, name: &str, kind| out.0.add_section(Vec::new(), name.into(), kind);
    let text = section(&mut out, ".text", SectionKind::Text);
    let rodata = section(&mut out, ".rodata", SectionKind::ReadOnlyData);

    let function = |id: usize| format!("tessera_fn_{id}");
    let (name, code, align, jumps) = match shim {
        Shim::Entry(id) => (
            "tessera_launcher_entry_v1",
            JUMP.to_vec(),
            1,
            vec![(1, function(id))],
        ),
        Shim::Select(0) => ("tessera_launcher_entry_v1", INVALID.to_vec(), 1, Vec::new()),
        Shim::Select(count) => {
            let (code, jumps) = select(count)?;
            let jumps = jumps.into_iter().enumerate();
            let jumps = jumps.map(|(id, at)| (at, function(id))).collect();
            ("tessera_launcher_entry_v1", code, 4, jumps)
        }
        Shim::Tasks(_) => (
            "main",
            JUMP.to_vec(),
            1,
            vec![(1, "tessera_task_launcher_main_v1".into())],
        ),
    };
    out.define(name, SymbolKind::Text, text, 0, code.len());
    out.0.append_section_data(text, &code, align);
    for (offset, target) in jumps {
        let target = out.undefined(&target);
        out.relocate(text, offset, target);
    }

    if let Some(bodies) = bodies {
        let (code, jumps) = match bodies.len() {
            0 => (INVALID.to_vec(), Vec::new()),
            count => select(count)?,
        };
        let at = out.0.append_section_data(text, &code, 4);
        out.define(
            "tessera_task_entry_v1",
            SymbolKind::Text,
            text,
            at,
            code.len(),
        );
        for (offset, &id) in jumps.into_iter().zip(bodies) {
            let target = out.undefined(&function(id));
            out.relocate(text, at as usize + offset, target);
        }
    }

    if let Shim::Tasks(count) = shim {
        let at = out
            .0
            .append_section_data(rodata, &(count as u64).to_le_bytes(), 8);
        out.define(
            "tessera_task_entry_count_v1",
            SymbolKind::Data,
            rodata,
            at,
            8,
        );
        // Distances need no work at load time, so the program has no writable
        // data (bn-2gbg).
        let size = count * 4;
        let at = out.0.append_section_data(rodata, &vec![0; size], 4);
        out.define(
            "tessera_task_entries_v1",
            SymbolKind::Data,
            rodata,
            at,
            size,
        );
        for id in 0..count {
            let target = out.undefined(&function(id));
            let offset = id * 4;
            out.relocate_from(rodata, at as usize + offset, target, offset as i64);
        }
    }

    let size = metadata.len();
    let at = out
        .0
        .append_section_data(rodata, &(size as u64).to_le_bytes(), 8);
    out.define(
        "tessera_launcher_metadata_size_v1",
        SymbolKind::Data,
        rodata,
        at,
        8,
    );
    let at = out.0.append_section_data(rodata, metadata, 1);
    out.define(
        "tessera_launcher_metadata_v1",
        SymbolKind::Data,
        rodata,
        at,
        size,
    );

    // Without this empty section the linker could ask for an executable stack.
    let stack = section(&mut out, ".note.GNU-stack", SectionKind::Other);
    out.0.section_mut(stack).flags = SectionFlags::Elf { sh_flags: 0 };
    out.0.append_section_data(stack, &[], 1);
    out.0.write().map_err(|e| e.to_string())
}

/// Code that checks a function number, drops it from the arguments and jumps
/// through a table of offsets, and the place of each jump's operand.
fn select(count: usize) -> Result<(Vec<u8>, Vec<usize>), String> {
    let bound = i32::try_from(count).map_err(|_| "too many kernel functions")?;
    let mut code = vec![0x48, 0x8b, 0x07]; // mov (%rdi),%rax
    match i8::try_from(bound) {
        Ok(bound) => code.extend([0x48, 0x83, 0xf8, bound as u8]), // cmp $bound,%rax
        Err(_) => {
            code.extend([0x48, 0x3d]);
            code.extend(bound.to_le_bytes());
        }
    }
    code.extend([0x73, 0x14]); // jae invalid
    code.extend([0x48, 0x83, 0xc7, 0x08]); // add $8,%rdi
    code.extend([0x4c, 0x8d, 0x05]); // lea table(%rip),%r8
    let operand = code.len();
    code.extend([0; 4]);
    code.extend([0x49, 0x63, 0x04, 0x80]); // movslq (%r8,%rax,4),%rax
    code.extend([0x4c, 0x01, 0xc0]); // add %r8,%rax
    code.extend([0xff, 0xe0]); // jmp *%rax
    code.extend(INVALID);
    // Padding is never executed; it uses the assembler's no-operations.
    match code.len() % 4 {
        3 => code.push(0x90),
        1 => code.extend([0x0f, 0x1f, 0x00]),
        _ => unreachable!("the comparison has two encodings"),
    }
    let table = code.len();
    let distance = (table - operand - 4) as i32;
    code[operand..operand + 4].copy_from_slice(&distance.to_le_bytes());
    let offset = |id: usize| count * 4 + id * JUMP.len();
    let last = i32::try_from(count as u64 * 9).map_err(|_| "too many kernel functions")?;
    code.reserve(last as usize);
    for id in 0..count {
        code.extend((offset(id) as i32).to_le_bytes());
    }
    for _ in 0..count {
        code.extend(JUMP);
    }
    Ok((code, (0..count).map(|id| table + offset(id) + 1).collect()))
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[path = "object_tests.rs"]
mod tests;
