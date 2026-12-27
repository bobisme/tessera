//! Which backend `tessera build` uses: an option, else `[build]` in the
//! package's `tessera.toml`, else the default. All other tests name theirs.
#![cfg(all(
    feature = "native-images",
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

use std::{fs, path::Path, process::Command};

const PROGRAM: &str = "main(n) : Int → Int ← n + 1\n";

fn package(root: &Path, name: &str, more: &str, main: &str) {
    fs::create_dir_all(root.join("src")).unwrap();
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{more}");
    fs::write(root.join("tessera.toml"), manifest).unwrap();
    fs::write(root.join("src/main.tes"), main).unwrap();
}

fn tessera(folder: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(folder)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text)
}

/// The backend of a build, without waiting for rustc: Rust has no choice of
/// linker, and says so before it does anything.
fn chosen(folder: &Path, program: &str, flags: &[&str]) -> String {
    let app = folder.join("output");
    let build = ["build", program, "-o", app.to_str().unwrap()];
    let ask = ["--linker", "builtin", "--dependency-inventory"];
    let (built, text) = tessera(folder, &[&build[..], &ask, flags].concat());
    if text.starts_with("--linker requires --backend cranelift or llvm") {
        assert!(!built && !app.exists());
        return "rust".into();
    }
    if !built {
        assert!(!app.exists());
        return text;
    }
    fs::remove_file(app).unwrap();
    let inventory: serde_json::Value = serde_json::from_str(&text).unwrap();
    inventory["backend"].as_str().unwrap().into()
}

/// The default itself. Only this test changes when the default does.
#[test]
fn a_plain_build_uses_cranelift() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("alone.tes"), PROGRAM).unwrap();
    package(&root.join("p"), "p", "", PROGRAM);
    for program in ["alone.tes", "p", "p/tessera.toml", "p/src/main.tes"] {
        assert_eq!(chosen(root, program, &[]), "cranelift", "{program}");
    }
    let (built, text) = tessera(
        root,
        &["build", "alone.tes", "-o", "app", "--build-timings"],
    );
    assert!(built && text.contains(r#""backend":"cranelift""#), "{text}");
}

#[test]
fn a_package_chooses_and_an_option_wins() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let setting = |name: &str| format!("[build]\nbackend = \"{name}\"\n");
    package(&root.join("r"), "r", &setting("rust"), PROGRAM);
    package(&root.join("c"), "c", &setting("cranelift"), PROGRAM);
    package(&root.join("l"), "l", &setting("llvm"), PROGRAM);
    for (program, backend) in [
        ("r", "rust"),
        ("r/src/main.tes", "rust"),
        ("c", "cranelift"),
        ("c/tessera.toml", "cranelift"),
        ("c/src/main.tes", "cranelift"),
    ] {
        assert_eq!(chosen(root, program, &[]), backend, "{program}");
        for other in ["rust", "cranelift"] {
            let named = chosen(root, program, &["--backend", other]);
            assert_eq!(named, other, "{program}");
        }
    }
    // LLVM builds, or is refused because the helper is not here. `--release` is
    // an option that names it, so it wins too.
    let llvm = chosen(root, "l", &[]);
    assert!(llvm.starts_with("llvm"), "{llvm}");
    for program in ["r", "c", "l"] {
        assert_eq!(chosen(root, program, &["--release"]), llvm, "{program}");
    }
    // The one above the program decides, not that of the current directory.
    fs::write(root.join("alone.tes"), PROGRAM).unwrap();
    assert_eq!(chosen(&root.join("r"), "../alone.tes", &[]), "cranelift");
    assert_eq!(chosen(&root.join("r"), "../c", &[]), "cranelift");
    assert_eq!(chosen(&root.join("c"), "../r", &[]), "rust");
}

#[test]
fn the_setting_of_a_dependency_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let rust = "[build]\nbackend = \"rust\"\n";
    package(&root.join("util"), "util", rust, PROGRAM);
    fs::write(
        root.join("util/src/lib.tes"),
        "pub next(n) : Int → Int ← n + 1\n",
    )
    .unwrap();
    let main = "use util (next)\nmain(n) : Int → Int ← next(n)\n";
    let depends = "[dependencies]\nutil = { path = \"../util\" }\n";
    package(&root.join("app"), "app", depends, main);
    assert_eq!(chosen(root, "app", &[]), "cranelift");
    let depends = format!("{depends}{rust}");
    package(&root.join("app"), "app", &depends, main);
    assert_eq!(chosen(root, "app", &[]), "rust");
}

/// Neither the default nor a setting stands in the way of the options that only
/// Rust has.
#[test]
fn builds_that_need_rust_use_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let prints = "use std.io (print)\nmain(s) : String → Result Unit IOError ← print(s)\n";
    package(&root.join("plain"), "plain", "", prints);
    package(
        &root.join("p"),
        "p",
        "[build]\nbackend = \"cranelift\"\n",
        prints,
    );
    for (flags, message) in [
        (
            &["--profile", "replay", "--linker", "builtin"][..],
            "--linker requires a native build, and this target, profile or training always uses Rust",
        ),
        (
            &["--train", "p/src/main.tes"],
            "training does not support ordered CPU builds",
        ),
        (
            &["--profile", "simulation", "--linker", "builtin"],
            "--linker requires a native build, and this target, profile or training always uses Rust",
        ),
    ] {
        for program in ["plain", "p"] {
            let build = ["build", program, "-o", "app"];
            let (built, text) = tessera(root, &[&build[..], flags].concat());
            assert!(!built && text.contains(message), "{flags:?}: {text}");
        }
        let build = ["build", "p", "-o", "app"];
        let named = [&build[..], &["--backend", "cranelift"], flags].concat();
        let (built, text) = tessera(root, &named);
        let refused = "--backend cranelift requires a production CPU build without training";
        assert!(!built && text.contains(refused), "{flags:?}: {text}");
    }
}

#[test]
fn a_setting_that_tessera_does_not_know_makes_the_manifest_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (more, message) in [
        (
            "[build]\nbackend = \"fast\"\n",
            "unknown variant `fast`, expected one of `rust`, `cranelift`, `llvm`",
        ),
        ("[build]\nlarge-int = 1\n", "invalid type: integer `1`"),
        (
            "[build]\nbackend = \"rust\"\nlinker = \"mold\"\n",
            "unknown field `linker`",
        ),
    ] {
        package(&root.join("p"), "p", more, PROGRAM);
        for args in [
            &["build", "p", "-o", "app"][..],
            &["build", "p", "-o", "app", "--backend", "cranelift"],
            &["type", "p"],
        ] {
            let (ok, text) = tessera(root, args);
            assert!(!ok && text.contains(message), "{args:?}: {text}");
            assert!(text.contains("tessera.toml"), "{args:?}: {text}");
        }
        assert!(!root.join("app").exists());
    }
}

/// `--symbols` is about native programs. It goes with every native backend and is
/// never ignored.
#[test]
fn symbols_need_a_native_backend() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("alone.tes"), PROGRAM).unwrap();
    let build = |name: &str, flags: &[&str]| {
        let build = ["build", "alone.tes", "-o", name];
        tessera(root, &[&build[..], flags].concat())
    };
    let named = "--symbols requires --backend cranelift or llvm";
    let always =
        "--symbols requires a native build, and this target, profile or training always uses Rust";
    for (flags, needs) in [
        (&["--symbols", "--backend", "rust"][..], named),
        (&["--symbols", "--profile", "simulation"], always),
        (&["--symbols", "--profile", "replay"], always),
    ] {
        let (built, text) = build("app", flags);
        assert!(!built && text.trim() == needs, "{flags:?}: {text}");
    }
    // The manifest is not on the command line, so the message names it.
    let rust = "[build]\nbackend = \"rust\"\n";
    package(&root.join("r"), "r", rust, PROGRAM);
    let (built, text) = tessera(root, &["build", "r", "-o", "app", "--symbols"]);
    let setting = format!("{named}; tessera.toml chooses rust");
    assert!(!built && text.trim() == setting, "{text}");
    let (built, text) = build("app", &["--backend", "cranelift", "--symbols", "--symbols"]);
    assert!(!built && text.trim() == "duplicate --symbols", "{text}");
    assert!(!root.join("app").exists());
    let size = |name: &str, flags: &[&str]| {
        let (built, text) = build(name, flags);
        assert!(built, "{text}");
        fs::metadata(root.join(name)).unwrap().len()
    };
    let small = size("small", &["--backend", "cranelift"]);
    let large = size("large", &["--symbols"]);
    assert!(large > small + 50_000, "{small} {large}");
    // Built, or refused because the helper is not here.
    let (built, text) = build("release", &["--release", "--symbols"]);
    assert!(built || text.contains("no tessera-llvm"), "{text}");
    if built {
        let release = fs::metadata(root.join("release")).unwrap().len();
        assert!(release > small + 50_000, "{small} {release}");
    }
}

/// The GPU targets went with bn-8kkh6. What is said does not depend on the other
/// options, and `--target cpu` stays.
#[test]
fn a_gpu_target_names_the_tag_that_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("alone.tes"), PROGRAM).unwrap();
    let gone = "this version cannot build for the GPU; the last one that could has the tag archive/training";
    for target in ["cuda", "cuda-tree", "cublas"] {
        for more in [
            &[][..],
            &["--json"],
            &["--symbols"],
            &["--backend", "cranelift"],
            &["--profile", "simulation"],
            &["--require-first-failure"],
            &["--dependency-inventory"],
        ] {
            let build = ["build", "alone.tes", "-o", "app", "--target", target];
            let (built, text) = tessera(root, &[&build[..], more].concat());
            assert!(!built && text.contains(gone), "{target} {more:?}: {text}");
            assert!(!root.join("app").exists());
        }
    }
    for flag in ["--ptx", "--ptx-tree"] {
        let (planned, text) = tessera(root, &["plan", "alone.tes", flag]);
        assert!(!planned && text.contains(gone), "{flag}: {text}");
    }
    let (built, text) = tessera(
        root,
        &["build", "alone.tes", "-o", "app", "--target", "cpu"],
    );
    assert!(built, "{text}");
}

/// So did `--grouped-training`. `--train INPUT` tries variants of a program on an
/// input. It has nothing to do with learning, and stays.
#[test]
fn training_names_the_tag_that_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("alone.tes"), PROGRAM).unwrap();
    let gone =
        "this version has no training; the last one that had it has the tag archive/training";
    let policy = ["--numerical-policy", "cpu-grouped-v1"];
    let group = ["--grouped-training", "missing.json"];
    for flags in [&group[..], &policy, &[group, policy].concat()] {
        for more in [&[][..], &["--backend", "rust"], &["--json"]] {
            let build = ["build", "alone.tes", "-o", "app"];
            let (built, text) = tessera(root, &[&build[..], flags, more].concat());
            assert!(!built && text.contains(gone), "{flags:?} {more:?}: {text}");
            assert!(!root.join("app").exists());
        }
    }
}

#[test]
fn review_and_assurance_name_the_tag_that_has_them() {
    let dir = tempfile::tempdir().unwrap();
    for (command, instead) in [
        ("review", "pull requests"),
        ("assurance", "spec --adequacy"),
    ] {
        let (done, text) = tessera(dir.path(), &[command, "anything"]);
        assert!(!done && text.contains(instead), "{text}");
        assert!(text.contains("archive/review"), "{text}");
    }
}

/// `grad` is an unknown name now, so a program can have a function of that name.
#[test]
fn a_gradient_names_the_tag_that_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let gone = "unknown name 'grad'; this version has no gradients; the last one that had them has the tag archive/training";
    for source in [
        "main(x: Vec F64 n) → Vec F64 n ← grad(sum (x × x), x)\n",
        "fit(x, w) : Vec F64 n × Vec F64 n → Vec F64 n ←\n  loss ← sum (x × w)\n  grad(loss, w)\n",
        "slope(x: Vec F64 n) → Vec F64 n ← grad(sum x, x)\nmain(x: Vec F64 _, s: String) → Vec F64 _ ← slope(x)\n",
    ] {
        fs::write(root.join("g.tes"), source).unwrap();
        for args in [
            &["check", "g.tes", "--no-lean"][..],
            &["build", "g.tes", "-o", "g"],
        ] {
            let (ok, text) = tessera(root, args);
            assert!(!ok && text.contains(gone), "{args:?} {source}: {text}");
        }
    }
    let own = "grad(a: Int, b: Int) → Int ← b - a\nmain(x: Int) → Int ← grad(x, 9)\n";
    fs::write(root.join("own.tes"), own).unwrap();
    let (ok, text) = tessera(root, &["check", "own.tes", "--no-lean"]);
    assert!(ok && !text.contains("shadows"), "{text}");
}

/// The same for `embedding` and `crossEntropy`. What is said to write instead of the
/// first gives the rows that it gave.
#[test]
fn embeddings_and_cross_entropy_say_what_to_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = "write 'map(i ↦ table[i], ids)'";
    let tag = "the last version that had it has the tag archive/training";
    for (name, result, said) in [
        ("embedding", "Matrix F32 t d", write),
        ("crossEntropy", "Vec F32 v", tag),
    ] {
        let source =
            format!("f(table, ids) : Matrix F32 v d × Vec F32 t → {result} ← {name}(table, ids)\n");
        fs::write(root.join("f.tes"), source).unwrap();
        let (ok, text) = tessera(root, &["check", "f.tes", "--no-lean"]);
        let unknown = format!("unknown name '{name}'; it is no longer built in");
        assert!(
            !ok && text.contains(&unknown) && text.contains(said),
            "{text}"
        );
    }
    let rows =
        "main(table: Seq (Seq F32), ids: Seq Int) → Seq (Seq F32) ← map(i ↦ table[i], ids)\n";
    fs::write(root.join("rows.tes"), rows).unwrap();
    fs::write(root.join("input"), "[[[1,2],[3,4],[5,6]],[2,0,2]]").unwrap();
    let (ok, text) = tessera(root, &["run", "rows.tes", "input"]);
    assert!(
        ok && text.trim() == "⟨result: [[5, 6], [1, 2], [5, 6]]⟩",
        "{text}"
    );
}
