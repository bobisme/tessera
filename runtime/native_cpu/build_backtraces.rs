//! Leave out of the launchers what prints a backtrace (bn-2nk61).
//!
//! The panic hook of std prints one if `RUST_BACKTRACE` is set. That code reads
//! the program's own file and its debugging information, takes about 260 KB, and
//! a stable compiler cannot switch it off. All of it hangs on one function, so
//! the references to that function are pointed at ours, and a linker then drops
//! the rest. A panic keeps its message, its place and its exit status.
//!
//! The function belongs to std and is private, so another compiler may name it
//! or call it differently. Nothing is changed unless everything is as expected.
use object::{
    LittleEndian as LE,
    elf::{self, FileHeader64, Rela64, Sym64},
    endian::U64,
    pod::{bytes_of, slice_from_bytes},
    read::elf::{FileHeader, SectionHeader, Sym},
};

/// Its full path. `nm --demangle` leaves the hashes out, which change with every
/// version of std.
pub(crate) const PRINTER: &str =
    "<<std::sys::backtrace::BacktraceLock>::print::DisplayBacktrace as core::fmt::Display>::fmt";
/// Ours, in `launcher_v1.rs`.
const REPLACEMENT: &str = "tessera_no_backtrace_v1";

/// Redirect the printer in a launcher object. `mangled` and `readable` are the
/// names of its symbols, once as they are and once as the paths of functions, in
/// the same order.
pub(crate) fn silence(data: &[u8], mangled: &str, readable: &str) -> Result<Vec<u8>, String> {
    // `nm --format=posix` writes the name, a type, and up to two numbers.
    let found = readable.lines().zip(mangled.lines()).filter(|(path, _)| {
        path.strip_prefix(PRINTER)
            .is_some_and(|rest| rest.starts_with(' '))
    });
    let found: Vec<_> = found
        .filter_map(|(_, line)| line.split(' ').next())
        .collect();
    let [name] = found[..] else {
        return Err(format!(
            "the launcher has {} functions {PRINTER}, not one",
            found.len()
        ));
    };
    redirect(data, name, REPLACEMENT)
}

/// Point every reference to the function `from` at the function `to`.
fn redirect(data: &[u8], from: &str, to: &str) -> Result<Vec<u8>, String> {
    let bad = |e: object::Error| format!("launcher object: {e}");
    let header = FileHeader64::<LE>::parse(data).map_err(bad)?;
    let sections = header.section_headers(LE, data).map_err(bad)?;
    let table = sections
        .iter()
        .find(|section| section.sh_type(LE) == elf::SHT_SYMTAB)
        .ok_or("launcher object: no symbols")?;
    let strings = sections
        .get(table.sh_link(LE) as usize)
        .ok_or("launcher object: no names")?
        .data(LE, data)
        .map_err(bad)?;
    let symbols: &[Sym64<LE>] = table
        .data(LE, data)
        .map_err(bad)
        .and_then(|bytes| whole(bytes).ok_or("launcher object: symbols".into()))?;
    let named = |wanted: &str| {
        let mut found = symbols.iter().enumerate().filter(|(_, symbol)| {
            let rest = strings.get(symbol.st_name(LE) as usize..);
            let name = rest.and_then(|rest| rest.split(|&byte| byte == 0).next());
            name == Some(wanted.as_bytes())
        });
        match (found.next(), found.next()) {
            (Some((index, symbol)), None)
                if symbol.st_type() == elf::STT_FUNC
                    && (1..elf::SHN_LORESERVE).contains(&symbol.st_shndx(LE)) =>
            {
                Ok((index, symbol))
            }
            _ => Err(format!("the launcher does not define {wanted} once")),
        }
    };
    let ((old, printer), (new, _)) = (named(from)?, named(to)?);
    // A reference may name the section instead, so nothing else may be in it.
    let home = usize::from(printer.st_shndx(LE));
    let alone = printer.st_value(LE) == 0
        && sections
            .get(home)
            .is_some_and(|section| section.sh_size(LE) == printer.st_size(LE));
    if !alone {
        return Err(format!("{from} shares its section"));
    }
    let mut out = data.to_vec();
    let mut count = 0;
    for section in sections.iter().filter(|s| s.sh_type(LE) == elf::SHT_RELA) {
        let of = sections.get(section.sh_info(LE) as usize);
        let of = of.ok_or("launcher object: relocations of nothing")?;
        // An unwinding table describes the function where it is.
        let code = of.sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0
            && of.sh_type(LE) != elf::SHT_X86_64_UNWIND
            && !names_unwinding(data, header.e_shstrndx(LE).into(), sections, of);
        if !code {
            continue;
        }
        let entries: &[Rela64<LE>] = section
            .data(LE, data)
            .map_err(bad)
            .and_then(|bytes| whole(bytes).ok_or("launcher object: relocations".into()))?;
        for (index, entry) in entries.iter().enumerate() {
            let at = entry.r_sym(LE, false) as usize;
            let symbol = symbols.get(at).ok_or("launcher object: a relocation")?;
            let section_of =
                symbol.st_type() == elf::STT_SECTION && usize::from(symbol.st_shndx(LE)) == home;
            if at != old && !section_of {
                continue;
            }
            let kind = entry.r_type(LE, false);
            // The start of the function, as an address or relative to the four
            // bytes that hold the distance.
            let start = match kind {
                elf::R_X86_64_64 => 0,
                elf::R_X86_64_PC32
                | elf::R_X86_64_PLT32
                | elf::R_X86_64_GOTPCREL
                | elf::R_X86_64_GOTPCRELX
                | elf::R_X86_64_REX_GOTPCRELX => -4,
                _ => return Err(format!("{from} is used by a relocation of type {kind}")),
            };
            if entry.r_addend.get(LE) != start {
                return Err(format!("something refers into {from}"));
            }
            let entry = Rela64::<LE> {
                r_info: U64::new(LE, (new as u64) << 32 | u64::from(kind)),
                ..*entry
            };
            let place = section.sh_offset(LE) as usize + index * size_of_val(&entry);
            out[place..place + size_of_val(&entry)].copy_from_slice(bytes_of(&entry));
            count += 1;
        }
    }
    if count == 0 {
        return Err(format!("nothing refers to {from}"));
    }
    Ok(out)
}

fn whole<T: object::pod::Pod>(bytes: &[u8]) -> Option<&[T]> {
    slice_from_bytes(bytes, bytes.len() / size_of::<T>())
        .ok()
        .map(|(entries, _)| entries)
}

fn names_unwinding(
    data: &[u8],
    names: usize,
    sections: &[elf::SectionHeader64<LE>],
    section: &elf::SectionHeader64<LE>,
) -> bool {
    let names = sections.get(names).and_then(|s| s.data(LE, data).ok());
    let name = names.and_then(|names: &[u8]| names.get(section.sh_name(LE) as usize..));
    name.is_some_and(|name| name.starts_with(b".eh_frame"))
}
