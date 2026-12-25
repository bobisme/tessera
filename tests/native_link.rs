#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};
use tessera::native_link::{
    self, CpuPolicy, LinkRequest, Linker, LinkerChoice,
    runtime_package::{self, Identity, Requirement, Spec},
};

macro_rules! with_each_linker {
    ($($name:ident),* $(,)?) => {
        mod system {
            $(#[test] fn $name() { super::$name(super::LinkerChoice::System) })*
        }
        /// These run only where mold is installed.
        mod mold {
            $(#[test] fn $name() {
                if super::tool("ld.mold").is_some() {
                    super::$name(super::LinkerChoice::Mold)
                }
            })*
        }
    };
}

with_each_linker! {
    links_real_runtime_and_reports_dependencies_without_clobbering,
    rejects_wrong_target_symbols_corruption_and_failed_link_without_publishing,
    rejects_wrong_object_architecture_and_launcher_symbols,
    entries_require_strong_function_definitions_in_code,
    rejects_weak_common_and_hidden_reserved_definitions,
    rejects_duplicate_external_symbol_table_records_even_when_weak,
    rejects_two_launcher_objects_defining_main,
    rejects_unwanted_dynamic_search_paths_before_install,
    concurrent_publishers_have_exactly_one_winner,
    drops_unused_code_and_refuses_an_executable_stack,
}

fn tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let mut found = std::env::split_paths(&path).map(|dir| dir.join(name));
    found.find(|path| path.is_file())
}

fn requirement() -> Requirement {
    Requirement {
        identity: Identity {
            target: native_link::TARGET.into(),
            features: BTreeSet::from(["array".into(), "base".into()]),
            abi: "tessera-native-cpu-v1.0".into(),
            toolchain: "test-distribution".into(),
        },
        components: BTreeSet::from(["core".into()]),
        available_system_requirements: BTreeSet::from(["x86_64-linux-gnu-sysv".into()]),
        tools: BTreeMap::new(),
    }
}

fn compile(root: &Path, name: &str, source: &str) -> PathBuf {
    let c = root.join(format!("{name}.c"));
    let o = root.join(format!("{name}.o"));
    fs::write(&c, source).unwrap();
    let output = Command::new("cc")
        .args(["-fPIC", "-c"])
        .arg(&c)
        .arg("-o")
        .arg(&o)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::remove_file(c).unwrap();
    o
}

fn setup(root: &Path) {
    compile(
        root,
        "module",
        r#"
#include <stdint.h>
uint32_t tessera_fn_0(const uint64_t *a, uint64_t *r, uint64_t *failure) {
    (void)failure; *r = *a + 1; return 0;
}
"#,
    );
    compile(
        root,
        "launcher",
        r#"
#include <stdint.h>
#include <stdio.h>
struct request { uint32_t size; uint16_t major, minor; uint8_t order, pointer, size_bits, reserved[5]; uint64_t features; };
extern uint32_t nc_negotiate_v1(const void *, uint64_t);
extern uint32_t tessera_fn_0(const uint64_t *, uint64_t *, uint64_t *);
int main(void) {
    struct request r = {24,1,0,1,64,64,{0},1};
    uint64_t arg=41, result=0, failure[3]={0};
    if (nc_negotiate_v1(&r,sizeof r) || tessera_fn_0(&arg,&result,failure) || result!=42) return 1;
    puts("linked CPU ok"); return 0;
}
"#,
    );
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let output = Command::new("cc")
        .args([
            "-std=c11",
            "-O2",
            "-fPIC",
            "-ffreestanding",
            "-fno-stack-protector",
            "-c",
        ])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c"))
        .arg("-o")
        .arg(runtime.join("core.o"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    manifest(&runtime);
}

fn manifest(runtime: &Path) {
    runtime_package::create(
        runtime,
        Spec {
            identity: requirement().identity,
            components: BTreeMap::from([("core".into(), "core.o".into())]),
            component_requirements: BTreeMap::from([(
                "core".into(),
                BTreeSet::from(["x86_64-linux-gnu-sysv".into()]),
            )]),
            component_dependencies: BTreeMap::new(),
            tools: BTreeMap::new(),
        },
    )
    .unwrap();
}

fn link(
    root: &Path,
    req: &Requirement,
    linker: LinkerChoice,
) -> Result<native_link::LinkReport, String> {
    link_with_launchers(root, req, &[root.join("launcher.o")], linker)
}

fn link_with_launchers(
    root: &Path,
    req: &Requirement,
    launchers: &[PathBuf],
    linker: LinkerChoice,
) -> Result<native_link::LinkReport, String> {
    native_link::link(&LinkRequest {
        target: native_link::TARGET,
        cpu_policy: CpuPolicy::X86_64Baseline,
        emitter_object: &root.join("module.o"),
        launcher_objects: launchers,
        runtime_directory: &root.join("runtime"),
        runtime_requirement: req,
        destination: &root.join("app"),
        cc: Path::new("cc"),
        linker,
        symbols: false,
    })
}

fn links_real_runtime_and_reports_dependencies_without_clobbering(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let report = link(root, &requirement(), linker).unwrap();
    assert_eq!(report.target, native_link::TARGET);
    let expected = if linker == LinkerChoice::Mold {
        Linker::Mold
    } else {
        Linker::System
    };
    assert_eq!(report.linker, expected);
    assert_eq!(report.runtime_components, BTreeSet::from(["core".into()]));
    assert!(report.elf_interpreter.is_some());
    assert!(report.system_libraries.contains("libc.so.6"));
    let first = fs::read(root.join("app")).unwrap();
    let out = Command::new(root.join("app")).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"linked CPU ok\n");
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("without replacing")
    );
    assert_eq!(fs::read(root.join("app")).unwrap(), first);
}

fn rejects_wrong_target_symbols_corruption_and_failed_link_without_publishing(
    linker: LinkerChoice,
) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let mut wrong = requirement();
    wrong.identity.target = "aarch64-unknown-linux-gnu".into();
    assert!(link(root, &wrong, linker).unwrap_err().contains("target"));
    compile(root, "module", "int tessera_fn_0 = 0;");
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("tessera_fn_0")
    );
    compile(root, "module", "int unrelated(void) { return 0; }");
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("tessera_fn_0")
    );
    compile(
        root,
        "module",
        "extern int absent(void); int tessera_fn_0(void) { return absent(); }",
    );
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("link failed")
    );
    assert!(!root.join("app").exists());
    fs::write(root.join("app"), b"unrelated").unwrap();
    assert!(link(root, &requirement(), linker).is_err());
    assert_eq!(fs::read(root.join("app")).unwrap(), b"unrelated");
    let runtime = root.join("runtime/core.o");
    let mut bytes = fs::read(&runtime).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(runtime, bytes).unwrap();
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("corrupted")
    );
    assert_eq!(fs::read(root.join("app")).unwrap(), b"unrelated");
}

fn rejects_wrong_object_architecture_and_launcher_symbols(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let module = root.join("module.o");
    let mut bytes = fs::read(&module).unwrap();
    bytes[18] = 183;
    fs::write(&module, bytes).unwrap();
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("x86-64")
    );
    compile(root, "module", "int tessera_fn_0(void) { return 0; }");
    compile(root, "launcher", "int not_main(void) { return 0; }");
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("exactly one main")
    );
    compile(root, "launcher", "int main; ");
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("must define main as a strong global function")
    );
    compile(
        root,
        "launcher",
        "int main(void) {return 0;} int tessera_fn_2(void) {return 0;}",
    );
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("generated function")
    );
    assert!(!root.join("app").exists());
}

fn entries_require_strong_function_definitions_in_code(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    for source in [
        "__attribute__((weak)) int tessera_fn_0(void) { return 0; }",
        "__attribute__((common)) int tessera_fn_0;",
        "__attribute__((section(\".text\"))) const int tessera_fn_0 = 0;",
        r#"__asm__(".data\n.global tessera_fn_0\n.type tessera_fn_0,@function\ntessera_fn_0: .byte 0");"#,
        r#"__asm__(".text\n.global tessera_fn_0\n.type tessera_fn_0,@gnu_indirect_function\ntessera_fn_0: ret");"#,
        r#"__asm__(".text\n.global tessera_fn_0\ntessera_fn_0: ret");"#,
        r#"__asm__(".global tessera_fn_0\n.set tessera_fn_0,42");"#,
    ] {
        compile(root, "module", source);
        let error = link(root, &requirement(), linker).unwrap_err();
        assert!(
            error.starts_with("emitter object must define"),
            "{source}: {error}"
        );
    }
    compile(
        root,
        "module",
        "__attribute__((visibility(\"hidden\"))) int tessera_fn_0(void) { return 0; }",
    );
    for source in [
        "__attribute__((weak, visibility(\"hidden\"))) int main(void) { return 0; }",
        "__attribute__((common)) int main;",
        "__attribute__((section(\".text\"))) const int main = 0;",
    ] {
        compile(root, "launcher", source);
        let error = link(root, &requirement(), linker).unwrap_err();
        assert!(
            error.contains("must define main as a strong global function"),
            "{source}: {error}"
        );
    }
    assert!(!root.join("app").exists());
    compile(
        root,
        "launcher",
        "__attribute__((visibility(\"protected\"))) int main(void) { return 0; }",
    );
    link(root, &requirement(), linker).unwrap();
}

fn rejects_weak_common_and_hidden_reserved_definitions(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    compile(
        root,
        "module",
        r#"
int tessera_fn_0(void) { return 0; }
__attribute__((weak, visibility("hidden"))) int main(void) { return 0; }
"#,
    );
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("must not define main")
    );
    compile(root, "module", "int tessera_fn_0(void) { return 0; }");
    compile(
        root,
        "launcher",
        r#"
int main(void) { return 0; }
__attribute__((common, visibility("hidden"))) int tessera_fn_99;
"#,
    );
    assert!(
        link(root, &requirement(), linker)
            .unwrap_err()
            .contains("defines a generated function")
    );
    compile(root, "launcher", "int main(void) { return 0; }");
    let runtime = root.join("runtime");
    for source in [
        "__attribute__((common)) int main;",
        "__attribute__((weak, visibility(\"hidden\"))) int tessera_fn_88(void) { return 0; }",
        r#"__asm__(".global tessera_fn_43\n.set tessera_fn_43,42");"#,
    ] {
        fs::remove_file(runtime.join("runtime-manifest.json")).unwrap();
        compile(&runtime, "core", source);
        manifest(&runtime);
        let error = link(root, &requirement(), linker).unwrap_err();
        assert!(
            error.contains("defines a reserved entry symbol"),
            "{source}: {error}"
        );
    }
    assert!(!root.join("app").exists());
}

fn rejects_duplicate_external_symbol_table_records_even_when_weak(linker: LinkerChoice) {
    use object::{
        LittleEndian,
        read::elf::{ElfFile64, FileHeader, Sym},
    };
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let path = compile(
        root,
        "module",
        r#"
int tessera_fn_0(void) { return 0; }
int one(void) { return 0; }
__attribute__((weak, visibility("hidden"))) int two(void) { return 0; }
"#,
    );
    let mut bytes = fs::read(&path).unwrap();
    let file = ElfFile64::<LittleEndian>::parse(bytes.as_slice()).unwrap();
    let endian = file.elf_header().endian().unwrap();
    let table = file.elf_symbol_table();
    let find = |name| {
        table
            .iter()
            .find(|symbol| table.symbol_name(endian, symbol) == Ok(name))
            .unwrap()
    };
    let name_offset = find(b"one").st_name(endian);
    // Rewrite only the ELF st_name of `two`; the assembler normally emits
    // unique names, so both records must be manufactured in one object.
    let field = (find(b"two") as *const _ as usize) - bytes.as_ptr() as usize;
    bytes[field..field + 4].copy_from_slice(&name_offset.to_le_bytes());
    fs::write(path, bytes).unwrap();
    let error = link(root, &requirement(), linker).unwrap_err();
    assert!(error.contains("duplicate symbol \"one\""), "{error}");
    assert!(!root.join("app").exists());
}

fn rejects_two_launcher_objects_defining_main(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let second = compile(
        root,
        "second",
        "__attribute__((visibility(\"hidden\"))) int main(void) { return 0; }",
    );
    let error = link_with_launchers(
        root,
        &requirement(),
        &[root.join("launcher.o"), second],
        linker,
    )
    .unwrap_err();
    assert!(error.contains("exactly one main, found 2"), "{error}");
    assert!(!root.join("app").exists());
}

fn rejects_unwanted_dynamic_search_paths_before_install(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let driver = root.join("cc-with-rpath");
    fs::write(
        &driver,
        "#!/bin/sh\nif [ \"$1\" = -dumpmachine ]; then exec cc \"$@\"; fi\nexec cc -Wl,-rpath,/tmp \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o755)).unwrap();
    let req = requirement();
    let error = native_link::link(&LinkRequest {
        target: native_link::TARGET,
        cpu_policy: CpuPolicy::X86_64Baseline,
        emitter_object: &root.join("module.o"),
        launcher_objects: &[root.join("launcher.o")],
        runtime_directory: &root.join("runtime"),
        runtime_requirement: &req,
        destination: &root.join("app"),
        cc: &driver,
        linker,
        symbols: false,
    })
    .unwrap_err();
    assert!(error.contains("dynamic entry"), "{error}");
    assert!(!root.join("app").exists());
}

fn concurrent_publishers_have_exactly_one_winner(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    setup(work.path());
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            link(work.path(), &requirement(), linker)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            link(work.path(), &requirement(), linker)
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        Command::new(work.path().join("app"))
            .status()
            .unwrap()
            .success()
    );
}

/// Each driver stands for one host. `mold` and `ld` are what its `ld.mold`
/// and its own linker do, and `None` that the host has no `ld.mold`.
#[test]
fn linkers_are_chosen_reported_and_refused_by_what_they_can_do() {
    const WORKS: &str = "exec /usr/bin/ld \"$@\"";
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let hosts = root.join("hosts");
    let run = |name: &str, driver: &str, mold: Option<&str>, linker: &str| {
        let bin = hosts.join(name);
        if !bin.exists() {
            fs::create_dir_all(&bin).unwrap();
            let script = |name: &str, body: &str| {
                let path = bin.join(name);
                let log = format!("echo \"{name} $*\" >> \"${{0%/*}}/log\"\n");
                fs::write(&path, format!("#!/bin/sh\n{log}{body}\n")).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            };
            script("cc", driver);
            script("ld", WORKS);
            script("as", "exec /usr/bin/as \"$@\"");
            if let Some(body) = mold {
                script("ld.mold", body);
            }
        }
        let log = bin.join("log");
        fs::remove_file(&log).ok();
        fs::remove_file(root.join("app")).ok();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "chosen_linker_child", "--ignored", "--nocapture"])
            .env("PATH", &bin)
            .env("TESSERA_LINK_ROOT", root)
            .env("TESSERA_LINK_CHOICE", linker)
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let answer = text
            .split_once("ANSWER ")
            .unwrap_or_else(|| panic!("{text}"));
        let answer = answer.1.split("\nEND").next().unwrap().to_owned();
        assert_eq!(
            answer.starts_with("Ok"),
            root.join("app").exists(),
            "{answer}"
        );
        let log = fs::read_to_string(log).unwrap();
        (
            answer,
            log.lines().filter(|line| line.starts_with("cc ")).count(),
        )
    };
    let cc = "PATH=${0%/*}; export PATH; exec /usr/bin/cc \"$@\"";
    let old = "case \"$*\" in *fuse-ld=mold*) echo \"cc: error: unrecognized command-line option\" >&2; exit 1;; esac\nexec /usr/bin/cc \"$@\"";
    let deaf = "for a do shift; [ \"$a\" = -fuse-ld=mold ] || set -- \"$@\" \"$a\"; done\nPATH=${0%/*}; export PATH; exec /usr/bin/cc \"$@\"";
    let fake = "exec /usr/bin/ld \"$@\"";
    // One driver call asks for the target. Without mold only one more links.
    assert_eq!(run("absent", cc, None, "auto"), ("Ok system".into(), 2));
    assert_eq!(run("absent", cc, None, "system"), ("Ok system".into(), 2));
    let (error, _) = run("absent", cc, None, "mold");
    assert!(
        error.contains("the mold linker is unavailable: "),
        "{error}"
    );
    assert!(error.contains("cannot find"), "{error}");
    for (host, driver, body, reason) in [
        ("old-driver", old, WORKS, "unrecognized command-line option"),
        ("deaf-driver", deaf, WORKS, "does not run it"),
        ("impostor", cc, fake, "does not run it"),
        (
            "failing",
            cc,
            "echo missing libtbb >&2; exit 127",
            "missing libtbb",
        ),
        ("silent", cc, "exit 0", "does not run it"),
        ("crashing", cc, "kill -SEGV $$", "signal"),
        (
            "partial",
            cc,
            "while [ $# -gt 1 ]; do [ \"$1\" = -o ] && echo x > \"$2\"; shift; done; exit 1",
            "collect2",
        ),
    ] {
        let (answer, calls) = run(host, driver, Some(body), "auto");
        assert_eq!((answer.as_str(), calls), ("Ok system", 4), "{host}");
        let (error, _) = run(host, driver, Some(body), "mold");
        assert!(
            error.contains("the mold linker is unavailable: "),
            "{host}: {error}"
        );
        assert!(error.contains(reason), "{host}: {error}");
        assert_eq!(
            run(host, driver, Some(body), "system").0,
            "Ok system",
            "{host}"
        );
    }
    let Some(real) = tool("ld.mold") else { return };
    let real = format!("exec {} \"$@\"", real.display());
    for linker in ["auto", "mold"] {
        // A working mold costs no process beyond the link itself.
        assert_eq!(run("real", cc, Some(&real), linker), ("Ok mold".into(), 2));
    }
    // A mold that runs but cannot link gives an error, never another linker.
    let broken =
        format!("case \"$*\" in *--version*) {real};; esac; echo out of memory >&2; exit 1");
    for linker in ["auto", "mold"] {
        let (error, calls) = run("breaks", cc, Some(&broken), linker);
        assert!(error.contains("link failed (mold linker): "), "{error}");
        assert!(error.contains("out of memory"), "{error}");
        assert_eq!(calls, 3);
    }
    let absent = "extern int absent(void); int tessera_fn_0(void) { return absent(); }";
    compile(root, "module", absent);
    for (linker, name) in [("auto", "mold"), ("mold", "mold"), ("system", "system")] {
        let (error, _) = run("real", cc, Some(&real), linker);
        assert!(
            error.contains(&format!("link failed ({name} linker): ")),
            "{error}"
        );
        assert!(
            error.contains("undefined") && error.contains("absent"),
            "{error}"
        );
    }
    assert_eq!(
        fs::read_dir(root)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".tessera-link-")
            })
            .count(),
        0
    );
}

#[test]
#[ignore = "one host of linkers_are_chosen_reported_and_refused_by_what_they_can_do"]
fn chosen_linker_child() {
    let Some(root) = std::env::var_os("TESSERA_LINK_ROOT") else {
        return;
    };
    let linker = match std::env::var("TESSERA_LINK_CHOICE").unwrap().as_str() {
        "auto" => LinkerChoice::Auto,
        "mold" => LinkerChoice::Mold,
        _ => LinkerChoice::System,
    };
    match link(Path::new(&root), &requirement(), linker) {
        Ok(report) => println!("ANSWER Ok {}\nEND", report.linker.name()),
        Err(error) => println!("ANSWER Err {error}\nEND"),
    }
}

/// Functions that nothing calls are dropped, and the stack is not executable.
fn drops_unused_code_and_refuses_an_executable_stack(linker: LinkerChoice) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    compile(
        root,
        "module",
        r#"
#include <stdint.h>
__attribute__((section(".text.unused"))) const char *unused_function(void) { return "UNUSED-MARKER"; }
__asm__(".section .note.GNU-stack,\"x\",@progbits\n.text");
uint32_t tessera_fn_0(const uint64_t *a, uint64_t *r, uint64_t *failure) { *r = *a + 1; return 0; }
"#,
    );
    link(root, &requirement(), linker).unwrap();
    let data = fs::read(root.join("app")).unwrap();
    for (name, expected) in [
        ("unused_function", false),
        ("UNUSED-MARKER", false),
        ("linked CPU ok", true),
    ] {
        let kept = data
            .windows(name.len())
            .any(|bytes| bytes == name.as_bytes());
        assert_eq!(kept, expected, "{name}");
    }
    let output = Command::new("readelf")
        .args(["-lW"])
        .arg(root.join("app"))
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let stack = text
        .lines()
        .find(|line| line.contains("GNU_STACK"))
        .unwrap();
    assert!(stack.contains("RW ") && !stack.contains("RWE"), "{stack}");
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn link_and_run_on_clean_cpu_host_without_rust_or_network() {
    if std::env::var_os("TESSERA_LINK_CLEAN_CHILD").is_some() {
        let root = Path::new("/work");
        let report = link(root, &requirement(), LinkerChoice::Auto).unwrap();
        assert!(report.system_libraries.contains("libc.so.6"));
        let output = Command::new(root.join("app")).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"linked CPU ok\n");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    setup(work.path());
    fs::copy(
        std::env::current_exe().unwrap(),
        work.path().join("harness"),
    )
    .unwrap();
    let output = Command::new("bwrap")
        .args(["--die-with-parent", "--unshare-all", "--ro-bind", "/usr", "/usr",
               "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib",
               "--symlink", "usr/lib64", "/lib64", "--dev", "/dev",
               "--ro-bind", "/dev/null", "/usr/bin/rustup",
               "--ro-bind", "/dev/null", "/usr/bin/nm", "--bind"])
        .arg(work.path()).arg("/work")
        .args(["--chdir", "/work", "--clearenv", "--setenv", "PATH", "/usr/bin:/bin",
               "--setenv", "TESSERA_LINK_CLEAN_CHILD", "1",
               "/usr/bin/sh", "-c",
                "test ! -x /usr/bin/rustc && test ! -x /usr/bin/cargo && test ! -x /usr/bin/nm && /work/harness --exact link_and_run_on_clean_cpu_host_without_rust_or_network --ignored --nocapture"])
        .output().expect("clean CPU test requires bubblewrap");
    assert!(output.status.success(), "clean host: {output:?}");
}
