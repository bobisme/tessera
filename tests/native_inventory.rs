//! The dependency inventories of both backends, held against each other for the
//! same programs: what a host must provide does not depend on the compiler.
#![cfg(all(
    feature = "native-images",
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, path::Path, process::Command};

/// Parts of the Rust runtime that need nothing from the host.
const INTERNAL: &[&str] = &[
    "array_view",
    "checked_stdio",
    "ordered_bindings",
    "ordered_driver",
    "ordered_scalar_effects",
    "ratio",
    "scalar_collections",
    "scalar_driver",
    "scalar_json_primitives",
    "scalar_text_input",
    "scalar_values",
    "structured_tasks",
    "unicode_lowercase",
    "utf8_word_stream",
    "word_count_report",
];

/// The host effects of which a native inventory names at least one if the Rust
/// one has this component.
fn effects(component: &str) -> &'static [&'static str] {
    match component {
        "directory_bounded_read" => &["fs.read"],
        "directory_file_stream" => &["fs.readFile"],
        "directory_atomic_replacement" => &["fs.replace_atomic"],
        "process_arguments" => &["cli.args"],
        "process_stdout" => &["io.stdout"],
        "system_clock" => &["time.monotonic", "time.wall", "time.timer"],
        "loopback_network" => &["net.connect", "net.listen", "net.resolve", "net.stream"],
        other => panic!("{other} is new: is it something that a host must provide?"),
    }
}

fn inventory(source: &Path, backend: &str) -> Map<String, Value> {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(source)
        .arg("-o")
        .arg(dir.path().join("app"))
        .args(["--backend", backend, "--dependency-inventory"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{backend}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Compare every field. `storage` and `network` say what the program must have
/// there, so that both cannot be wrong in the same way.
fn compare(source: &Path, access: &[&str], network: bool) {
    let mut rust = inventory(source, "rust");
    let mut native = inventory(source, "cranelift");
    for report in [&mut rust, &mut native] {
        assert!(report.remove("artifact").unwrap().is_string());
        let storage = report["storage"].as_array().unwrap();
        assert_eq!(storage.len(), usize::from(!access.is_empty()));
        for directory in storage {
            assert_eq!(directory["access"], json!(access));
        }
        assert_eq!(report.contains_key("network"), network);
    }
    // These differ by design. Each value is pinned here.
    let expected: BTreeSet<&str> = effects_of(&mut rust);
    let given = native.remove("host_effects").unwrap_or(json!([]));
    let given: Vec<&str> = given
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    let mut left: BTreeSet<&str> = given.iter().copied().collect();
    for component in expected {
        let names = effects(component);
        assert!(names.iter().any(|name| left.contains(name)), "{component}");
        left.retain(|name| !names.contains(name));
    }
    assert!(left.is_empty(), "only the native inventory has {left:?}");
    assert_eq!(rust.remove("target_cpu"), Some(json!("native")));
    for (field, value) in [
        ("target_cpu", json!("x86-64-baseline")),
        ("backend", json!("cranelift")),
        ("linker", json!("builtin")),
        ("profile", json!("production")),
        ("runtime_components", json!(["cpu-core-v1"])),
    ] {
        assert_eq!(native.remove(field), Some(value), "{field}");
    }
    // Only native programs have an evaluator to name (`tests/native_second_run.rs`).
    let large_ints = native.remove("large_ints").unwrap();
    let again = large_ints["evaluator"] == "included";
    assert!(!again || given.is_empty() && cfg!(tessera_second_run));
    if again {
        // The evaluator needs it.
        let libraries = native["system_libraries"].as_array_mut().unwrap();
        libraries.retain(|name| name != "libm.so.6");
    }
    let launcher = native.remove("launcher").unwrap();
    let kind = match (network, given.is_empty()) {
        (true, _) => "native-network-v1",
        (false, false) => "native-provider-v1",
        (false, true) if again => "native-second-run-v1",
        (false, true) => "native-launcher-v1",
    };
    assert_eq!(launcher, kind);
    // Everything else, also fields that do not exist yet.
    assert_eq!(rust, native);
}

/// Take the components from a Rust inventory that stand for something a host
/// must provide.
fn effects_of(rust: &mut Map<String, Value>) -> BTreeSet<&'static str> {
    let components = rust.remove("runtime_components").unwrap();
    components
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .filter(|name| !INTERNAL.contains(&name.as_str()))
        .map(|name| &*name.leak())
        .collect()
}

fn repository(path: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// Stock refuses what these programs do, so nothing is there to compare with but
/// the effects that `tessera effects` finds in the source.
fn compare_effects(name: &str, source: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("{name}.tes"));
    std::fs::write(&path, source).unwrap();
    let native = inventory(&path, "cranelift");
    assert_eq!(native["launcher"], "native-provider-v1");
    let given: BTreeSet<_> = (native["host_effects"].as_array().unwrap().iter())
        .map(|name| name.as_str().unwrap().to_owned())
        .collect();
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("effects")
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut expected = BTreeSet::new();
    for definition in found.as_array().unwrap() {
        let witnesses = &definition["effects"]["suspension"]["witnesses"];
        expected.extend(witnesses.as_object().unwrap().keys().cloned());
    }
    assert_eq!(given, expected, "{name}");
    native["storage"].clone()
}

#[test]
fn standard_input() {
    let read = "use std.io (readText)\nmain(n) : Int → Result String IOError ← readText(n)\n";
    compare_effects("stdin", read);
    let both = "use std.io (readBytes, print)\nmain(n) : Int → Result Unit IOError ← print(f\"{isOk(readBytes(n))}\")\n";
    compare_effects("both", both);
}

#[test]
fn the_environment() {
    let get = "use std.env (get)\nmain(name) : String → Bool ← isOk(get(name))\n";
    compare_effects("environment", get);
}

#[test]
fn system_seeds() {
    let seed = "use std.random (systemSeed)\nmain(n) : Int → Bool ← isOk(systemSeed())\n";
    compare_effects("seed", seed);
}

#[test]
fn plain_file_writes() {
    let head = "use std.fs as fs\nmain(name) : String → Result Unit IOError ← ";
    let write = "fs.tryWriteText(name, \"x\")\n";
    let storage = compare_effects("writes", &format!("{head}{write}"));
    assert_eq!(storage.as_array().unwrap().len(), 1);
    let storage = &storage[0];
    assert_eq!(storage["access"], json!(["write"]));
    assert_eq!(storage["grants"], "exact keys: --write=KEY");
    assert_eq!(storage["atomic_replacement_filesystems"], json!([]));
    let rename = "fs.tryRename(name, name)\n";
    let storage = compare_effects("renames", &format!("{head}{rename}"));
    assert_eq!(storage[0]["access"], json!(["rename"]));
    assert_eq!(storage[0]["grants"], "exact keys: --write=KEY");
    let all = "\n  a ← fs.tryReadText(name)?\n  _ ← fs.tryRename(name, name)?\n  _ ← fs.replaceFileAtomic(name, encodeUtf8(a))?\n  ";
    let storage = compare_effects("all", &format!("{head}{all}{write}"));
    let access = json!(["read", "write", "rename", "atomic_replace"]);
    assert_eq!(storage[0]["access"], access);
    let filesystems = &storage[0]["atomic_replacement_filesystems"];
    assert_eq!(filesystems.as_array().unwrap().len(), 3);
}

#[test]
fn a_pure_program() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("pure.tes");
    std::fs::write(&source, "main(n) : Int → Int ← n + 1\n").unwrap();
    compare(&source, &[], false);
}

#[test]
fn reading_and_replacing_files() {
    let source = repository("examples/persistent-store.tes");
    compare(&source, &["read", "atomic_replace"], false);
}

/// Also arguments and output.
#[test]
fn streaming_a_file() {
    let source = repository("examples/std-word-count-stream.tes");
    compare(&source, &["read"], false);
}

#[test]
fn clocks_and_tasks() {
    let source = repository("tests/fixtures/native-coverage/task-deadlines.tes");
    compare(&source, &[], false);
}

/// Its bracket handles signals, which neither inventory names.
#[test]
fn sockets_and_signals() {
    let source = repository("tests/fixtures/network/task-bracket.tes");
    compare(&source, &[], true);
}

#[test]
fn http_requests() {
    let source = repository("tests/fixtures/network/get.tes");
    compare(&source, &[], true);
}

/// A loop that ends with a signal, a clock and sockets in one program.
#[test]
fn serving_with_a_clock_and_sockets() {
    let source = repository("tests/fixtures/network/task-serve.tes");
    compare(&source, &[], true);
}

/// A loop over a channel, without the network.
#[test]
fn serving_a_channel() {
    let source = repository("tests/fixtures/tasks/serve-loops.tes");
    compare(&source, &[], false);
}
