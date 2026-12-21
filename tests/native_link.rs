#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};
use tessera::native_link::{
    self, CpuPolicy, LinkRequest,
    runtime_package::{self, Identity, Requirement, Spec},
};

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
        },
    )
    .unwrap();
}

fn link(root: &Path, req: &Requirement) -> Result<native_link::LinkReport, String> {
    link_with_launchers(root, req, &[root.join("launcher.o")])
}

fn link_with_launchers(
    root: &Path,
    req: &Requirement,
    launchers: &[PathBuf],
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
    })
}

#[test]
fn links_real_runtime_and_reports_dependencies_without_clobbering() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let report = link(root, &requirement()).unwrap();
    assert_eq!(report.target, native_link::TARGET);
    assert_eq!(report.runtime_components, BTreeSet::from(["core".into()]));
    assert!(report.elf_interpreter.is_some());
    assert!(report.system_libraries.contains("libc.so.6"));
    let first = fs::read(root.join("app")).unwrap();
    let out = Command::new(root.join("app")).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"linked CPU ok\n");
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("without replacing")
    );
    assert_eq!(fs::read(root.join("app")).unwrap(), first);
}

#[test]
fn rejects_wrong_target_symbols_corruption_and_failed_link_without_publishing() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let mut wrong = requirement();
    wrong.identity.target = "aarch64-unknown-linux-gnu".into();
    assert!(link(root, &wrong).unwrap_err().contains("target"));
    compile(root, "module", "int tessera_fn_0 = 0;");
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("tessera_fn_0")
    );
    compile(root, "module", "int unrelated(void) { return 0; }");
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("tessera_fn_0")
    );
    compile(
        root,
        "module",
        "extern int absent(void); int tessera_fn_0(void) { return absent(); }",
    );
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("link failed")
    );
    assert!(!root.join("app").exists());
    fs::write(root.join("app"), b"unrelated").unwrap();
    assert!(link(root, &requirement()).is_err());
    assert_eq!(fs::read(root.join("app")).unwrap(), b"unrelated");
    let runtime = root.join("runtime/core.o");
    let mut bytes = fs::read(&runtime).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(runtime, bytes).unwrap();
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("corrupted")
    );
    assert_eq!(fs::read(root.join("app")).unwrap(), b"unrelated");
}

#[test]
fn rejects_wrong_object_architecture_and_launcher_symbols() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let module = root.join("module.o");
    let mut bytes = fs::read(&module).unwrap();
    bytes[18] = 183;
    fs::write(&module, bytes).unwrap();
    assert!(link(root, &requirement()).unwrap_err().contains("x86-64"));
    compile(root, "module", "int tessera_fn_0(void) { return 0; }");
    compile(root, "launcher", "int not_main(void) { return 0; }");
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("exactly one main")
    );
    compile(root, "launcher", "int main; ");
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("must define main as a strong global function")
    );
    compile(
        root,
        "launcher",
        "int main(void) {return 0;} int tessera_fn_2(void) {return 0;}",
    );
    assert!(
        link(root, &requirement())
            .unwrap_err()
            .contains("generated function")
    );
    assert!(!root.join("app").exists());
}

#[test]
fn entries_require_strong_function_definitions_in_code() {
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
        let error = link(root, &requirement()).unwrap_err();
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
        let error = link(root, &requirement()).unwrap_err();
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
    link(root, &requirement()).unwrap();
}

#[test]
fn rejects_weak_common_and_hidden_reserved_definitions() {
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
        link(root, &requirement())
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
        link(root, &requirement())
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
        let error = link(root, &requirement()).unwrap_err();
        assert!(
            error.contains("defines a reserved entry symbol"),
            "{source}: {error}"
        );
    }
    assert!(!root.join("app").exists());
}

#[test]
fn rejects_duplicate_external_symbol_table_records_even_when_weak() {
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
    let error = link(root, &requirement()).unwrap_err();
    assert!(error.contains("duplicate symbol \"one\""), "{error}");
    assert!(!root.join("app").exists());
}

#[test]
fn rejects_two_launcher_objects_defining_main() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    setup(root);
    let second = compile(
        root,
        "second",
        "__attribute__((visibility(\"hidden\"))) int main(void) { return 0; }",
    );
    let error =
        link_with_launchers(root, &requirement(), &[root.join("launcher.o"), second]).unwrap_err();
    assert!(error.contains("exactly one main, found 2"), "{error}");
    assert!(!root.join("app").exists());
}

#[test]
fn rejects_unwanted_dynamic_search_paths_before_install() {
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
    })
    .unwrap_err();
    assert!(error.contains("dynamic entry"), "{error}");
    assert!(!root.join("app").exists());
}

#[test]
fn concurrent_publishers_have_exactly_one_winner() {
    let work = tempfile::tempdir().unwrap();
    setup(work.path());
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            link(work.path(), &requirement())
        });
        let b = scope.spawn(|| {
            barrier.wait();
            link(work.path(), &requirement())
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

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn link_and_run_on_clean_cpu_host_without_rust_or_network() {
    if std::env::var_os("TESSERA_LINK_CLEAN_CHILD").is_some() {
        let root = Path::new("/work");
        let report = link(root, &requirement()).unwrap();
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
               "--symlink", "usr/lib", "/lib64", "--dev", "/dev",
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
