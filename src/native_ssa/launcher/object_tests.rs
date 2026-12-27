//! The written object against the same object from the system assembler.
use super::{Form, Shim, write};
use crate::native_ssa::launcher::wire;
use object::{
    LittleEndian as LE, elf,
    read::elf::{FileHeader, Rela, SectionHeader, Sym},
};
use std::{fmt::Write as _, fs, path::Path, process::Command};

/// Jump to the function that the first argument word selects.
fn dispatch(out: &mut String, prefix: &str, functions: &[usize]) {
    let count = functions.len();
    if count == 0 {
        return out.push_str("  mov $2,%eax\n  ret\n");
    }
    write!(
        out,
        "  mov (%rdi),%rax
  cmp ${count},%rax
  jae .L{prefix}bad
  add $8,%rdi
  lea .L{prefix}dispatch(%rip),%r8
  movslq (%r8,%rax,4),%rax
  add %r8,%rax
  jmp *%rax
.L{prefix}bad:
  mov $2,%eax
  ret
.balign 4
.L{prefix}dispatch:
"
    )
    .unwrap();
    for id in functions {
        writeln!(out, "  .long .L{prefix}fn{id}-.L{prefix}dispatch").unwrap();
    }
    for id in functions {
        writeln!(out, ".L{prefix}fn{id}:\n  jmp tessera_fn_{id}").unwrap();
    }
}

fn assembly(shim: Shim, bodies: Option<&[usize]>, metadata: &[u8]) -> String {
    let mut out = String::from(".text\n");
    let name = "tessera_launcher_entry_v1";
    write!(out, ".globl {name}\n.type {name},@function\n{name}:\n").unwrap();
    match shim {
        Shim::Entry(id) => writeln!(out, "  jmp tessera_fn_{id}").unwrap(),
        Shim::Select(count) => dispatch(&mut out, "", &(0..count).collect::<Vec<_>>()),
        Shim::Pair(functions) => dispatch(&mut out, "", &functions),
    }
    writeln!(out, ".size {name},.-{name}").unwrap();
    if let Some(bodies) = bodies {
        let name = "tessera_task_entry_v1";
        write!(
            out,
            ".balign 4,0\n.globl {name}\n.type {name},@function\n{name}:\n"
        )
        .unwrap();
        dispatch(&mut out, "task", bodies);
        writeln!(out, ".size {name},.-{name}").unwrap();
    }
    let mut object = |section: &str, name: &str, body: String| {
        write!(
            out,
            "{section}\n.globl {name}\n.type {name},@object\n{name}:\n{body}\n.size {name},.-{name}\n"
        )
        .unwrap();
    };
    const RODATA: &str = ".section .rodata\n.balign 8";
    let size = format!(".quad {}", metadata.len());
    object(RODATA, "tessera_launcher_metadata_size_v1", size);
    let form = Form::of(metadata).unwrap().symbol();
    object(
        ".section .rodata\n.balign 4",
        "tessera_launcher_parts_v1",
        format!(".long {form}-."),
    );
    let bytes = metadata.iter().map(|byte| format!(".byte {byte}\n"));
    object(
        ".section .rodata",
        "tessera_launcher_metadata_v1",
        bytes.collect(),
    );
    out.push_str(".section .note.GNU-stack,\"\",@progbits\n");
    out
}

fn checked(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
}

fn assemble(root: &Path, shim: Shim, bodies: Option<&[usize]>, metadata: &[u8]) -> Vec<u8> {
    fs::write(root.join("a.s"), assembly(shim, bodies, metadata)).unwrap();
    checked(Command::new("cc").current_dir(root).args(["-c", "a.s"]));
    fs::read(root.join("a.o")).unwrap()
}

/// Every header field that a linker reads, every section with its type, flags,
/// alignment, entry size and bytes, every symbol in order and every relocation.
fn describe(data: &[u8]) -> Vec<String> {
    let header = elf::FileHeader64::<LE>::parse(data).unwrap();
    let mut out = vec![format!(
        "{:?} type {} machine {} flags {} entry {}",
        header.e_ident().padding,
        header.e_type(LE),
        header.e_machine(LE),
        header.e_flags(LE),
        header.e_entry(LE)
    )];
    out[0] += &format!(
        " abi {} {}",
        header.e_ident().os_abi,
        header.e_ident().abi_version
    );
    let sections = header.sections(LE, data).unwrap();
    let symbols = sections.symbols(LE, data, elf::SHT_SYMTAB).unwrap();
    let name = |index| {
        let section = sections.section(index).unwrap();
        String::from_utf8_lossy(sections.section_name(LE, section).unwrap()).into_owned()
    };
    let mut described = Vec::new();
    for (index, section) in sections.enumerate() {
        if index.0 == 0 {
            continue;
        }
        let label = name(index);
        // The assembler always adds these two empty sections. Its note records
        // which processor features the shim happens to use; a linker drops it
        // unless every input has one, and kernels have none.
        let empty = [".data", ".bss"].contains(&&*label) && section.sh_size(LE) == 0;
        if empty || label == ".note.gnu.property" {
            continue;
        }
        let kind = section.sh_type(LE);
        if [elf::SHT_SYMTAB, elf::SHT_STRTAB].contains(&kind) {
            continue;
        }
        let mut line = format!(
            "{label} type {kind} flags {:x} address {} align {} entry {} ",
            section.sh_flags(LE),
            section.sh_addr(LE),
            section.sh_addralign(LE),
            section.sh_entsize(LE)
        );
        if let Some((relocations, _)) = section.rela(LE, data).unwrap() {
            line += &format!("for {}", name(section.info_link(LE)));
            for relocation in relocations {
                let symbol = relocation.symbol(LE, false).unwrap();
                let symbol = symbols.symbol(symbol).unwrap();
                line += &format!(
                    "\n  {} type {} {:?} {}",
                    relocation.r_offset(LE),
                    relocation.r_type(LE, false),
                    String::from_utf8_lossy(symbols.symbol_name(LE, symbol).unwrap()),
                    relocation.r_addend(LE)
                );
            }
        } else {
            line += &format!("{:?}", section.data(LE, data).unwrap());
        }
        described.push(line);
    }
    described.sort();
    out.append(&mut described);
    for (index, symbol) in symbols.enumerate() {
        let section = symbols.symbol_section(LE, symbol, index).unwrap();
        out.push(format!(
            "{:?} info {:x} other {} value {} size {} in {}",
            String::from_utf8_lossy(symbols.symbol_name(LE, symbol).unwrap()),
            symbol.st_info(),
            symbol.st_other(),
            symbol.st_value(LE),
            symbol.st_size(LE),
            section.map_or("none".into(), name)
        ));
    }
    out
}

/// Function counts on both sides of the two comparison encodings, and tables
/// that end at every offset of an eight-byte word.
#[test]
fn written_objects_equal_assembled_objects() {
    let dir = tempfile::tempdir().unwrap();
    let bytes: Vec<u8> = (0..100_000u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let many: Vec<_> = (1000..1200).collect();
    let shims = [
        Shim::Entry(0),
        Shim::Entry(41),
        Shim::Select(0),
        Shim::Select(1),
        Shim::Select(2),
        Shim::Select(127),
        Shim::Select(128),
        Shim::Select(1000),
        Shim::Pair([0, 7]),
        Shim::Pair([500, 2]),
    ];
    for (at, shim) in shims.into_iter().enumerate() {
        for size in [0, 1, 7 + at, 256] {
            let kinds = [
                wire::MAGIC,
                wire::ARRAY_MAGIC,
                wire::PROVIDER_MAGIC,
                wire::BENCH_MAGIC,
            ];
            let metadata = &[kinds[at % 4], &bytes[at..at + size]].concat();
            let all = [None, Some(&[][..]), Some(&[1007]), Some(&many)];
            let bodies = all[(at + size) % all.len()];
            let expected = describe(&assemble(dir.path(), shim, bodies, metadata));
            let actual = describe(&write(shim, bodies, metadata, None).unwrap());
            assert_eq!(actual, expected, "{shim:?} {bodies:?} {size}");
        }
    }
    let shim = Shim::Entry(3);
    let bytes = [wire::FLAT_MAGIC, &bytes[..]].concat();
    assert!(write(shim, None, &bytes[1..], None).is_err());
    let expected = describe(&assemble(dir.path(), shim, None, &bytes));
    assert_eq!(
        describe(&write(shim, None, &bytes, None).unwrap()),
        expected
    );
}

/// The remaining differences between the two objects do not reach a program:
/// each installed linker writes the same executable from both.
#[test]
fn written_and_assembled_objects_link_to_the_same_program() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let kernel = "#include <stdint.h>
extern const uint64_t tessera_launcher_metadata_size_v1;
extern const uint8_t tessera_launcher_metadata_v1[];
extern int tessera_launcher_entry_v1(const uint64_t *);
int tessera_fn_0(const uint64_t *a) { return *a + 1; }
int tessera_fn_1(const uint64_t *a) { return *a + 10; }
extern const int32_t tessera_launcher_parts_v1;
int tessera_launcher_form_scalar_v1(void) { return 77; }
int main(void) {
    const char *form = (const char *)&tessera_launcher_parts_v1 + tessera_launcher_parts_v1;
    if (((int (*)(void))form)() != 77) return 9;
#ifdef SELECT
    uint64_t a[][2] = {{0, 3}, {1, 3}, {2, 3}, {-1, 3}}; int n = 0, want[] = {4, 13, 2, 2};
    for (int i = 0; i < 4; i++) n |= tessera_launcher_entry_v1(a[i]) != want[i];
#else
    extern int tessera_task_entry_v1(const uint64_t *);
    uint64_t a = 3; int n = tessera_launcher_entry_v1(&a) != 13;
    uint64_t b[][2] = {{0, 3}, {1, 3}, {2, 3}}; int want[] = {13, 4, 2};
    for (int i = 0; i < 3; i++) n |= tessera_task_entry_v1(b[i]) != want[i];
#endif
    return n | tessera_launcher_metadata_size_v1 != 9 | tessera_launcher_metadata_v1[8] != 9;
}
";
    fs::write(root.join("kernel.c"), kernel).unwrap();
    // As from the kernel emitters, there is no processor feature note.
    let mut linkers = vec![None];
    linkers.extend(crate::native_link::on_path("ld.mold").then_some(Some("-fuse-ld=mold")));
    for (shim, bodies, define) in [
        (Shim::Entry(1), Some(&[1, 0][..]), "-DENTRY"),
        (Shim::Select(2), None, "-DSELECT"),
    ] {
        checked(Command::new("cc").current_dir(root).args([
            "-c",
            "-Wa,-mx86-used-note=no",
            define,
            "kernel.c",
        ]));
        let metadata = [&wire::MAGIC[..], &[9]].concat();
        for linker in &linkers {
            let link = |object: Vec<u8>| {
                fs::write(root.join("metadata.o"), object).unwrap();
                checked(
                    Command::new("cc")
                        .current_dir(root)
                        .args(linker.iter())
                        .args(["-Wl,--gc-sections", "-Wl,-z,noexecstack"])
                        .args(["-o", "app", "kernel.o", "metadata.o"]),
                );
                checked(&mut Command::new(root.join("app")));
                fs::read(root.join("app")).unwrap()
            };
            let expected = link(assemble(root, shim, bodies, &metadata));
            let actual = link(write(shim, bodies, &metadata, None).unwrap());
            assert!(actual == expected, "{shim:?} {linker:?}");
        }
    }
}

#[test]
fn warnings_precede_the_metadata_of_any_form() {
    for magic in [wire::MAGIC, wire::ARRAY_MAGIC, wire::PROVIDER_MAGIC] {
        assert_eq!(wire::split_warnings(magic), Some(("", &magic[..])));
        let bytes = wire::join_warnings("é\nb", magic);
        assert_eq!(wire::split_warnings(&bytes), Some(("é\nb", &magic[..])));
        assert_eq!(Form::of(&bytes), Form::of(magic));
        // Cut inside the length or the text, or between two characters.
        for cut in 8..16 {
            assert_eq!(wire::split_warnings(&bytes[..cut]), None, "{cut}");
        }
    }
    // A program without warnings has the metadata alone.
    let none = wire::join_warnings("", wire::MAGIC);
    assert_eq!(wire::split_warnings(&none), None);
    let twice = wire::join_warnings("a", &wire::join_warnings("b", wire::MAGIC));
    assert_eq!(Form::of(&twice), None);
}
