//! Link the launcher images that `--linker builtin` finishes (bn-2gbg).
//!
//! An image has everything that comes from a C toolchain: startup files and
//! the interface to the C library. `src/native_link_finish.rs` describes how a
//! program is connected to it, and `check_image` there checks each one.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const FLAGS: &[&str] = &[
    "-pie",
    "-Wl,--gc-sections,--no-undefined,--build-id=none,--strip-debug",
    "-Wl,-z,noexecstack,-z,relro,-z,now",
];

/// The C library functions that a program may call. Those of libm have a fixed
/// version. For `exp`, `expf` and `logf` it is the one that the interpreter
/// binds: glibc also keeps wrappers from before 2.27 and 2.29. glibc 2.35 gave
/// `hypot` a newer one with the same results.
const IMPORTS: &[(&str, &str)] = &[
    ("memcpy", "memcpy"),
    ("memmove", "memmove"),
    ("memset", "memset"),
    ("memcmp", "memcmp"),
    ("bcmp", "bcmp"),
    ("exp", "tessera_exp"),
    ("expf", "tessera_expf"),
    ("logf", "tessera_logf"),
    ("hypot", "tessera_hypot"),
];
const VERSIONS: &str = ".symver tessera_exp,exp@GLIBC_2.29
.symver tessera_expf,expf@GLIBC_2.27
.symver tessera_logf,logf@GLIBC_2.27
.symver tessera_hypot,hypot@GLIBC_2.2.5
.weak tessera_exp
.weak tessera_expf
.weak tessera_logf
.weak tessera_hypot
";
/// Two notes with different alignments get a program header each. The program's
/// segments replace those, since GNU ld cannot reserve headers.
const NOTES: &str = ".section .note.tessera.a,\"a\",@note
.balign 4
.long 8,4,1
.asciz \"Tessera\"
.long 0
.section .note.tessera.b,\"a\",@note
.balign 8
.long 8,8,2
.asciz \"Tessera\"
.balign 8
.quad 0
";
const STACK: &str = ".section .note.GNU-stack,\"\",@progbits\n";
const CONSTANTS: &[&str] = &[
    "tessera_launcher_metadata_v1",
    "tessera_launcher_metadata_size_v1",
    "tessera_launcher_parts_v1",
];

pub(crate) struct Image<'a> {
    pub(crate) objects: &'a [PathBuf],
    /// Functions of the program that the launcher calls.
    pub(crate) openings: &'a [&'a str],
    pub(crate) output: &'a Path,
}

/// Run a command, or explain why it failed.
type Run<'a> = &'a dyn Fn(&mut Command) -> Result<Vec<u8>, String>;

pub(crate) fn link(image: &Image<'_>, cc: &Path, stage: &Path, run: Run<'_>) -> Result<(), String> {
    let scratch = tempfile::tempdir_in(stage).map_err(|e| format!("stage image: {e}"))?;
    let scratch = scratch.path();
    let assemble = |name: &str, text: String| {
        let source = scratch.join(format!("{name}.s"));
        fs::write(&source, text).map_err(|e| format!("stage {name}: {e}"))?;
        let object = scratch.join(format!("{name}.o"));
        run(Command::new(cc)
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(&object))?;
        Ok::<_, String>(object)
    };
    let function = |name: &str, body: &str| {
        format!(
            ".section .text.{name},\"ax\",@progbits\n.globl {name}\n.type {name},@function\n\
             {name}:\n{body}\n.size {name},.-{name}\n"
        )
    };
    let mut glue = VERSIONS.to_owned();
    for (name, symbol) in IMPORTS {
        let body = format!("  jmp *{symbol}@GOTPCREL(%rip)");
        glue += &function(&format!("tessera_import_{name}"), &body);
    }
    for name in image.openings {
        // `jmp rel32`; the program's address is filled in later.
        glue += &function(name, "  .byte 0xe9\n  .long 0");
    }
    let glue = assemble("glue", glue + NOTES + STACK)?;
    // The launcher reads these through imports, which a build redirects.
    let mut stub = String::from(".data\n");
    for name in CONSTANTS {
        stub +=
            &format!(".globl {name}\n.type {name},@object\n{name}:\n  .quad 0\n.size {name},8\n");
    }
    let stub = assemble("stub", stub + STACK)?;
    let library = scratch.join("libtessera_app.so");
    run(Command::new(cc)
        .args(["-shared", "-nostdlib", "-Wl,-soname,libtessera_app.so"])
        .arg(stub)
        .arg("-o")
        .arg(&library))?;

    // Programs name the runtime's functions and a form, so those all stay.
    let listed = run(Command::new("nm")
        .args(["--defined-only", "--extern-only", "--format=posix"])
        .args(image.objects))?;
    let listed = String::from_utf8(listed).map_err(|e| e.to_string())?;
    let mut roots: BTreeSet<_> = listed
        .lines()
        .filter_map(|line| line.split(' ').next())
        .filter(|name| name.starts_with("nc_") || name.starts_with("tessera_launcher_form_"))
        .map(str::to_owned)
        .collect();
    roots.extend(
        IMPORTS
            .iter()
            .map(|(name, _)| format!("tessera_import_{name}")),
    );
    run(Command::new(cc)
        .args(FLAGS)
        .args(roots.iter().map(|root| format!("-Wl,-u,{root}")))
        .arg("-o")
        .arg(image.output)
        .args(image.objects)
        .arg(glue)
        .arg("-Wl,--no-as-needed")
        .arg(library)
        .args(["-lm", "-Wl,--as-needed"]))?;
    Ok(())
}
