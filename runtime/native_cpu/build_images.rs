//! Link the launcher images that `--linker builtin` finishes (bn-2gbg).
//!
//! An image has everything that comes from a C toolchain: startup files and
//! the interface to the C library. `src/native_link_finish.rs` describes how a
//! program is connected to it, and `check_image` there checks each one.
#[path = "build_pieces.rs"]
pub(crate) mod pieces;
use std::{collections::BTreeSet, fs, path::Path, process::Command};

pub(crate) const FLAGS: &[&str] = &[
    "-pie",
    "-Wl,--gc-sections,--no-undefined,--build-id=none,--strip-debug",
    "-Wl,-z,noexecstack,-z,relro,-z,now",
];

/// The C library functions that a program may call. Those of libm have a fixed
/// version. For `exp` and `expf` it is the one that the interpreter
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
    ("hypot", "tessera_hypot"),
];
const VERSIONS: &str = ".symver tessera_exp,exp@GLIBC_2.29
.symver tessera_expf,expf@GLIBC_2.27
.symver tessera_hypot,hypot@GLIBC_2.2.5
.weak tessera_exp
.weak tessera_expf
.weak tessera_hypot
";
/// Neighbouring notes with different alignments get a program header each. GNU
/// ld cannot reserve headers, so a program's segments replace those: two for
/// its own code and constants, and one for each gap.
const NOTES: usize = 16;
fn notes() -> (String, String) {
    let (mut text, mut script) = (String::new(), "SECTIONS\n{\n".to_owned());
    for index in 0..NOTES {
        let (name, align) = (format!(".note.tessera.{index:02}"), 4 + index % 2 * 4);
        text += &format!(
            ".section {name},\"a\",@note\n.balign {align}\n.long 8,{align},1\n\
             .asciz \"Tessera\"\n.balign {align}\n.zero {align}\n"
        );
        // Without a script, notes are sorted by alignment.
        script += &format!("  {name} : {{ KEEP(*({name})) }}\n");
    }
    (text, script + "}\nINSERT BEFORE .rodata;\n")
}
const STACK: &str = ".section .note.GNU-stack,\"\",@progbits\n";
const CONSTANTS: &[&str] = &[
    "tessera_launcher_metadata_v1",
    "tessera_launcher_metadata_size_v1",
    "tessera_launcher_parts_v1",
];

pub(crate) struct Image<'a> {
    /// The launcher, which is divided into pieces.
    pub(crate) launcher: &'a Path,
    pub(crate) core: &'a Path,
    /// Functions of the program that the launcher calls.
    pub(crate) openings: &'a [&'a str],
    /// Constants of the program that this launcher reads beside [`CONSTANTS`].
    pub(crate) constants: &'a [&'a str],
    pub(crate) output: &'a Path,
    /// For tests: programs keep what they do not need, filled with a pattern.
    pub(crate) filled: bool,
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
    let (notes, headers) = notes();
    let whole =
        fs::read(image.launcher).map_err(|e| format!("read {}: {e}", image.launcher.display()))?;
    let pieces = pieces::divide(&whole)?;
    let lines = headers + &pieces.script;
    let launcher = scratch.join("launcher.o");
    let script = scratch.join("pieces.ld");
    for (path, contents) in [(&launcher, &pieces.object[..]), (&script, lines.as_bytes())] {
        fs::write(path, contents).map_err(|e| format!("stage {}: {e}", path.display()))?;
    }
    let objects = [&launcher, image.core];
    // The launcher reads these through imports, which a build redirects.
    let mut stub = String::from(".data\n");
    for name in CONSTANTS.iter().chain(image.constants) {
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
        .args(objects))?;
    let listed = String::from_utf8(listed).map_err(|e| e.to_string())?;
    let mut roots: BTreeSet<_> = listed
        .lines()
        .filter_map(|line| line.split(' ').next())
        .filter(|name| name.starts_with("nc_") || name.starts_with("tessera_launcher_form_"))
        .map(str::to_owned)
        .collect();
    // `src/native_link_finish.rs` reads which groups a program needs.
    glue += ".section .tessera.functions,\"\",@progbits\n";
    for line in pieces.functions.lines() {
        glue += &format!(".ascii \"{line}\\n\"\n");
    }
    for name in &roots {
        if !pieces.functions.contains(&format!("{name} ")) {
            // A function of the small C object, which every program has.
            glue += &format!(".ascii \"{name} 00000000\\n\"\n");
        }
    }
    if image.filled {
        glue += ".section .tessera.filled,\"\",@progbits\n.byte 1\n";
    }
    let glue = assemble("glue", glue + &notes + STACK)?;
    // A launcher that calls one of these itself would get the newest version of it.
    let wanted = run(Command::new("nm")
        .args(["--undefined-only", "--format=posix"])
        .arg(image.launcher))?;
    let wanted = String::from_utf8(wanted).map_err(|e| e.to_string())?;
    let own = wanted
        .lines()
        .any(|line| line.split(' ').next() == Some("hypot"));
    let own = own.then_some("-Wl,--defsym=hypot=tessera_import_hypot");
    roots.extend(
        IMPORTS
            .iter()
            .map(|(name, _)| format!("tessera_import_{name}")),
    );
    run(Command::new(cc)
        .args(FLAGS)
        .args(roots.iter().map(|root| format!("-Wl,-u,{root}")))
        .args(own)
        .arg("-o")
        .arg(image.output)
        .args(objects)
        .arg(glue)
        .arg("-T")
        .arg(script)
        .arg("-Wl,--no-as-needed")
        .arg(library)
        .args(["-lm", "-Wl,--as-needed"]))?;
    let linked = fs::read(image.output).map_err(|e| format!("read the image: {e}"))?;
    pieces.check(&linked)
}
