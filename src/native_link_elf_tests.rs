//! Executables from each installed linker, damaged in every way a loader or
//! this reader could trip over.
use super::{Executable, inspect, linked_by_mold};
use object::{LittleEndian as LE, elf, read::elf::*};
use std::{fs, path::Path, process::Command};

/// A linked program with the given driver flags.
fn program(root: &Path, flags: &[&str]) -> Vec<u8> {
    fs::write(root.join("p.c"), "int main(void) { return 0; }\n").unwrap();
    let output = Command::new("cc")
        .current_dir(root)
        .args(["-Wl,-z,noexecstack", "-o", "p", "p.c"])
        .args(flags)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::read(root.join("p")).unwrap()
}

fn linkers() -> Vec<&'static [&'static str]> {
    let mut linkers: Vec<&[&str]> = vec![&[]];
    if crate::native_link::on_path("ld.mold") {
        linkers.push(&["-fuse-ld=mold"]);
    }
    linkers
}

fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
    data[at..at + bytes.len()].copy_from_slice(bytes);
}

/// The file offset of the first program header of a type.
fn segment(data: &[u8], kind: u32) -> usize {
    let header = elf::FileHeader64::<LE>::parse(data).unwrap();
    let segments = header.program_headers(LE, data).unwrap();
    let at = segments.iter().position(|s| s.p_type(LE) == kind);
    header.e_phoff(LE) as usize + at.unwrap() * 56
}

fn word(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

/// The file offset of the first dynamic entry with a tag.
fn dynamic(data: &[u8], tag: u32) -> usize {
    let table = word(data, segment(data, elf::PT_DYNAMIC) + 8) as usize;
    (table..)
        .step_by(16)
        .find(|&at| word(data, at) == u64::from(tag))
        .unwrap()
}

const TYPE: usize = 0;
const FLAGS: usize = 4;
const OFFSET: usize = 8;
const ADDRESS: usize = 16;
const FILE_SIZE: usize = 32;
const MEMORY_SIZE: usize = 40;

fn refused(data: &[u8], message: &str, case: &str) {
    match inspect(data) {
        Err(error) => assert!(error.contains(message), "{case}: {error}"),
        Ok(found) => panic!("{case}: accepted {found:?}"),
    }
}

#[test]
fn reads_what_readelf_reads() {
    let dir = tempfile::tempdir().unwrap();
    for linker in linkers() {
        for extra in [
            &[][..],
            &["-no-pie"],
            &["-static"],
            &["-Wl,--no-as-needed", "-lm"],
        ] {
            let flags = [linker, extra].concat();
            let data = program(dir.path(), &flags);
            let output = Command::new("readelf")
                .args(["--wide", "--program-headers", "--dynamic"])
                .arg(dir.path().join("p"))
                .env("LC_ALL", "C")
                .output()
                .unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            let after = |start: &'static str| {
                let found = text.lines().filter_map(move |line| line.split_once(start));
                found.map(|(_, rest)| rest.trim_end_matches(']').to_owned())
            };
            let expected = Executable {
                interpreter: after("program interpreter: ").next(),
                libraries: after("Shared library: [").collect(),
            };
            assert_eq!(inspect(&data).unwrap(), expected, "{flags:?}");
            assert_eq!(expected.interpreter.is_none(), extra == ["-static"]);
            assert_eq!(expected.libraries.contains("libm.so.6"), extra.len() == 2);
            assert_eq!(linked_by_mold(&data), !linker.is_empty(), "{flags:?}");
        }
    }
}

#[test]
fn linked_programs_that_change_what_they_load_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // `libextra` is an ordinary direct dependency, which the report lists.
    for name in ["libextra", "libcudart", "libNvidia-ml"] {
        let file = format!("{name}.so");
        let soname = format!("-Wl,-soname,{file}");
        let output = Command::new("cc")
            .current_dir(root)
            .args(["-shared", "-o", &file, &soname, "-x", "c", "/dev/null"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    for linker in linkers() {
        for (flags, message) in [
            (&["-Wl,-rpath,/tmp"][..], "dynamic entry: RUNPATH"),
            (&["-Wl,-rpath,/tmp,--disable-new-dtags"], "entry: RPATH"),
            (&["-Wl,-z,execstack"], "executable stack"),
            (&["-Wl,--dynamic-linker=/tmp/ld.so"], "ELF interpreter"),
            (
                &["-Wl,--dynamic-linker=ld-linux-x86-64.so.2"],
                "interpreter",
            ),
            (&["-Wl,--no-as-needed", "./libcudart.so"], "depends on lib"),
            (
                &["-Wl,--no-as-needed", "./libNvidia-ml.so"],
                "depends on lib",
            ),
            (&["-shared", "-Wl,-z,noexecstack"], "incompatible ELF"),
        ] {
            let flags = [linker, flags].concat();
            refused(&program(root, &flags), message, &format!("{flags:?}"));
        }
        let extra = program(
            root,
            &[linker, &["-Wl,--no-as-needed", "./libextra.so"]].concat(),
        );
        assert!(inspect(&extra).unwrap().libraries.contains("libextra.so"));
    }
}

#[test]
fn hostile_headers_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    for linker in linkers() {
        let good = program(dir.path(), linker);
        inspect(&good).unwrap();
        let length = good.len() as u64;
        let (load, interpreter) = (segment(&good, elf::PT_LOAD), segment(&good, elf::PT_INTERP));
        let (table, stack) = (
            segment(&good, elf::PT_DYNAMIC),
            segment(&good, elf::PT_GNU_STACK),
        );
        let needed = dynamic(&good, elf::DT_NEEDED);
        let strings = dynamic(&good, elf::DT_STRTAB);
        let strings_size = dynamic(&good, elf::DT_STRSZ);
        let path = word(&good, interpreter + OFFSET) as usize;
        let path_end = path + word(&good, interpreter + FILE_SIZE) as usize - 1;
        let second_load = load + 56;
        assert_eq!(word(&good, second_load) as u32, elf::PT_LOAD);

        let word = |value: u64| value.to_le_bytes().to_vec();
        let kind = |value: u32| value.to_le_bytes().to_vec();
        let target = "type, entry or target";
        for (case, at, bytes, message) in [
            ("magic", 0, vec![0], target),
            ("32-bit class", 4, vec![1], target),
            ("big endian", 5, vec![2], target),
            ("identifier version", 6, vec![2], target),
            ("relocatable type", 16, vec![1], target),
            ("core type", 16, vec![4], target),
            ("machine", 18, vec![183], target),
            ("version", 20, vec![2], target),
            ("no entry", 24, word(0), target),
            ("no segments", 56, vec![0, 0], target),
            ("segment table outside", 32, word(length - 8), "damaged"),
            ("segment table overflow", 32, word(u64::MAX - 4), "damaged"),
            ("segment entry size", 54, vec![55, 0], "damaged"),
            ("many segments", 56, vec![0xfe, 0xff], ""),
            ("extended segment count", 56, vec![0xff, 0xff], ""),
            ("section table outside", 40, word(length), "damaged"),
            ("section table overflow", 40, word(u64::MAX - 1), "damaged"),
            ("section entry size", 58, vec![1, 0], "damaged"),
            ("section names", 62, vec![0xfe, 0xff], "damaged"),
            (
                "load outside",
                load + OFFSET,
                word(length),
                "outside the file",
            ),
            (
                "load offset overflow",
                load + OFFSET,
                word(u64::MAX),
                "outside the file",
            ),
            (
                "load size overflow",
                load + FILE_SIZE,
                word(u64::MAX),
                "outside the file",
            ),
            (
                "load memory overflow",
                load + MEMORY_SIZE,
                word(u64::MAX),
                "overlaps",
            ),
            (
                "load address overflow",
                load + ADDRESS,
                word(u64::MAX),
                "address space",
            ),
            (
                "load without memory",
                load + MEMORY_SIZE,
                word(0),
                "larger than its memory",
            ),
            (
                "overlapping loads",
                second_load + ADDRESS,
                word(1),
                "overlaps",
            ),
            (
                "dynamic outside",
                table + OFFSET,
                word(length),
                "outside the file",
            ),
            (
                "dynamic elsewhere",
                table + OFFSET,
                word(64),
                "dynamic segment",
            ),
            (
                "dynamic not loaded",
                table + ADDRESS,
                word(1 << 40),
                "dynamic segment",
            ),
            (
                "dynamic cut in an entry",
                table + FILE_SIZE,
                word(24),
                "dynamic table",
            ),
            (
                "dynamic without an end",
                table + FILE_SIZE,
                word(16),
                "dynamic table",
            ),
            ("dynamic empty", table + FILE_SIZE, word(0), "dynamic"),
            (
                "two dynamic",
                stack + TYPE,
                kind(elf::PT_DYNAMIC),
                "more than one dynamic",
            ),
            (
                "two interpreters",
                stack + TYPE,
                kind(elf::PT_INTERP),
                "more than one interp",
            ),
            (
                "two stacks",
                table + TYPE,
                kind(elf::PT_GNU_STACK),
                "more than one stack",
            ),
            (
                "no stack segment",
                stack + TYPE,
                kind(elf::PT_NULL),
                "executable stack",
            ),
            (
                "executable stack",
                stack + FLAGS,
                kind(7),
                "executable stack",
            ),
            (
                "interpreter outside",
                interpreter + OFFSET,
                word(length),
                "outside the file",
            ),
            (
                "interpreter elsewhere",
                interpreter + ADDRESS,
                word(8),
                "interpreter segment",
            ),
            (
                "interpreter empty",
                interpreter + FILE_SIZE,
                word(0),
                "interpreter",
            ),
            (
                "interpreter unterminated",
                path_end,
                vec![b'x'],
                "interpreter",
            ),
            ("interpreter cut", path + 5, vec![0], "interpreter"),
            ("interpreter not text", path + 1, vec![0xff], "interpreter"),
            (
                "other interpreter",
                path_end - 1,
                vec![b'3'],
                "unexpected ELF interpreter",
            ),
            (
                "dependency outside",
                needed + 8,
                word(1 << 30),
                "ELF dependency",
            ),
            (
                "dependency overflow",
                needed + 8,
                word(u64::MAX),
                "ELF dependency",
            ),
            ("dependency empty", needed + 8, word(0), "ELF dependency"),
            (
                "strings outside",
                strings + 8,
                word(1 << 40),
                "dynamic table",
            ),
            (
                "strings overflow",
                strings + 8,
                word(u64::MAX),
                "dynamic table",
            ),
            (
                "strings too long",
                strings_size + 8,
                word(u64::MAX),
                "dynamic table",
            ),
            ("no strings", strings, word(0x6fff_fff0), "dynamic table"),
            (
                "no strings size",
                strings_size,
                word(0x6fff_fff0),
                "dynamic table",
            ),
            (
                "two strings",
                strings_size,
                word(elf::DT_STRTAB.into()),
                "dynamic table",
            ),
            (
                "RPATH",
                strings_size,
                word(elf::DT_RPATH.into()),
                "entry: RPATH",
            ),
            (
                "RUNPATH",
                strings_size,
                word(elf::DT_RUNPATH.into()),
                "entry: RUNPATH",
            ),
            (
                "AUDIT",
                strings_size,
                word(elf::DT_AUDIT.into()),
                "entry: AUDIT",
            ),
            (
                "DEPAUDIT",
                strings_size,
                word(elf::DT_DEPAUDIT.into()),
                "entry: DEPAUDIT",
            ),
            (
                "FILTER",
                strings_size,
                word(elf::DT_FILTER.into()),
                "entry: FILTER",
            ),
            (
                "AUXILIARY",
                strings_size,
                word(elf::DT_AUXILIARY.into()),
                "entry: AUXILIARY",
            ),
        ] {
            let mut bad = good.clone();
            put(&mut bad, at, &bytes);
            refused(&bad, message, case);
        }
        // A dependency table that ends early must not hide a later entry.
        let mut hidden = good.clone();
        put(&mut hidden, needed, &[0; 16]);
        assert!(!inspect(&hidden).unwrap().libraries.contains("libc.so.6"));
    }
}

/// No prefix of an executable is one, and no changed byte causes a panic.
#[test]
fn damaged_files_give_an_error_or_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    for linker in linkers() {
        let good = program(dir.path(), linker);
        for end in 0..good.len() {
            refused(&good[..end], "", &format!("cut at {end}"));
        }
        let expected = inspect(&good).unwrap();
        let mut bad = good.clone();
        let (mut same, mut errors) = (0, 0);
        for at in 0..good.len() {
            for byte in [0, 0xff, good[at] ^ 1, good[at] ^ 0x80] {
                bad[at] = byte;
                match inspect(&bad) {
                    Ok(found) => same += usize::from(found == expected),
                    Err(_) => errors += 1,
                }
                linked_by_mold(&bad);
            }
            bad[at] = good[at];
        }
        assert!(errors > 1000 && same > errors, "{errors} {same}");
    }
}
