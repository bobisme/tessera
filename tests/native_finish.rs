//! The builtin linker (bn-2gbg): what it writes, against real linkers, and
//! what it refuses.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;
#[path = "support/link_audit.rs"]
mod link_audit;

use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tessera::native_link::{check_image, finish_image};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const FALLIBLE: &str = "main(x) : Int → Int ← quotient(100, x) + 1\n";

struct Package {
    dir: tempfile::TempDir,
}

fn success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

fn read(path: impl AsRef<Path>) -> Vec<u8> {
    let path = path.as_ref();
    fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

impl Package {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        fs::create_dir(&runtime).unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        let core = Path::new(ROOT).join("runtime/native_cpu/package_core_v1.c");
        let requirement = distribution::build_shared(&runtime, &core, "cc").unwrap();
        fs::write(dir.path().join("requirement.json"), requirement).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn source(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn build(&self, source: &Path, to: &Path, linker: &str, backend: &str) -> Command {
        let mut command = Command::new(TESSERA);
        command.arg("build").arg(source).arg("-o").arg(to);
        command.args(["--backend", backend, "--linker", linker]);
        command.arg("--runtime-dir").arg(self.path("runtime"));
        command
            .arg("--runtime-requirement")
            .arg(self.path("requirement.json"));
        command
    }

    /// The objects and output of a build with a real linker. The driver is a
    /// script that keeps its inputs.
    fn capture(&self, source: &Path, flags: &[&str], linker: &str, backend: &str) -> Captured {
        let dir = tempfile::tempdir_in(self.dir.path()).unwrap();
        let script = format!(
            "#!/bin/sh\nfor f; do case $f in */kernel.o|*/metadata.o) cp \"$f\" '{0}';; \
             */*launcher-v1.o) basename \"$f\" > '{0}/launcher';; esac; done\nPATH={1} exec cc \"$@\"\n",
            dir.path().display(),
            std::env::var("PATH").unwrap()
        );
        let cc = dir.path().join("cc");
        fs::write(&cc, script).unwrap();
        fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).unwrap();
        let output = dir.path().join("linked");
        let path = format!(
            "{}:{}",
            dir.path().display(),
            std::env::var("PATH").unwrap()
        );
        let mut command = self.build(source, &output, linker, backend);
        success(&command.args(flags).env("PATH", path).output().unwrap());
        Captured::open(dir.path())
    }

    fn image(&self, launcher: &str) -> Vec<u8> {
        let name = launcher.replace(".o", ".image");
        read(self.path("runtime").join(name))
    }

    fn audit(&self, captured: &Captured) -> (Vec<u8>, link_audit::Compared) {
        let image = self.image(&captured.launcher);
        let objects = [&captured.kernel[..], &captured.metadata];
        let finished = finish_image(&image, &objects).unwrap();
        let launcher = read(self.path("runtime").join(&captured.launcher));
        let compared = link_audit::audit(&image, &finished, &captured.linked, &objects, &launcher);
        assert!(compared.bytes > 0, "{compared:?}");
        (finished, compared)
    }
}

struct Captured {
    kernel: Vec<u8>,
    metadata: Vec<u8>,
    linked: Vec<u8>,
    launcher: String,
}

impl Captured {
    fn open(dir: &Path) -> Self {
        let launcher = fs::read_to_string(dir.join("launcher")).unwrap();
        Self {
            kernel: read(dir.join("kernel.o")),
            metadata: read(dir.join("metadata.o")),
            linked: read(dir.join("linked")),
            launcher: launcher.trim().into(),
        }
    }
}

fn mold() -> bool {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path).any(|dir| dir.join("ld.mold").is_file())
}

/// One program for each launcher and kind of import.
#[test]
fn finished_programs_mean_what_a_real_linker_makes_of_them() {
    let package = Package::new();
    let fallible = package.source("fallible.tes", FALLIBLE);
    let exponent = package.source(
        "exponent.tes",
        "main(xs) : Vec Real n → Vec Real n ← exp xs\n",
    );
    let entropy = package.source("entropy.tes", ENTROPY);
    let words = Path::new(ROOT).join("examples/std-word-count.tes");
    let tasks = Path::new(ROOT).join("tests/fixtures/tasks");
    let pair = tasks.join("concurrent-pair.tes");
    let cancel = tasks.join("native-continuation-cancel.tes");
    let mut linkers = vec!["system"];
    linkers.extend(mold().then_some("mold"));
    for (source, flags) in [
        (&fallible, &[][..]),
        (&exponent, &[]),
        (&entropy, &[]),
        (&words, &[]),
        (&pair, &["--native-tasks"]),
        (&cancel, &["--native-tasks"]),
    ] {
        for backend in distribution::llvm_helper::backends() {
            for linker in &linkers {
                let captured = package.capture(source, flags, linker, backend);
                let (finished, compared) = package.audit(&captured);
                assert!(
                    compared.calls >= 3 && compared.references > 0,
                    "{source:?} {compared:?}"
                );
                assert_eq!(compared.dropped, 0, "{source:?}");
                // The compiler writes the same file.
                let output = package.path("built");
                fs::remove_file(&output).ok();
                let mut build = package.build(source, &output, "builtin", backend);
                let build = build.args(flags).env("PATH", package.path("empty"));
                success(&build.output().unwrap());
                assert!(read(&output) == finished, "{source:?} {backend} {linker}");
            }
        }
    }
}

const ENTROPY: &str = "main(x, t) : Matrix F32 m n × Vec F32 m → Vec F32 m ← crossEntropy(x, t)\n";

/// The F32 functions of libm that a program binds, with their versions.
fn math_imports(program: &Path) -> Vec<String> {
    let output = Command::new("nm").arg("-D").arg(program).output().unwrap();
    success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    let symbols = text.lines().filter_map(|line| line.split(' ').next_back());
    let known = ["expf@", "logf@"];
    let mut found: Vec<_> = symbols
        .filter(|symbol| known.iter().any(|name| symbol.starts_with(name)))
        .map(str::to_owned)
        .collect();
    found.sort();
    found
}

/// glibc has two versions of `expf` and `logf`. With every linker, a program
/// must bind the ones that the interpreter binds. Those can be indirect
/// functions, which the loader resolves at start under `-z now`.
#[test]
fn f32_math_binds_the_functions_of_the_interpreter() {
    let package = Package::new();
    let source = package.source("entropy.tes", ENTROPY);
    let expected = ["expf@GLIBC_2.27", "logf@GLIBC_2.27"];
    assert_eq!(math_imports(Path::new(TESSERA)), expected);
    let run = |command: &mut Command| {
        let mut child = command
            .args(["--dims", "m=2,n=3"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"0.5 -1.25 3 100 -3e38 99 2 1").unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        success(&output);
        output.stdout
    };
    let mut reference = Command::new(TESSERA);
    let reference = run(reference.arg("run").arg(&source).arg("-"));
    let mut linkers = vec!["system", "builtin"];
    linkers.extend(mold().then_some("mold"));
    for backend in distribution::llvm_helper::backends() {
        for linker in &linkers {
            let output = package.path(&format!("entropy-{backend}-{linker}"));
            let mut build = package.build(&source, &output, linker, backend);
            success(&build.output().unwrap());
            assert_eq!(math_imports(&output), expected, "{backend} {linker}");
            for now in ["", "1"] {
                let mut program = Command::new(&output);
                assert_eq!(run(program.env("LD_BIND_NOW", now)), reference);
            }
        }
    }
}

/// Each of these faults keeps a valid file. The audit must see all of them.
#[test]
fn the_audit_notices_single_faults() {
    let package = Package::new();
    let words = Path::new(ROOT).join("examples/std-word-count.tes");
    let captured = package.capture(&words, &[], "system", "cranelift");
    let image = package.image(&captured.launcher);
    let launcher = read(package.path("runtime").join(&captured.launcher));
    let objects = [&captured.kernel[..], &captured.metadata];
    let (good, _) = package.audit(&captured);
    let changes = link_audit::faults(&good, &captured.kernel);
    assert!(changes.len() >= 11, "{}", changes.len());
    std::panic::set_hook(Box::new(|_| {}));
    let missed: Vec<_> = changes
        .into_iter()
        .filter(|(_, bad)| {
            assert!(bad.len() == good.len() && *bad != good);
            let audit = || link_audit::audit(&image, bad, &captured.linked, &objects, &launcher);
            std::panic::catch_unwind(audit).is_ok()
        })
        .map(|(name, _)| name)
        .collect();
    drop(std::panic::take_hook());
    assert!(missed.is_empty(), "{missed:?}");
}

/// Links that a suite run collected: `cc_capture.py` in performance/self-link.
#[test]
#[ignore = "needs TESSERA_LINK_AUDIT, a directory of captured links"]
fn captured_links_mean_the_same() {
    let package = Package::new();
    let root = std::env::var_os("TESSERA_LINK_AUDIT").expect("TESSERA_LINK_AUDIT");
    let mut totals = link_audit::Compared::default();
    let (mut count, mut launchers) = (0, std::collections::BTreeMap::new());
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        println!("{}", path.display());
        let captured = Captured::open(&path);
        let theirs = read(path.join("launcher.o"));
        let ours = read(package.path("runtime").join(&captured.launcher));
        assert!(theirs == ours, "{path:?} has another launcher");
        let (_, compared) = package.audit(&captured);
        totals.references += compared.references;
        totals.calls += compared.calls;
        totals.bytes += compared.bytes;
        totals.dropped += compared.dropped;
        count += 1;
        *launchers.entry(captured.launcher).or_insert(0) += 1;
    }
    println!("{count} links agree {launchers:?} {totals:?}");
}

/// The program must run however its loader is asked to work.
#[test]
fn finished_programs_run_with_auditing_and_eager_binding() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let library = package.path("audit.so");
    // An entry and an exit function make the loader keep the call table lazy.
    let audit = package.source(
        "audit.c",
        "#define _GNU_SOURCE
#include <link.h>
#include <unistd.h>
unsigned la_version(unsigned v) { return v; }
unsigned la_objopen(struct link_map *m, Lmid_t l, uintptr_t *c) {
    return LA_FLG_BINDTO | LA_FLG_BINDFROM;
}
Elf64_Addr la_x86_64_gnu_pltenter(Elf64_Sym *s, unsigned n, uintptr_t *r, uintptr_t *d,
    La_x86_64_regs *regs, unsigned *flags, const char *name, long *frame) {
    static int once; if (!once++) write(2, \"audited\\n\", 8);
    return s->st_value;
}
",
    );
    let mut cc = Command::new("cc");
    cc.args(["-shared", "-fPIC", "-w", "-o"])
        .arg(&library)
        .arg(audit);
    success(&cc.output().unwrap());
    let program = package.path("program");
    success(
        &package
            .build(&source, &program, "builtin", "cranelift")
            .output()
            .unwrap(),
    );
    let input = package.source("input", "5");
    for (name, value) in [
        ("NONE", "".as_ref()),
        ("LD_AUDIT", library.as_os_str()),
        ("LD_BIND_NOW", "1".as_ref()),
        ("LD_PRELOAD", library.as_os_str()),
        ("LD_PROFILE", "libc.so.6".as_ref()),
    ] {
        let run = Command::new(&program)
            .arg(&input)
            .env(name, value)
            .env("LD_PROFILE_OUTPUT", package.dir.path())
            .output()
            .unwrap();
        success(&run);
        assert_eq!(String::from_utf8_lossy(&run.stdout), "⟨result: 21⟩\n");
    }
}

/// Compile C or assembly and return the object.
fn compile(package: &Package, text: &str, flags: &[&str]) -> Vec<u8> {
    let kind = if text.starts_with('.') { "s" } else { "c" };
    let source = package.source(&format!("unit.{kind}"), text);
    let object = package.path("unit.o");
    let mut cc = Command::new("cc");
    cc.args(["-O1", "-fPIC", "-w", "-c", "-Wa,-mx86-used-note=no"]);
    cc.args(["-fcf-protection=none", "-fno-stack-protector"]);
    success(
        &cc.args(flags)
            .arg(source)
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap(),
    );
    read(object)
}

#[test]
fn unknown_input_is_refused() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let captured = package.capture(&source, &[], "system", "cranelift");
    let image = package.image(&captured.launcher);
    let program = [&captured.kernel[..], &captured.metadata];
    let link = |extra: &[u8]| finish_image(&image, &[program[0], program[1], extra]);
    link(&compile(
        &package,
        "int helper(int x) { return x + 1; }",
        &[],
    ))
    .unwrap();
    for (text, expected) in [
        (
            "extern int f(void); int g(void) { return f(); }",
            "undefined symbol f: the builtin linker supplies only",
        ),
        (
            "extern int puts(char *); int g(char *s) { return puts(s); }",
            "undefined symbol puts",
        ),
        (
            "int tessera_fn_0(void) { return 0; }",
            "duplicate symbol tessera_fn_0",
        ),
        // The runtime, the launcher and the C library already have these.
        (
            "int nc_utf8_len_v1(void) { return 0; }",
            "duplicate symbol nc_utf8_len_v1",
        ),
        ("int main(void) { return 0; }", "duplicate symbol main"),
        ("int read(void) { return 0; }", "duplicate symbol read"),
        (
            "int tessera_import_exp(void) { return 0; }",
            "duplicate symbol tessera_import_exp",
        ),
        (
            "__attribute__((weak)) int f(void) { return 0; }",
            "unsupported weak or unique symbol f",
        ),
        (
            "extern __attribute__((weak)) int f(void); int g(void) { return f ? f() : 0; }",
            "unsupported weak reference f",
        ),
        (
            "_Thread_local int t = 3; int *f(void) { return &t; }",
            "unsupported thread-local section .tdata",
        ),
        ("int v = 3;", "unsupported writable section .data"),
        ("int v[9];", "unsupported writable section .bss"),
        ("int x; int *const f = &x;", "unsupported writable section"),
        (
            "__attribute__((constructor)) void f(void) {}",
            "unsupported writable section .init_array",
        ),
        (
            ".section .preinit_array,\"aw\",@preinit_array\n.quad 0\nx:\n",
            "unsupported writable section .preinit_array",
        ),
        (
            ".section .ctors,\"aw\",@progbits\n.quad 0\nx:\n",
            "unsupported writable section .ctors",
        ),
        (
            ".section .init,\"ax\",@progbits\nnop\nx:\n",
            "unsupported loaded section .init",
        ),
        (
            ".section .rodata.x,\"a\",@init_array\n.quad 0\nx:\n",
            "unsupported type 0xe flags 0x2 in section .rodata.x",
        ),
        (
            ".section .text.x,\"axG\",@progbits,g,comdat\nnop\nx:\n",
            "unsupported type 0x11 in section .group",
        ),
        (
            ".section .note.x,\"a\",@note\n.long 0\nx:\n",
            "unsupported loaded section .note.x",
        ),
        (
            ".section .note.GNU-stack,\"x\",@progbits\nx:\n",
            "an object asks for an executable stack",
        ),
        (
            ".text\n.globl f\n.type f,@gnu_indirect_function\nf: ret\n",
            "unsupported symbol f of type 10",
        ),
        (".globl f\nf = 3\n", "unsupported symbol f of type 0"),
        (".comm f,8,8\n", "unsupported symbol f of type 1"),
        (".text\n.quad f\nf:\n", "unsupported relocation type 1"),
        (
            ".text\nmovl $f, %eax\nf:\n",
            "unsupported relocation type 10",
        ),
        (
            ".text\ncmpq main@GOTPCREL(%rip), %rax\nx:\n",
            "undefined symbol main",
        ),
        (
            ".text\ncmpq nc_utf8_len_v1@GOTPCREL(%rip), %rax\nx:\n",
            "unsupported relocation type",
        ),
    ] {
        let error = link(&compile(&package, text, &["-fno-common"])).unwrap_err();
        assert!(error.contains(expected), "{text}\n{error}");
    }
    for (objects, expected) in [
        (
            &program[..1],
            "the program does not define tessera_launcher_entry_v1",
        ),
        (&program[1..], "undefined symbol tessera_fn_0"),
        (&[&image[..], program[1]][..], "not an x86-64 relocatable"),
    ] {
        let error = finish_image(&image, objects).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    let finished = finish_image(&image, &program).unwrap();
    for (image, expected) in [
        (
            program[0],
            "it is not an x86-64 position-independent executable",
        ),
        // A finished program has no openings left.
        (&finished, "duplicate symbol tessera_fn_0"),
        (&image[..image.len() / 2], "invalid launcher image"),
        (&image[..image.len() - 1], "invalid launcher image"),
    ] {
        let error = finish_image(image, &program).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

/// The package pins the images, so damage never reaches the linker. If it did,
/// it must be an error or a wrong file, not a crash of the compiler.
#[test]
fn damaged_input_never_panics() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let captured = package.capture(&source, &[], "system", "cranelift");
    let files = [
        package.image(&captured.launcher),
        captured.kernel,
        captured.metadata,
    ];
    let run = |files: &[Vec<u8>; 3]| finish_image(&files[0], &[&files[1], &files[2]]);
    let good = run(&files).unwrap();
    let mut seed = 1u64;
    let mut next = |limit: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % limit
    };
    let mut refused = 0;
    for round in 0..1500 {
        let mut files = files.clone();
        let file = &mut files[round % 3];
        // Headers and tables are near both ends, so aim there more often.
        let near = file.len().min(4096);
        let at = match next(4) {
            0 => next(near),
            1 => file.len() - 1 - next(near),
            _ => next(file.len()),
        };
        if round % 8 == 0 {
            file.truncate(at);
        } else {
            file[at] ^= 1 << next(8);
        }
        refused += usize::from(run(&files).is_err());
    }
    assert!(refused > 100, "{refused}");
    assert!(run(&files).unwrap() == good);
}

#[test]
fn images_are_checked_when_packaged_and_when_used() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let output = package.path("program");
    let image = package.image("launcher-v1.o");
    check_image(&image).unwrap();
    // A name from a newer C library, of the same length.
    let version = b"\0GLIBC_2.34\0";
    let at = image.windows(version.len()).position(|w| w == version);
    let mut newer = image.clone();
    newer[at.unwrap() + 10] = b'5';
    let error = check_image(&newer).unwrap_err();
    assert!(error.contains("needs GLIBC_2.35 of libc.so.6"), "{error}");
    assert!(error.contains("__libc_start_main"), "{error}");
    assert!(error.contains("must run with glibc 2.34"), "{error}");

    let refuse = |expected: &str| {
        let result = package
            .build(&source, &output, "builtin", "cranelift")
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && !output.exists());
        assert!(error.contains(expected), "{error}");
        assert!(result.stdout.is_empty());
    };
    let path = package.path("runtime/launcher-v1.image");
    fs::remove_file(&path).unwrap();
    refuse("native-launcher-v1-image");
    let mut altered = image.clone();
    altered[5000] ^= 1;
    fs::write(&path, altered).unwrap();
    refuse("is not the one this package requires: size or SHA-256 differs");
    fs::write(&path, &image).unwrap();

    // Without a file at the destination a build works, and never replaces one.
    let build = || {
        package
            .build(&source, &output, "builtin", "cranelift")
            .env("PATH", package.path("empty"))
            .output()
            .unwrap()
    };
    let built = build();
    success(&built);
    let text = format!("Built {} with the builtin linker\n", output.display());
    assert_eq!(String::from_utf8_lossy(&built.stdout), text);
    let first = read(&output);
    let again = build();
    assert!(!again.status.success());
    let error = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(
        error.contains("without replacing an existing file"),
        "{error}"
    );
    assert!(read(&output) == first);
    let left = fs::read_dir(package.dir.path()).unwrap();
    let left = left.filter(|entry| {
        let name = entry.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with(".tessera-link-")
    });
    assert_eq!(left.count(), 0);

    // A package from before the images existed says so.
    for name in ["runtime/runtime-manifest.json", "requirement.json"] {
        let text = fs::read_to_string(package.path(name)).unwrap();
        fs::write(package.path(name), text.replace("launcher-images-v1", "zz")).unwrap();
    }
    fs::remove_file(&output).unwrap();
    refuse("the runtime package has no launcher images, which --linker builtin needs");
}
