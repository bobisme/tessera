#[path = "support/builds.rs"]
mod builds;

use std::{
    fs,
    path::{Path, PathBuf},
};
use tessera::language::Language;
use tessera::modules::{Project, Selection, Workspace, parse};

fn cli(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(String::from_utf8(out.stdout).unwrap())
    } else {
        Err(String::from_utf8(out.stderr).unwrap())
    }
}

#[test]
fn effects_suites_preserve_order_and_empty_bounds_across_formatting() {
    let text = "pub total(xs: Vec Int n)\n  → Int\n  effects\n  spec\n    requires length xs ≥ 1\n  ← sum(xs)\n";
    let formatted = tessera::format::format(text, Language::Today).unwrap();
    for source in [text, &formatted] {
        assert!(
            tessera::syntax_tree::parse(source, Language::Today)
                .problems
                .is_empty()
        );
        let module = tessera::modules::parse("example.tes", source).unwrap();
        let def = &module.definitions[0];
        assert_eq!(def.effects.as_deref(), Some([].as_slice()));
        assert_eq!(def.clauses.len(), 1);
    }
    for suite in [
        "  effects\n  effects",
        "  effects\n    fs.read\n    fs.read",
        "  effects\n    fs..read",
        "  effects\n    fs.read\n      io.stdout",
        "  effects\n  : Vec Int n → Int",
        "  spec\n    requires length xs ≥ 1\n  effects",
        "  effects fs.read",
    ] {
        let source = format!("pub f(xs)\n{suite}\n  ← xs\n");
        assert!(
            tessera::modules::parse("example.tes", &source).is_err(),
            "{source}"
        );
    }
}

#[test]
fn effects_follow_resolved_imports_branches_and_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("worker.tes"),
        "use std.fs (readText as fetch)\n\
         use std.io (printOrFail as print)\n\
         pub load(enabled, path) ← if enabled then fetch(path) else print(path)\n",
    )
    .unwrap();
    fs::write(
        root.join("app.tes"),
        "use worker as w\nuse std.io (printOrFail as emit)\n\
         flag(path) ←\n  message ← emit(path)\n  true\n\
         pub direct(path) ← w.load(false, path)\n\
         pub deferred(flag) ← w.load(flag)\n\
         pub capture(path) ← w.load(flag(path))\n\
         pub batch(paths) ← paths → map(w.load(true))\n\
         pub apply(callback, value) ← callback(value)\n\
         pub composed(path) ← apply(w.load(true), path)\n\
         pub shadow(w, path) ← w(path)\n\
         pub pureCall(path) ← shadow(x ↦ x, path)\n\
         pub numeric(x) ← quotient(x, 2)\n\
          pub diagonal(x) ← einsum[ii→i](x)\n\
          pub shortCircuit(path) ← true or emit(path)\n\
          pub chain(path) ← 2 < 1 < emit(path)\n\
          pub branchFailure(x) ← if true then 0 else quotient(x, 0)\n",
    )
    .unwrap();
    let exports = cli(root, &["exports", "app.tes", "--json"]).unwrap();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&exports).unwrap();
    let lookup = |name| &rows.iter().find(|r| r["name"] == name).unwrap()["effects"];
    let expected = serde_json::json!(["fs.read", "io.stdout"]);
    assert_eq!(lookup("direct")["inferred"], expected);
    assert!(lookup("direct")["declared"].is_null());
    assert_eq!(lookup("batch")["inferred"], expected);
    assert_eq!(lookup("composed")["inferred"], expected);
    assert_eq!(
        lookup("apply")["callback_variables"],
        serde_json::json!(["callback"])
    );
    assert_eq!(lookup("deferred")["inferred"], serde_json::json!([]));
    assert_eq!(
        lookup("capture")["inferred"],
        serde_json::json!(["io.stdout"])
    );
    assert_eq!(lookup("pureCall")["inferred"], serde_json::json!([]));
    assert_eq!(lookup("pureCall")["unresolved_callback"], false);
    assert_eq!(lookup("numeric")["inferred"], serde_json::json!([]));
    assert_eq!(
        lookup("numeric")["checked_failures"],
        serde_json::json!(["arithmetic"])
    );
    assert_eq!(lookup("diagonal")["inferred"], serde_json::json!([]));
    assert_eq!(lookup("diagonal")["unresolved_callback"], false);
    for name in ["shortCircuit", "chain"] {
        assert_eq!(lookup(name)["inferred"], serde_json::json!(["io.stdout"]));
    }
    assert_eq!(
        lookup("branchFailure")["checked_failures"],
        serde_json::json!(["arithmetic"])
    );
    let effects = cli(root, &["effects", "app.tes"]).unwrap();
    assert!(effects.contains("Inferred effects: {fs.read, io.stdout}"));
    assert!(effects.contains("Declared effects: none"));
}

#[test]
fn impure_predicates_report_the_call_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("worker.tes"),
        "use std.fs (readText as fetch)\n\
         pub probe(path) ← fetch(path)\n",
    )
    .unwrap();
    let imports = "use worker (probe as p)\nrelay(path) ← p(path)\n";
    fs::write(
        root.join("app.tes"),
        format!("{imports}pub check(path)\n  spec\n    requires relay(path)\n  ← path\n"),
    )
    .unwrap();
    let error = cli(root, &["effects", "app.tes"]).unwrap_err();
    for want in [
        "contract predicate must be pure",
        "app.tes:5:14",
        "relay",
        "p at",
        "fetch at",
        "fs.read",
        "worker.tes:2",
    ] {
        assert!(error.contains(want), "missing {want} in {error}");
    }
}

#[test]
fn effects_bounds_are_upper_bounds_and_checked_failures_are_separate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let read = "use std.fs (readText as fetch)\nrelay(path) ← fetch(path)\n";
    fs::write(
        root.join("app.tes"),
        format!("{read}pub load(path)\n  effects\n  ← relay(path)\n"),
    )
    .unwrap();
    let error = cli(root, &["effects", "app.tes"]).unwrap_err();
    for want in [
        "effects bound",
        "app.tes:3:5",
        "relay at",
        "fetch at",
        "fs.read",
    ] {
        assert!(error.contains(want), "missing {want} in {error}");
    }
    fs::write(
        root.join("app.tes"),
        format!(
            "{read}pub load(path)\n  effects\n    fs.read\n    io.stdout\n  ← relay(path)\n\
             pub half(x)\n  effects\n  ← quotient(x, 2)\n"
        ),
    )
    .unwrap();
    let effects = cli(root, &["effects", "app.tes"]).unwrap();
    assert!(effects.contains("Declared effects: {}"));
    assert!(
        effects.contains("Inferred effects: {fs.read}\n  Declared effects: {fs.read, io.stdout}")
    );
    assert!(effects.contains("Checked failures: {arithmetic}"));
}

#[test]
fn check_reports_identifier_warnings_and_rejects_invalid_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unicode.tes");
    let check = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(dir.path())
            .args(["check", "unicode.tes", "--no-lean"])
            .output()
            .unwrap()
    };
    for prefix in ["", "pub "] {
        let src = format!("{prefix}A(xs) ← xs\r\n{prefix}Α(xs) ← A(xs)\r\n");
        fs::write(&path, src).unwrap();
        let out = check();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{err}");
        assert!(err.contains("'Α' is visually confusable with 'A'"), "{err}");
    }
    fs::write(&path, "## test\r\n𝑓(cafe\u{301}) ← café\r\n").unwrap();
    let out = check();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(
        err.contains("line 2:6:") && err.contains("replace with 'café'"),
        "{err}"
    );

    fs::write(&path, b"f(x) \xff").unwrap();
    let out = check();
    assert!(!out.status.success());
    assert!(String::from_utf8(out.stderr).unwrap().contains("UTF-8"));
}

#[test]
fn packages_share_the_same_computation_as_one_file() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    for command in ["run", "inspect", "plan"] {
        let mut args = vec![command, "packages/analysis"];
        if command != "plan" {
            args.push("stats.txt");
        }
        let output = cli(&examples, &args).unwrap();
        args[1] = "stats.tes";
        assert_eq!(output, cli(&examples, &args).unwrap());
    }
    let stats = examples.join("packages/stats");
    let report = cli(&stats, &["exports", ".", "--json"]).unwrap();
    let exports: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(exports.as_array().unwrap().len(), 3);
    assert_eq!(exports[1]["name"], "ordered");
    assert_eq!(exports[1]["clauses"].as_array().unwrap().len(), 2);
    assert!(
        exports[1]["docs"][0]["text"]
            .as_str()
            .unwrap()
            .contains("multiplicities")
    );
    assert_eq!(exports[0]["name"], "mean");
    assert!(
        exports[0]["origin"]["module"]
            .as_str()
            .unwrap()
            .ends_with("basic.tes")
    );
    assert!(!report.contains("center"));
    assert!(
        cli(
            &examples,
            &["spec", "packages/stats/src/basic.tes", "--only", "ordered"]
        )
        .unwrap()
        .contains("Complete:")
    );
    cli(&examples, &["check", "packages/analysis", "--no-lean"]).unwrap();
    let selection = "packages/analysis/src/selection.tes";
    cli(&examples, &["check", selection, "--no-lean"]).unwrap();
    assert_eq!(
        cli(
            &examples,
            &["run", selection, "stats.txt", "--only", "smallest"]
        )
        .unwrap()
        .trim(),
        "⟨result: [1, 2, 3]⟩"
    );
    let tmp = tempfile::tempdir().unwrap();
    for backend in builds::backends() {
        let bin = tmp.path().join(backend);
        cli(
            tmp.path(),
            &[
                "build",
                "--backend",
                backend,
                examples.join("packages/analysis").to_str().unwrap(),
                "-o",
                backend,
            ],
        )
        .unwrap();
        let output = std::process::Command::new(bin)
            .stdin(fs::File::open(examples.join("stats.txt")).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "⟨mean: 3, variance: 2⟩"
        );
    }
    assert_eq!(
        cli(&stats, &["modules", "../analysis"])
            .unwrap()
            .lines()
            .count(),
        4
    );
    assert_eq!(
        cli(
            &stats,
            &["run", "../analysis/src/main.tes", "../../stats.txt"]
        )
        .unwrap()
        .trim(),
        "⟨mean: 3, variance: 2⟩"
    );
}

#[test]
fn import_errors_have_both_origins() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.tes"), "pub f ← sum\nhidden ← sort\n").unwrap();
    fs::write(root.join("b.tes"), "pub f ← length\n").unwrap();
    let file = root.join("program.tes");
    fs::write(&file, "use a (f)\nmain(x) ←\n  f ← f(x)\n  f").unwrap();
    let p = Project::load(&file).unwrap();
    assert_eq!(p.files[&p.workspace.entry].references["main"].len(), 1);
    assert!(
        parse("test.tes", "main(x) ←\n  y ← x\n  y ← x\n  y")
            .unwrap_err()
            .contains("duplicate local")
    );
    for (imports, body, message) in [
        ("use a (hidden)", "x", "private name"),
        ("use a as s", "s.hidden x", "private name"),
        ("use a (absent)", "x", "no export"),
        ("use a", "a.missing x", "no export"),
        ("use a (*)\nuse b (f)", "f x", "duplicate binding"),
        ("use super.a", "x", "escapes package"),
        ("use missing", "x", "not found"),
    ] {
        fs::write(&file, format!("{imports}\nmain(x) ← {body}")).unwrap();
        let err = Project::load(&file).unwrap_err();
        assert!(
            err.contains("program.tes:") && err.contains(message),
            "{err}"
        );
        if message == "duplicate binding" {
            assert!(err.contains("a.tes") && err.contains("b.tes"));
        }
    }
    fs::write(&file, "use a (f)\nmain(x) ← f(x)").unwrap();
    fs::write(root.join("a.tes"), "pub use b (f)").unwrap();
    fs::write(root.join("b.tes"), "pub use a (f)").unwrap();
    let error = Project::load(&file).unwrap_err();
    assert!(
        error.contains("import cycle") && error.contains("a.tes:1") && error.contains("b.tes:1"),
        "{error}"
    );
    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("a/mod.tes"), "pub f ← sum").unwrap();
    assert!(
        Project::load(file)
            .unwrap_err()
            .contains("ambiguous module")
    );
}

#[test]
fn edition_prelude_and_embedded_std_resolve_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = package(root, "app", "");
    let file = app.join("src/main.tes");
    let bridge = app.join("src/bridge.tes");
    fs::write(&bridge, "pub use std.array (sum as reduce)").unwrap();
    fs::write(
        &file,
        "use std.array as arr\nuse bridge (reduce)\nsum(xs) ← length(xs)\nmain(xs) ← ⟨local: sum(xs) ∥ qualified: arr.sum(xs) ∥ reexport: reduce(xs)⟩",
    )
    .unwrap();
    fs::write(root.join("input"), "1 2 3").unwrap();
    let p = Project::load(&file).unwrap();
    let source = &p.files[&p.workspace.entry];
    let origin = &source.bindings["reduce"].target;
    assert_eq!(source.references["main"][1].target, *origin);
    assert_eq!(origin.definition.as_deref(), Some("total"));
    assert!(origin.module.to_str().unwrap().starts_with("tessera-std:/"));
    assert!(
        tessera::modules::std_source(&origin.module)
            .unwrap()
            .contains("pub total")
    );
    assert_eq!(source.warnings[0].site.text, "sum");
    let exports = cli(&app, &["exports", "src/bridge.tes", "--json"]).unwrap();
    let exports: serde_json::Value = serde_json::from_str(&exports).unwrap();
    assert_eq!(exports[0]["origin"], serde_json::to_value(origin).unwrap());
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["run", "app", "input"])
        .output()
        .unwrap();
    let stderr = String::from_utf8(run.stderr).unwrap();
    assert!(run.status.success(), "{stderr}");
    // Only a command that looks at names warns, as `check` does.
    assert!(!stderr.contains("warning"), "{stderr}");
    assert_eq!(
        String::from_utf8(run.stdout).unwrap().trim(),
        "⟨local: 3, qualified: 6, reexport: 6⟩"
    );

    let reports: Vec<serde_json::Value> = [
        cli(root, &["modules", "app", "--json"]).unwrap(),
        cli(&app, &["modules", ".", "--json"]).unwrap(),
    ]
    .iter()
    .map(|text| serde_json::from_str(text).unwrap())
    .collect();
    assert_eq!(reports[0], reports[1]);
    let std_package = reports[0]["workspace"]["packages"]
        .as_object()
        .unwrap()
        .values()
        .find(|p| p["name"] == "std")
        .unwrap();
    assert_eq!(std_package["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(std_package["edition"], "1");
    assert!(
        reports[0]["files"]
            .get(origin.module.to_str().unwrap())
            .is_some()
    );
    let prelude: serde_json::Value =
        serde_json::from_str(&cli(root, &["prelude", "--json"]).unwrap()).unwrap();
    assert_eq!(prelude["edition"], "1");
    for name in [
        "Some", "None", "Ok", "Err", "sum", "length", "sort", "take", "map",
    ] {
        assert!(
            prelude["names"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(name))
        );
    }

    fs::write(
        root.join("local.tes"),
        "main(xs) ←\n  length ← length(xs)\n  length",
    )
    .unwrap();
    let local = Project::load(root.join("local.tes")).unwrap();
    let warning = &local.files[&local.workspace.entry].warnings[0];
    assert_eq!((warning.site.line, warning.site.start), (1, 2));
    assert_eq!(
        cli(root, &["run", "local.tes", "input"]).unwrap().trim(),
        "⟨result: 3⟩"
    );
}

#[test]
fn standard_statistics_share_reductions_and_keep_cpu_precision() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let program = include_str!("../examples/std-stats.tes");
    fs::write(root.join("stats.tes"), program).unwrap();
    fs::write(root.join("stats32.tes"), program.replace("F64", "F32")).unwrap();
    fs::write(root.join("input"), "1 2 3 4 5").unwrap();
    for (file, ty, root_two) in [
        ("stats.tes", "F64", "1.4142135623730951"),
        ("stats32.tes", "F32", "1.4142135"),
    ] {
        let report = format!("⟨sum: 15, count: 5, mean: 3, variance: 2, stddev: {root_two}⟩");
        assert_eq!(cli(root, &["run", file, "input"]).unwrap().trim(), report);
        let plan = cli(root, &["plan", file]).unwrap();
        // One input sum, one count, one mean and one variance are used across
        // the record fields and within the calls to variance and stddev.
        assert_eq!(plan.matches("= Sum %").count(), 2, "{plan}");
        assert_eq!(plan.matches("= Length %0").count(), 1, "{plan}");
        for step in [
            format!("%3 : {ty} = %1 / %2"),
            format!("%4 : Vec {ty} n = %0 - %3"),
            format!("%7 : {ty} = %6 / %2"),
            format!("%8 : {ty} = Unary(\"sqrt\") %7"),
        ] {
            assert!(plan.contains(&step), "{plan}");
        }
        assert_eq!(plan.matches(" / ").count(), 2, "{plan}");
        assert!(
            cli(root, &["check", file, "--no-lean"])
                .unwrap()
                .contains("type checked")
        );
        for backend in builds::backends() {
            let binary = format!("{backend}-{file}");
            cli(
                root,
                &[
                    "build",
                    "--backend",
                    backend,
                    file,
                    "--target",
                    "cpu",
                    "-o",
                    &binary,
                ],
            )
            .unwrap();
            let native = |input: &str| {
                std::process::Command::new(root.join(&binary))
                    .stdin(fs::File::open(root.join(input)).unwrap())
                    .output()
                    .unwrap()
            };
            let out = native("input");
            assert!(out.status.success(), "{:?}", out.stderr);
            assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), report);
            fs::write(root.join("empty"), "").unwrap();
            let out = native("empty");
            assert!(!out.status.success());
            assert!(
                String::from_utf8(out.stderr)
                    .unwrap()
                    .contains("division by zero")
            );
        }
    }

    fs::write(root.join("rounding"), "16777216 1 -16777216").unwrap();
    let double = cli(root, &["run", "stats.tes", "rounding"]).unwrap();
    let single = cli(root, &["run", "stats32.tes", "rounding"]).unwrap();
    assert!(
        double.contains("sum: 1, count: 3, mean: 0.3333333333333333"),
        "{double}"
    );
    assert!(single.contains("sum: 0, count: 3, mean: 0"), "{single}");
}

#[test]
fn standard_statistics_check_empty_and_integer_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("empty"), "").unwrap();
    fs::write(root.join("singleton"), "-3.5").unwrap();
    for (function, result) in [("mean", "-3.5"), ("variance", "0"), ("stddev", "0")] {
        fs::write(
            root.join("one.tes"),
            format!("use std.stats ({function})\nmain(xs: Vec F64 n) → F64 ← {function} xs"),
        )
        .unwrap();
        let err = cli(root, &["run", "one.tes", "empty"]).unwrap_err();
        assert!(
            err.contains("stats.tes") && err.contains("division by zero"),
            "{err}"
        );
        assert_eq!(
            cli(root, &["run", "one.tes", "singleton"]).unwrap().trim(),
            format!("⟨result: {result}⟩")
        );
    }

    fs::write(
        root.join("int.tes"),
        "use std.stats (mean, variance)\nmain(xs) ← ⟨mean: mean(xs) ∥ variance: variance(xs)⟩",
    )
    .unwrap();
    fs::write(root.join("integers"), "1 2").unwrap();
    assert_eq!(
        cli(root, &["run", "int.tes", "integers"]).unwrap().trim(),
        "⟨mean: 1.5, variance: 0.25⟩"
    );
    fs::write(root.join("overflow"), "9223372036854775807 1").unwrap();
    let value = cli(root, &["run", "int.tes", "overflow"]).unwrap();
    assert!(
        value.starts_with("⟨mean: 4611686018427388000, variance: 2126764793255865"),
        "{value}"
    );
    let err = cli(root, &["run", "int.tes", "empty"]).unwrap_err();
    assert!(err.contains("division by zero"), "{err}");

    fs::write(
        root.join("reductions.tes"),
        "use std.array as a\nmain(xs: Vec F32 n) → ⟨sum: F32 ∥ count: F32⟩ ← ⟨sum: a.sum(xs) ∥ count: a.length(xs)⟩",
    )
    .unwrap();
    assert_eq!(
        cli(root, &["run", "reductions.tes", "empty"])
            .unwrap()
            .trim(),
        "⟨sum: 0, count: 0⟩"
    );
    fs::write(
        root.join("roots.tes"),
        "use std.math (sqrt as root)\nmain(xs: Vec F32 n) → Vec F32 n ← root(xs)",
    )
    .unwrap();
    fs::write(root.join("squares"), "4 9").unwrap();
    assert_eq!(
        cli(root, &["run", "roots.tes", "squares"]).unwrap().trim(),
        "⟨result: [2, 3]⟩"
    );
    let err = cli(root, &["run", "roots.tes", "singleton"]).unwrap_err();
    assert!(err.contains("sqrt overflow or invalid argument"), "{err}");

    fs::write(
        root.join("api.tes"),
        "pub use std.stats (mean, variance, stddev)\npub use std.math (sqrt as root, square)",
    )
    .unwrap();
    let report = cli(root, &["exports", "api.tes", "--json"]).unwrap();
    let exports: Vec<serde_json::Value> = serde_json::from_str(&report).unwrap();
    for (name, source) in [
        ("mean", "stats.tes"),
        ("variance", "stats.tes"),
        ("stddev", "stats.tes"),
        ("root", "math/numeric.tes"),
        ("square", "math/numeric.tes"),
    ] {
        let export = exports.iter().find(|row| row["name"] == name).unwrap();
        let origin = format!("tessera-std:/{}/1/{source}", env!("CARGO_PKG_VERSION"));
        assert_eq!(export["origin"]["module"], origin);
        if name != "square" {
            assert!(
                export["docs"].as_array().unwrap().iter().any(|d| {
                    let text = d["text"].as_str().unwrap();
                    text.contains("F32") && text.contains("F64")
                }),
                "{export}"
            );
        }
    }
}

#[test]
fn standard_array_wrappers_match_local_operations() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let double = include_str!("../examples/std-attention.tes");
    let single = "use std.linalg (projectF32)
use std.nn
main(x: Matrix F32 2 3,w: Matrix F32 3 2) → ⟨value: Matrix F32 2 2 ∥ loss: F32⟩ ←
  q ← x → projectF32(w)
  k ← nn.layerNormRowsF32(q)
  value ← nn.causalAttentionF32((q @ (k → transpose)) × 0.75,q)
  loss ← sum(value²)
  ⟨value: value ∥ loss: loss⟩";
    fs::write(root.join("input"), "1 2 -1 3 0 4  0.5 1 2 -2 1 0.5").unwrap();
    for (source, projection, norm, attention, reference) in [
        (
            double,
            "x → project(w)",
            "nn.layerNormRows(q)",
            "nn.scaledAttention(q, k, q)",
            "attention(q,k,q)",
        ),
        (
            single,
            "x → projectF32(w)",
            "nn.layerNormRowsF32(q)",
            "nn.causalAttentionF32((q @ (k → transpose)) × 0.75,q)",
            "causalSoftmax((q @ (k → transpose)) × 0.75) @ q",
        ),
    ] {
        let local = source
            .lines()
            .filter(|line| !line.starts_with("use "))
            .collect::<Vec<_>>()
            .join("\n")
            .replace(projection, "x @ w")
            .replace(norm, "q → layerNorm 1")
            .replace(attention, reference);
        fs::write(root.join("imported.tes"), source).unwrap();
        fs::write(root.join("local.tes"), local).unwrap();
        let expected = cli(root, &["run", "local.tes", "input"]).unwrap();
        let actual = cli(root, &["run", "imported.tes", "input"]).unwrap();
        assert_eq!(actual, expected);
        assert!(
            actual.contains("value: [[") && actual.contains("loss: "),
            "{actual}"
        );
        let plan = cli(root, &["plan", "imported.tes"]).unwrap();
        for module in ["/1/linalg.tes", "/1/nn.tes"] {
            assert!(plan.contains(module), "{plan}");
        }
        assert!(
            cli(root, &["check", "imported.tes", "--no-lean"])
                .unwrap()
                .contains("type checked")
        );
    }
}

#[test]
fn standard_array_wrappers_preserve_precision_and_checked_failures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("api.tes"),
        "pub use std.linalg (*)\npub use std.nn (*)",
    )
    .unwrap();
    let report = cli(root, &["exports", "api.tes", "--json", "--expanded"]).unwrap();
    let exports: Vec<serde_json::Value> = serde_json::from_str(&report).unwrap();
    for (name, module) in [
        ("project", "linalg"),
        ("projectF32", "linalg"),
        ("layerNormRows", "nn"),
        ("layerNormRowsF32", "nn"),
        ("scaledAttention", "nn"),
        ("causalAttentionF32", "nn"),
    ] {
        let export = exports.iter().find(|row| row["name"] == name).unwrap();
        let origin = format!("tessera-std:/{}/1/{module}.tes", env!("CARGO_PKG_VERSION"));
        assert_eq!(export["origin"]["module"], origin);
        assert_eq!(export["effects"]["inferred"], serde_json::json!([]));
        assert!(!export["docs"].as_array().unwrap().is_empty());
    }

    fs::write(root.join("input"), "1 1 1  16777216 1 -16777216").unwrap();
    for (precision, name, value) in [("F64", "project", 1), ("F32", "projectF32", 0)] {
        let source = format!(
            "use std.linalg ({name})\n\
             main(w: Matrix {precision} 3 1,x: Matrix {precision} 1 3) → Matrix {precision} 1 1 ← {name}(w,x)"
        );
        fs::write(root.join("project.tes"), &source).unwrap();
        let actual = cli(root, &["run", "project.tes", "input"]).unwrap();
        assert_eq!(actual.trim(), format!("⟨result: [[{value}]]⟩"));
        fs::write(
            root.join("mismatch.tes"),
            source.replace(
                &format!("Matrix {precision} 1 3"),
                &format!("Matrix {precision} 1 2"),
            ),
        )
        .unwrap();
        let mismatch = cli(root, &["plan", "mismatch.tes"]).unwrap_err();
        assert!(
            mismatch.contains("linalg.tes") && mismatch.contains("conflict"),
            "{mismatch}"
        );
    }

    for (source, dims, input, diagnostic) in [
        (
            "use std.linalg (projectF32)\nmain(w: Matrix F32 1 1,x: Matrix F32 1 1) → Matrix F32 1 1 ← projectF32(w,x)",
            "",
            "2e20 2e20",
            "non-finite matrix product",
        ),
        (
            "use std.nn (layerNormRowsF32)\nmain(x: Matrix F32 1 d) → Matrix F32 1 d ← layerNormRowsF32(x)",
            "d=0",
            "",
            "normalization needs a nonempty axis",
        ),
        (
            "use std.nn (layerNormRowsF32)\nmain(x: Matrix F32 1 2) → Matrix F32 1 2 ← layerNormRowsF32(x)",
            "",
            "-2e20 2e20",
            "non-finite layerNorm statistics",
        ),
        (
            "use std.nn (scaledAttention)\nmain(q: Matrix F64 1 1,k: Matrix F64 n 1,v: Matrix F64 n 1) → Matrix F64 1 1 ← scaledAttention(q,k,v)",
            "n=0",
            "1",
            "attention needs nonempty depth and keys",
        ),
    ] {
        fs::write(root.join("invalid.tes"), source).unwrap();
        fs::write(root.join("invalid.input"), input).unwrap();
        let error = cli(
            root,
            &["run", "invalid.tes", "invalid.input", "--dims", dims],
        )
        .unwrap_err();
        assert!(error.contains(diagnostic), "{error}");
    }
}

#[test]
fn std_roots_and_conflicting_import_bindings_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = package(dir.path(), "app", "");
    let file = pkg.join("src/main.tes");
    for (import, expected) in [
        (
            "use std.array (*)",
            "prelude name; import the names that you use, as in '(",
        ),
        (
            "use std.array (sum as measure, length as measure)",
            "duplicate binding 'measure'",
        ),
        ("use std.array as std", "'std' is reserved"),
        ("use std.array.reductions", "no export 'reductions'"),
        ("use std.missing", "no export 'missing'"),
        ("use package.std", "reserved root module 'std'"),
        ("use package.std.array", "reserved root module 'std'"),
    ] {
        fs::write(&file, format!("{import}\nmain(xs) ← xs")).unwrap();
        let err = Project::load(&file).unwrap_err();
        assert!(err.contains(expected), "{err}");
    }
    fs::write(&file, "use std.array as arr\nmain(xs) ← arr.length(xs)").unwrap();
    fs::write(pkg.join("src/std.tes"), "pub array(xs) ← reverse(xs)").unwrap();
    assert!(Project::load(&file).is_ok());
    assert!(
        Project::load_package(&pkg)
            .unwrap_err()
            .contains("reserved root module 'std'")
    );
    fs::write(
        pkg.join("tessera.toml"),
        "[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nstd={path='../fake'}",
    )
    .unwrap();
    assert!(
        Project::load(&file)
            .unwrap_err()
            .contains("invalid dependency alias 'std'")
    );
}

#[test]
fn qualified_names_and_diamond_reexports_preserve_scope() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lib = package(root, "libpkg", "");
    fs::write(root.join("plain.tes"), "main() ← sum").unwrap();
    assert!(
        cli(root, &["run", "plain.tes", "input"])
            .unwrap_err()
            .contains("an entry without an input")
    );
    let app = package(root, "client", "dep={path='../libpkg'}");
    fs::write(
        lib.join("src/base.tes"),
        "pub count ← length\npub total ← sum",
    )
    .unwrap();
    fs::write(lib.join("src/left.tes"), "pub use base (count)").unwrap();
    fs::write(lib.join("src/right.tes"), "pub use base (count as size)").unwrap();
    fs::write(
        lib.join("src/lib.tes"),
        "pub use self.left (*)\npub use self.right (*)\npub use self.base as api",
    )
    .unwrap();
    let file = app.join("src/main.tes");
    fs::write(&file,"use dep (*)\nuse dep.api as s\nmain(x) ←\n  total ← s.total(x)\n  ⟨count: count(x) ∥ size: size(x) ∥ total: total⟩").unwrap();
    fs::write(root.join("input"), "1 2 3").unwrap();
    let project = Project::load(&file).unwrap();
    let scope = &project.files[&project.workspace.entry];
    assert_eq!(
        scope.bindings["count"].target,
        scope.bindings["size"].target
    );
    assert_eq!(scope.references["main"].len(), 3);
    assert_eq!(
        cli(root, &["run", "client", "input"]).unwrap().trim(),
        "⟨count: 3, size: 3, total: 6⟩"
    );
    fs::write(&file, "use dep.base (total)\nmain(x) ← total(x)").unwrap();
    assert!(
        Project::load(&file)
            .unwrap_err()
            .contains("no export 'base'")
    );
    fs::write(app.join("src/dep.tes"), "pub f ← sum").unwrap();
    assert!(
        Project::load(&file)
            .unwrap_err()
            .contains("ambiguous module")
    );
}

#[test]
fn cycles_include_unused_definitions_and_callback_sites() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cycle.tes");
    for body in [
        "a(x) ← a(x)",
        "a(x) ← b(x)\nb(x) ← c(x)\nc(x) ← a(x)",
        "a(x) ← x → apply(a, _)\napply(g,x) ← g(x)",
    ] {
        fs::write(&file, format!("main ← sum\n{body}")).unwrap();
        let e = Project::load(&file).unwrap_err();
        assert!(
            e.contains("recursive call cycle")
                && e.contains("a at ")
                && e.contains("cycle.tes:2:")
                && e.ends_with("→ a"),
            "{e}"
        );
        if body.contains("c(x)") {
            assert!(e.contains("b at ") && e.contains("c at "));
        }
    }
    fs::write(
        &file,
        "main(x) ← a(x) + b(x)\na(x) ← c(x)\nb(x) ← c(x)\nc ← sum",
    )
    .unwrap();
    Project::load(&file).unwrap();
}

#[test]
fn explicit_entries_and_standalone_main() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("input"), "3 2 1").unwrap();
    fs::write(root.join("plain.tes"), "main ← sum\nlater ← length").unwrap();
    assert!(
        cli(root, &["run", "plain.tes", "input"])
            .unwrap()
            .contains("result: 6")
    );
    fs::write(root.join("plain.tes"), "helper ← sum\nlater ← ?").unwrap();
    assert!(
        cli(root, &["run", "plain.tes", "input"])
            .unwrap_err()
            .contains("no implementation")
    );
    let lib = package(root, "libpkg", "");
    fs::write(lib.join("src/lib.tes"), "secret ← length\npub f ← ?").unwrap();
    assert!(
        cli(root, &["run", "libpkg", "input"])
            .unwrap_err()
            .contains("src/main.tes")
    );
    assert!(
        cli(
            root,
            &["run", "libpkg/src/lib.tes", "--only", "secret", "input"]
        )
        .unwrap()
        .contains("result: 3")
    );
    assert!(
        cli(root, &["run", "libpkg/src/lib.tes", "--only", "bad"])
            .unwrap_err()
            .contains("no local definition")
    );
    fs::write(lib.join("src/tools.tes"), "main ← sum\nother ← ?").unwrap();
    assert!(
        cli(root, &["run", "libpkg/src/tools.tes", "input"])
            .unwrap()
            .contains("result: 6")
    );
}

const SMALLEST: &str = "pub smallest(items)\n  spec\n    requires length items ≥ 3\n    ensures length result = 3\n    ensures nondecreasing result\n    ensures smallestOf(result, items)\n  ← ";

#[test]
fn search_uses_only_checked_exports_and_never_inserts_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let goal = format!("{SMALLEST}?");
    fs::write(root.join("goal.tes"), &goal).unwrap();
    let helper = root.join("helper.tes");
    let sort = include_str!("../examples/sort.tes");
    fs::write(
        root.join("first.tes"),
        include_str!("../examples/helpers/first.tes"),
    )
    .unwrap();
    fs::write(
        root.join("api.tes"),
        "pub use helper (ascending as ordered)",
    )
    .unwrap();
    let args = [
        "synth",
        "goal.tes",
        "--no-lean",
        "--use",
        "first=first.tes",
        "--use",
        "ordered=helper.tes",
    ];
    for (source, why) in [
        (sort.replace("pub ", ""), "exactly one"),
        (format!("{sort}\npub other(xs) ← xs"), "exactly one"),
        (sort.replace("xs → sort", "?"), "no implementation"),
        (sort.replace("xs → sort", "ascending xs"), "recursive"),
        (
            sort.replace("xs → sort", "xs → reverse"),
            "cannot establish",
        ),
    ] {
        fs::write(&helper, source).unwrap();
        let e = cli(root, &args).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    fs::write(&helper, sort).unwrap();
    let mut through_api = args;
    through_api[6] = "ordered=api.tes";
    let source = cli(root, &[through_api.as_slice(), &["--source"]].concat()).unwrap();
    assert!(source.contains("xs → ordered → first"), "{source}");
    let e = cli(root, &[args.as_slice(), &["--write"]].concat()).unwrap_err();
    assert!(e.contains("self-contained"), "{e}");
    assert_eq!(fs::read_to_string(root.join("goal.tes")).unwrap(), goal);
}

#[test]
fn scoped_operands_are_resolved_before_backend_selection() {
    use tessera::modules::ContractBinding::*;
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("pairs.tes");
    let src = "pub pair(α: Vec Int m, β: Vec Int n) → ⟨left: Vec Int m ∥ right: Vec Int n⟩\n  spec\n    requires m ≥ n\n    ensures same(result.right, β, α)\n  ← ?\nmain(x) ← pair(x, x)";
    fs::write(&file, src).unwrap();
    let project = Project::load(&file).unwrap();
    let refs = &project.files[&project.workspace.entry].contracts["pair"];
    assert!(matches!(
        refs.iter()
            .map(|r| &r.binding)
            .collect::<Vec<_>>()
            .as_slice(),
        [
            Dimension,
            Dimension,
            Result,
            Field,
            Parameter(1),
            Parameter(0)
        ]
    ));
    for r in refs {
        assert_eq!(
            &src.lines().nth(r.site.line).unwrap()[r.site.start..r.site.end],
            r.site.text
        );
    }
    let err = cli(tmp.path(), &["check", "pairs.tes", "--no-lean"]).unwrap_err();
    assert!(
        err.contains("unchecked specification") && err.contains("conditional on"),
        "{err}"
    );
    for (from, to, why) in [
        ("m ≥ n", "result ≥ n", "out-of-scope"),
        ("m ≥ n", "m - missing ≥ n", "out-of-scope"),
        ("result.right", "result.missing", "unknown result field"),
        ("Int n⟩", "Int k⟩", "unbound output dimension"),
        ("Int m,", "Int β,", "collides"),
    ] {
        fs::write(&file, src.replace(from, to)).unwrap();
        let e = Project::load(&file).err().unwrap();
        assert!(e.contains(why), "{e}");
    }
}

#[test]
fn choose_contract_or_hole_and_check_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("choose.tes");
    fs::write(
        &file,
        format!(
            "{SMALLEST}?\n{}?",
            SMALLEST.replace("smallest(", "another(")
        ),
    )
    .unwrap();
    for cmd in ["synth", "spec"] {
        let err = cli(root, &[cmd, "choose.tes"]).unwrap_err();
        assert!(err.contains("smallest, another"), "{err}");
    }
    cli(root, &["spec", "choose.tes", "--only", "smallest"]).unwrap();
    let body = cli(
        root,
        &[
            "synth",
            "choose.tes",
            "--only",
            "another",
            "--no-lean",
            "--source",
        ],
    )
    .unwrap();
    assert!(body.contains("take(3)"), "{body}");
    fs::write(
        &file,
        format!("{}?", SMALLEST.replace("length items", "length xs")),
    )
    .unwrap();
    assert!(
        cli(root, &["spec", "choose.tes"])
            .unwrap_err()
            .contains("out-of-scope")
    );
}

#[test]
fn fill_record_and_report_holes_in_field_order() {
    let root = tempfile::tempdir().unwrap();
    for src in [
        include_str!("../examples/specs/top-three-seven.tes"),
        include_str!("../examples/specs/frequency-summary.tes"),
        include_str!("../examples/specs/report.tes"),
        include_str!("../examples/specs/relations.tes"),
    ] {
        let file = root.path().join("target.tes");
        let original = src.replace('\n', "\r\n");
        fs::write(&file, &original).unwrap();
        cli(
            root.path(),
            &["synth", "target.tes", "--write", "--no-lean"],
        )
        .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(original.split_once('?').unwrap().0));
        assert!(!text.replace("\r\n", "").contains('\n'));
        cli(root.path(), &["check", "target.tes", "--no-lean"]).unwrap();
    }
}

#[test]
fn write_one_validated_hole_preserving_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("partial.tes");
    let original =
        format!("## μ example\n{SMALLEST}? # keep me\nother(xs) ← ?\n").replace('\n', "\r\n");
    fs::write(&file, &original).unwrap();
    let args = [
        "synth",
        "partial.tes",
        "--only",
        "smallest",
        "--write",
        "--no-lean",
    ];
    cli(root, &args).unwrap();
    let edited = fs::read_to_string(&file).unwrap();
    assert_eq!(edited, original.replacen('?', "items → sort → take(3)", 1));
    assert!(cli(root, &args).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    let header = parse(&file, &original).unwrap().definitions[0]
        .header()
        .unwrap();
    let candidate = tessera::synthesize(&header).unwrap();
    assert!(
        tessera::modules::write_candidate(&file, &original, Some("smallest"), &candidate)
            .unwrap_err()
            .contains("source changed")
    );
    let shadow = format!("sort ← reverse\n{original}");
    fs::write(&file, &shadow).unwrap();
    assert!(cli(root, &args).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), shadow);
}

#[test]
fn check_package_includes_unimported_modules_and_excludes_nested_packages() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let app = package(root, "app", "");
    let src = app.join("src");
    let nested = package(&src, "nested", "");
    fs::write(nested.join("src/lib.tes"), "invalid").unwrap();
    fs::write(src.join("unused.tes"), "bad(x) ← missing(x)").unwrap();
    cli(root, &["check", "app/src/lib.tes", "--no-lean"]).unwrap();
    assert!(
        cli(root, &["check", "app", "--no-lean"])
            .unwrap_err()
            .contains("unused.tes")
    );
    fs::write(src.join("unused.tes"), "bad(x) ← x → sum → sort").unwrap();
    assert!(
        cli(root, &["check", "app", "--no-lean"])
            .unwrap_err()
            .contains("unused.tes")
    );
    fs::write(src.join("unused.tes"), "good ← sort").unwrap();
    cli(root, &["check", "app", "--no-lean"]).unwrap();
    cli(&src, &["check", "..", "--no-lean"]).unwrap();
    fs::create_dir(src.join("unused")).unwrap();
    fs::write(src.join("unused/mod.tes"), "good ← sort").unwrap();
    for path in ["app", "app/src/unused.tes", "app/src/unused/mod.tes"] {
        assert!(
            cli(root, &["check", path, "--no-lean"])
                .unwrap_err()
                .contains("ambiguous module")
        );
    }
}

#[test]
fn batch_reloads_transitive_sources_samples_and_comparisons() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let leaf = root.join("leaf.tes");
    let sample = root.join("sample");
    let reference = root.join("reference.tes");
    fs::write(&leaf, "pub apply(x) ← x → reverse").unwrap();
    fs::write(&reference, "f(x) ← x → reverse").unwrap();
    fs::write(&sample, "2 1").unwrap();
    fs::write(root.join("api.tes"), "pub use leaf (apply)").unwrap();
    fs::write(root.join("app.tes"), "use api (apply)\nmain(x) ← apply(x)").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args([
            "check",
            "--batch",
            "--input",
            "sample",
            "--against",
            "reference.tes",
            "--explain-reuse",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut request = || {
        writeln!(child.stdin.as_mut().unwrap(), "app.tes\nreference.tes").unwrap();
        let mut capture = String::new();
        let mut at_marker = false;
        loop {
            let mut line = String::new();
            assert_ne!(stdout.read_line(&mut line).unwrap(), 0, "{capture}");
            if line.trim() == "reference.tes" {
                at_marker = true;
            }
            if !at_marker {
                capture.push_str(&line);
            }
            if at_marker && line.starts_with("Status:") {
                break;
            }
        }
        capture
    };
    let id = |text: &str| {
        text.lines()
            .find(|l| l.starts_with("Resolved source:"))
            .unwrap()
            .to_owned()
    };
    let first = request();
    assert!(
        first.contains("[1, 2]") && first.contains("no difference"),
        "{first}"
    );
    assert_eq!(id(&first), id(&request()));
    fs::write(&leaf, "pub apply(x) ← x").unwrap();
    let changed = request();
    assert!(
        changed.contains("Status: failed") && changed.contains("[2, 1]"),
        "{changed}"
    );
    assert_ne!(id(&first), id(&changed));
    fs::write(&sample, "3 4").unwrap();
    fs::write(&reference, "f(x) ← x").unwrap();
    let refreshed = request();
    assert!(
        refreshed.contains("no difference") && refreshed.contains("[3, 4]"),
        "{refreshed}"
    );
    assert_eq!(id(&changed), id(&refreshed));
    fs::write(
        &leaf,
        "pub apply(x)\n  spec\n    requires nonempty x\n  ← x",
    )
    .unwrap();
    assert!(request().contains("Status: failed"));
    fs::remove_file(&leaf).unwrap();
    let missing = request();
    assert!(
        missing.contains("Status: failed") && !missing.contains("Resolved source:"),
        "{missing}"
    );
    let output = child.wait_with_output().unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success() && errors.contains("leaf"),
        "{errors}"
    );
}

#[test]
fn typed_imports_share_by_origin_and_validate_each_argument() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("ops.tes"),"pub rev(x: Vec Int width) → Vec Int width ← x → reverse\npub pair(x: Vec Int 2) → Int ← sum(x)\npub byteSum(x: Vec Int[0..255] width) → Int ← sum(x)\npub keep(x: Vec Int n) → Vec Int n ← x").unwrap();
    fs::write(root.join("api.tes"), "pub use ops (rev as flip)").unwrap();
    fs::write(root.join("input"), "4 9 1 5").unwrap();
    let main = root.join("main.tes");
    fs::write(&main,"use ops (rev, pair as pairSum)\nuse api (flip)\nmain(xs: Vec Int width) → ⟨a: Vec Int width ∥ b: Vec Int width ∥ c: Int⟩ ← ⟨a: rev(xs) ∥ b: flip(xs) ∥ c: xs → take(2) → rev → pairSum⟩").unwrap();
    fs::write(root.join("inline.tes"),"rev(x) ← x → reverse\npair(x) ← sum(x)\nreport(xs) ← ⟨a: rev(xs) ∥ b: rev(xs) ∥ c: xs → take(2) → rev → pair⟩").unwrap();
    for cmd in ["run", "plan", "inspect"] {
        let call = |path| {
            if cmd == "plan" {
                cli(root, &[cmd, path])
            } else {
                cli(root, &[cmd, path, "input"])
            }
        };
        assert_eq!(call("main.tes").unwrap(), call("inline.tes").unwrap());
    }
    for (import, helper, input, expected) in [
        ("pair as pairSum", "pairSum", "xs", "Vec Int 2"),
        ("byteSum", "byteSum", "xs", "Vec Int[0..255]"),
        ("keep", "keep", "sum xs", "Vec Int"),
    ] {
        fs::write(
            &main,
            format!("use ops ({import})\nmain(xs) ← {input} → {helper}"),
        )
        .unwrap();
        let err = cli(root, &["plan", "main.tes"]).unwrap_err();
        assert!(
            err.contains(expected) && err.contains("ops.tes") && err.contains("main.tes:line 2"),
            "{err}"
        );
    }
    fs::write(
        &main,
        "use ops (byteSum)\nmain(xs: Vec Int[0..255] count) → Int ← byteSum(xs)",
    )
    .unwrap();
    assert!(
        cli(root, &["run", "main.tes", "input"])
            .unwrap()
            .contains("19")
    );
    fs::write(root.join("input"), "300").unwrap();
    assert!(
        cli(root, &["run", "main.tes", "input"])
            .unwrap_err()
            .contains("Int[0..255]")
    );
}

#[test]
fn native_import_keeps_checked_failure_and_sharing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("ops.tes"),
        "pub total(x: Vec Int width) → F64 ← sum(x) ÷ length(x)",
    )
    .unwrap();
    fs::write(
        root.join("split.tes"),
        "use ops (total)\nmain(xs) ← ⟨a: total(xs) ∥ b: total(xs)⟩",
    )
    .unwrap();
    fs::write(
        root.join("inline.tes"),
        "report(xs) ←\n  t ← sum(xs) ÷ length(xs)\n  ⟨a: t ∥ b: t⟩",
    )
    .unwrap();
    assert_eq!(
        cli(root, &["plan", "inline.tes"]).unwrap(),
        cli(root, &["plan", "split.tes"]).unwrap()
    );
    let graph = |file: &str| {
        let linked = Project::load(root.join(file)).unwrap().link().unwrap();
        tessera::parse(&linked.source).unwrap()
    };
    let split = graph("split.tes");
    let inline = graph("inline.tes");
    split.compare(&inline, Some(&[i64::MAX, 1])).unwrap();
    let witness = |g: &tessera::Graph| {
        g.find_failure()
            .unwrap_err()
            .lines()
            .find(|l| l.contains('['))
            .unwrap()
            .to_owned()
    };
    assert_eq!(witness(&split), witness(&inline));
    for backend in builds::backends() {
        cli(
            root,
            &[
                "build",
                "--backend",
                backend,
                "split.tes",
                "--target",
                "cpu",
                "-o",
                backend,
            ],
        )
        .unwrap();
        for (values, ok) in [("4 2", true), ("", false)] {
            let path = root.join("input");
            fs::write(&path, values).unwrap();
            let output = std::process::Command::new(root.join(backend))
                .stdin(fs::File::open(&path).unwrap())
                .output()
                .unwrap();
            assert_eq!(output.status.success(), ok);
            for file in ["split.tes", "inline.tes"] {
                let run = cli(root, &["run", file, "input"]);
                assert_eq!(run.is_ok(), ok);
                if ok {
                    assert_eq!(run.unwrap().as_bytes(), output.stdout);
                }
            }
        }
    }
}

#[test]
fn vector_signatures_bind_local_dimensions_and_check_results() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let typed = SMALLEST
        .replace(
            "smallest(items)",
            "smallest(items) : Vec Int size → Vec Int 3",
        )
        .replace("length items ≥ 3", "size > 2");
    let file = root.join("helpers.tes");
    fs::write(&file, format!("{typed}?")).unwrap();
    cli(root, &["synth", "helpers.tes", "--write", "--no-lean"]).unwrap();
    fs::write(root.join("input"), "7 8 2 4").unwrap();
    fs::write(root.join("app.tes"),"use helpers (smallest)\nmain(values: Vec Int count) → Vec Int 3\n  spec\n    requires count ≥ 3\n  ← smallest(values)").unwrap();
    assert!(
        cli(root, &["run", "app.tes", "input"])
            .unwrap()
            .contains("[2, 4, 7]")
    );
    let bad = typed.replace("→ Vec Int 3", "→ Vec Int 4");
    fs::write(&file, format!("{bad}items → sort → take 3")).unwrap();
    assert!(
        cli(root, &["run", "app.tes", "input"])
            .unwrap_err()
            .contains("expected Vec Int 4")
    );
    fs::write(&file, format!("{bad}?")).unwrap();
    assert!(
        cli(root, &["synth", "helpers.tes", "--no-lean"])
            .unwrap_err()
            .contains("expected Vec Int 4")
    );
    fs::write(&file, format!("{}?", typed.replace("size", "items"))).unwrap();
    assert!(
        cli(root, &["spec", "helpers.tes"])
            .unwrap_err()
            .contains("collides")
    );
}

#[test]
fn imported_vector_contracts_and_conditional_holes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("input"), "4 2 7 1").unwrap();
    fs::write(root.join("short"), "1 2").unwrap();
    let helpers = root.join("helpers.tes");
    fs::write(&helpers, format!("{SMALLEST}items → sort → take 3")).unwrap();
    let app = "use helpers (smallest as first)\nmain(xs)\n  spec\n    requires length xs ≥ 3\n  ← first(xs)";
    fs::write(root.join("app.tes"), app).unwrap();
    cli(root, &["check", "app.tes", "--no-lean"]).unwrap();
    assert!(
        cli(root, &["run", "app.tes", "input"])
            .unwrap()
            .contains("[1, 2, 4]")
    );
    let err = cli(root, &["run", "app.tes", "short"]).unwrap_err();
    assert!(err.contains("length ≥ 3"), "{err}");
    fs::write(root.join("app.tes"), app.replace("≥ 3", "≥ 2")).unwrap();
    assert!(
        cli(root, &["run", "app.tes", "input"])
            .unwrap_err()
            .contains("cannot establish")
    );
    fs::write(&helpers, format!("{SMALLEST}?")).unwrap();
    let err = cli(root, &["check", "app.tes", "--no-lean"]).unwrap_err();
    assert!(
        err.contains("conditional on") && err.contains("smallest"),
        "{err}"
    );
}

#[test]
fn no_silent_execution_of_contracts_or_holes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("values"), "1 2").unwrap();
    let helpers = root.join("helpers.tes");
    fs::write(&helpers,"pub ok ← sum\npub hole(xs) ← ?\npub guarded(xs)\n  spec\n    requires length xs > 0\n  ← sum(xs)\npub fail(xs) ← xs → take(3)").unwrap();
    for (call, expected) in [
        ("ok", "⟨result: 3⟩"),
        ("hole", "no implementation"),
        ("guarded", "contracts"),
        ("fail", "helpers.tes:line 7"),
    ] {
        fs::write(
            root.join("app.tes"),
            format!("use helpers (*)\nmain(xs) ← {call} xs"),
        )
        .unwrap();
        let result = cli(root, &["run", "app.tes", "values"]);
        if call == "ok" {
            assert_eq!(result.unwrap().trim(), expected);
        } else {
            let err = result.unwrap_err();
            assert!(err.contains(expected), "{err}");
        }
    }
    let exports = cli(root, &["exports", "helpers.tes"]).unwrap();
    assert!(exports.contains("← ?") && exports.contains("requires length xs > 0"));
}

#[test]
fn completions_share_resolved_holes_across_aliases_and_graph_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let hole = include_str!("../examples/specs/tie_order.tes");
    let original = include_str!("../examples/specs/tie-gap.tes");
    let input = include_str!("../examples/specs/tie-gap.txt");
    let source = root.join("app.tes");
    fs::write(root.join("values"), input).unwrap();
    fs::write(root.join("tie_order.tes"), hole).unwrap();
    fs::write(root.join("fresh.tes"), hole).unwrap();
    fs::write(
        root.join("bridge.tes"),
        "pub use tie_order (tieOrder as order)\n",
    )
    .unwrap();
    let aliased = original
        .replace("\n\nmost", "\nuse bridge as forwarded\n\nmost")
        .replace("xs → tieOrder", "xs → forwarded.order");
    let inlined = "use tie_order (tieOrder)\nuse bridge as forwarded\nmain(xs) ←\n  \
                   first ← tieOrder(xs) → frequencies → keysByCount(desc) → take(3) → product\n  \
                   second ← xs → reverse → reverse → forwarded.order → frequencies → keysByCount(asc) → take(3) → product\n  \
                   first - second\n";
    let analyze = || -> serde_json::Value {
        let report = cli(
            root,
            &[
                "completions",
                "app.tes",
                "--only",
                "main",
                "--select",
                "result",
                "--input",
                "values",
            ],
        )
        .unwrap();
        serde_json::from_str(&report).unwrap()
    };
    for program in [
        original,
        &aliased,
        inlined,
        &tessera::format::format(inlined, Language::Today).unwrap(),
    ] {
        fs::write(&source, program).unwrap();
        let report = analyze();
        assert_eq!(report["status"], "determined", "{report}");
        assert_eq!(report["exhaustive"], true, "{report}");
        assert_eq!(report["successful_paths"], 24, "{report}");
        assert_eq!(report["min"]["value"], 0, "{report}");
        assert_eq!(report["max"]["value"], 0, "{report}");
        assert_eq!(report["max"]["choices"].as_array().unwrap().len(), 1);
    }
    // One declaration can return different results on different arguments.
    fs::write(&source, inlined.replace("reverse → reverse", "reverse")).unwrap();
    let report = analyze();
    assert_eq!(report["status"], "ambiguous", "{report}");
    assert_eq!(report["dependencies"].as_array().unwrap().len(), 1);
    assert_eq!(report["max"]["value"], 75, "{report}");
    assert_eq!(report["max"]["choices"].as_array().unwrap().len(), 2);

    let independent = inlined
        .replace("use bridge as forwarded", "use fresh as forwarded")
        .replace("forwarded.order", "forwarded.tieOrder");
    fs::write(&source, independent).unwrap();
    let report = analyze();
    assert_eq!(report["status"], "ambiguous", "{report}");
    assert_eq!(report["exhaustive"], true, "{report}");
    assert_eq!(report["successful_paths"], 576, "{report}");
    assert_eq!(report["max"]["value"], 75, "{report}");
    assert_eq!(report["max"]["choices"].as_array().unwrap().len(), 2);

    for args in [
        vec!["run", "app.tes", "values"],
        vec!["build", "--backend", "rust", "app.tes", "-o", "unresolved"],
    ] {
        assert!(cli(root, &args).unwrap_err().contains("no implementation"));
    }
    assert!(!root.join("unresolved").exists());
    fs::write(&source, inlined).unwrap();
    fs::write(
        root.join("tie_order.tes"),
        hole.replace("  ← ?", "    ensures nondecreasing result\n  ← ?"),
    )
    .unwrap();
    let report = analyze();
    assert_eq!(report["successful_paths"], 1, "{report}");
    cli(root, &["synth", "tie_order.tes", "--write", "--no-lean"]).unwrap();
    assert_eq!(
        cli(root, &["run", "app.tes", "values"]).unwrap().trim(),
        "⟨result: 0⟩"
    );
}

#[test]
fn completion_search_needs_a_witness_and_exhaustive_agreement() {
    use tessera::modules::CompletionStatus;
    let hole = include_str!("../examples/specs/tie_order.tes");
    let caller = "\nmain(xs) ← tieOrder(xs) → take(3) → length\n";
    let analyze = |source: String, input: &[i64]| {
        Project::from_stdin(source)
            .unwrap()
            .analyze_completions("main", "result", input)
            .unwrap()
    };
    let failure = analyze(format!("{hole}{caller}"), &[2, 3]);
    assert_eq!(failure.status, CompletionStatus::Inconclusive);
    assert_eq!(failure.successful_paths, 0);
    assert!(failure.checked_failure.unwrap().contains("take 3"));

    let inconsistent = hole.replace("  ← ?", "    ensures length result = 1\n  ← ?");
    let empty = analyze(format!("{inconsistent}{caller}"), &[2, 3]);
    assert_eq!(empty.status, CompletionStatus::Inconclusive);
    assert_eq!(empty.successful_paths, 0);
    assert!(empty.exhaustive);
    assert!(empty.min.is_none());

    let bounded = analyze(format!("{hole}{caller}"), &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(bounded.status, CompletionStatus::Inconclusive);
    assert!(bounded.successful_paths > 0);
    assert!(!bounded.exhaustive);
    assert!(bounded.search_limit.is_some());
}

#[test]
fn public_interface_tracks_aliases_and_keeps_private_holes_conditional() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let origin = root.join("origin.tes");
    let source = "## Arithmetic mean.\n\
        pub average(xs) ← sum(xs) ÷ length(xs)\n\
        ## An unfinished part of the public API.\n\
        pub pending(xs: Vec Int n) → Int\n  spec\n    requires n > 0\n  ← ?\n\
        secret(xs) ← ?\n\
        pub blocked(xs) ← secret(xs)\n\
        pub forwarded(xs) ← pending(xs)\n";
    fs::write(&origin, source).unwrap();
    fs::write(
        root.join("bridge.tes"),
        "pub use origin (average as mean, blocked, forwarded, pending)",
    )
    .unwrap();
    let api = root.join("api.tes");
    fs::write(
        &api,
        "pub use bridge (mean as calculate, blocked, forwarded, pending)\npub use bridge as stats",
    )
    .unwrap();
    let project = tessera::modules::Project::interface(&api).unwrap();
    let entry = &project.workspace.entry;
    let item = project
        .interface_item(entry, "calculate", false, false)
        .unwrap();
    let link = item.source.unwrap();
    assert!(link.matches(source));
    // The old declaration still has the same name and position.
    let changed = source.replace("sum(xs)", "product(xs)");
    fs::write(&origin, &changed).unwrap();
    assert!(!link.matches(&fs::read_to_string(&origin).unwrap()));
    fs::write(&origin, source).unwrap();

    let report = cli(root, &["exports", "api.tes", "--json"]).unwrap();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&report).unwrap();
    let row = |name| rows.iter().find(|r| r["name"] == name).unwrap();
    let chain: Vec<_> = row("calculate")["alias_chain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hop| hop["name"].as_str().unwrap())
        .collect();
    assert_eq!(chain, ["calculate", "mean", "average"]);
    assert_eq!(row("calculate")["inferred_signature"], "Vec Int n → F64");
    assert_eq!(
        row("calculate")["inferred_requirements"],
        serde_json::json!(["input length > 0"])
    );
    assert_eq!(row("calculate")["target_support"]["cpu"], "eligible");
    assert_eq!(row("pending")["evidence"]["status"], "missing");
    assert_eq!(row("pending")["target_support"]["cpu"], "blocked");
    assert_eq!(
        row("blocked")["evidence"],
        serde_json::json!({
            "status": "conditional", "dependencies": [], "hidden_dependencies": 1
        })
    );
    assert_eq!(
        row("forwarded")["evidence"]["dependencies"],
        serde_json::json!(["pending"])
    );
    assert!(!report.contains("secret"));
    let page = cli(root, &["reference", "api.tes"]).unwrap();
    assert!(!page.contains(root.to_str().unwrap()), "{page}");
    assert!(page.contains("Source: origin.tes:"), "{page}");
    for text in [
        "## `stats.mean`",
        "Arithmetic mean.",
        "requires n > 0",
        "implementation missing",
        "conditional on missing implementations",
        "Inferred runtime condition: input length > 0",
        "Checked failures:",
        "snapshot ",
    ] {
        assert!(page.contains(text), "{page}");
    }
    assert!(!page.contains("secret"), "{page}");
}

#[test]
fn public_interfaces_reject_private_structural_type_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for source in [
        "type Hidden ← ⟨field: Int⟩\npub id(x: Hidden) → Hidden ← x",
        "type Hidden ← ⟨field: Int⟩\npub type Exposed ← Hidden",
    ] {
        fs::write(root.join("api.tes"), source).unwrap();
        for args in [
            ["exports", "api.tes", "--expanded"],
            ["reference", "api.tes", "--expanded"],
        ] {
            let error = cli(root, &args).unwrap_err();
            assert!(
                error.contains("exposes private type path 'Hidden'"),
                "{error}"
            );
        }
    }
    fs::write(
        root.join("api.tes"),
        "type Hidden ← ⟨field: Int⟩\nid(x: Hidden) → Hidden ← x\npub total(xs) ← sum(xs)",
    )
    .unwrap();
    let exports = cli(root, &["exports", "api.tes", "--expanded"]).unwrap();
    assert!(
        !exports.contains("Hidden") && !exports.contains("field"),
        "{exports}"
    );
}

// rewrite:keep, this is about the text itself.
const STATS: &str = "use std.math (sqrt)\n\
pub use super.basic (mean as μ, variance)\n\
## Population standard deviation.\n\
pub stddev(xs) : Vec F64 n → F64\n  spec\n    requires n > 0\n    ensures result ≥ 0\n  ←\n    μ ← mean xs\n    mean ((xs - μ)²) → sqrt\n";

// rewrite:keep, this is about the text itself.
#[test]
fn source_locations_and_contract_ownership() {
    let input =
        STATS.replace('\n', "\r\n") + "# ordinary comment\r\nhelper ← sum\r\npub missing() ← ?\r\n";
    let module = parse("stats.tes", &input).unwrap();
    assert_eq!(module.file, Path::new("stats.tes"));
    let import = &module.imports[1];
    assert!(import.public);
    let Selection::Names(names) = &import.selection else {
        panic!()
    };
    let alias = names[0].alias.as_ref().unwrap();
    assert_eq!(
        &input.lines().nth(alias.line).unwrap()[alias.start..alias.end],
        "μ"
    );
    assert_eq!(alias.end - alias.start, 2);
    assert_eq!(names[1].name.text, "variance");
    let [stddev, helper, missing] = module.definitions.as_slice() else {
        panic!()
    };
    assert_eq!(stddev.docs[0].line, 2);
    assert_eq!(stddev.name.text, "stddev");
    assert_eq!(stddev.parameters.as_ref().unwrap()[0].text, "xs");
    assert_eq!(stddev.signature[0].text, ": Vec F64 n → F64");
    assert_eq!(stddev.clauses[1].text, "ensures result ≥ 0");
    assert_eq!(stddev.body[0].text, "μ ← mean xs");
    assert!(helper.clauses.is_empty() && helper.docs.is_empty() && !helper.public);
    assert!(helper.parameters.is_none());
    assert_eq!(missing.parameters.as_deref(), Some([].as_slice()));
    assert!(missing.is_hole());
}

// rewrite:keep, this is about the text itself.
#[test]
fn format_module_layout() {
    let format = tessera::format::format;
    assert_eq!(format(STATS, Language::Today).unwrap(), STATS);
    let source = "use stats(*)\npub f(a,b)\n    : Matrix F32 m k\n    × Matrix F32 k n\n    → Matrix F32 m n\n    spec\n        requires  k > 0\n        # permitted syntax, predicate support checked later\n        ensures custom(result)\n    ←\n        y←a@b\n        y\npub g(x):Int→Int←?\n";
    let formatted = format(source, Language::Today).unwrap();
    assert_eq!(format(&formatted, Language::Today).unwrap(), formatted);
    assert!(formatted.starts_with("use stats (*)\npub f(a, b)\n  : Matrix"));
    assert!(formatted.ends_with("  ←\n    y ← a @ b\n    y\npub g(x) : Int → Int ← ?\n"));
    let module = parse("m.tes", &formatted).unwrap();
    assert_eq!(module.definitions[0].signature.len(), 3);
    assert!(matches!(module.imports[0].selection, Selection::All));
}

#[test]
fn reject_bad_interfaces_at_source() {
    for input in [
        "pub pub f ← x",
        "pub f(x,x) ← x",
        "use x ()",
        "use a..b",
        "use a (*, x)",
        "use x as",
        "use x (a as b) extra",
        "spec\n  requires x",
        "f(x)\n  spec\n  requires x\n  ← x",
        "f(x)\n  spec\n    requires x\n     ensures x\n  ← x",
        "f(x)\n  spec\n    ensures x\n ← x",
        "f(x)\n  ←\n  x",
        "f ← ?\n  extra",
        "f(x)\n  ←",
        "## orphan\n\nf ← x",
        "pub f(x)\n\tspec",
    ] {
        let err = parse("bad.tes", input).unwrap_err();
        assert!(err.starts_with("bad.tes:"), "{err}");
    }
}

fn package(root: &Path, name: &str, deps: &str) -> PathBuf {
    let path = root.join(name);
    fs::create_dir_all(path.join("src")).unwrap();
    fs::write(
        path.join("tessera.toml"),
        format!("[package]\nname='{name}'\nversion='0.1.0'\n[dependencies]\n{deps}\n"),
    )
    .unwrap();
    fs::write(path.join("src/lib.tes"), "pub id(x) ← x\n").unwrap();
    path
}

#[test]
fn nominal_variants_check_constructor_arguments_and_helper_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("input"), "42").unwrap();
    let write = |result, body| {
        fs::write(
            root.join("main.tes"),
            format!("type UserId ← UserId(Int)\nkeep(x: UserId) → UserId ← x\nmain(x: Int) → {result} ← {body}\n"),
        ).unwrap();
    };
    write("UserId", "x → UserId → keep");
    assert_eq!(
        cli(root, &["run", "main.tes", "input"]).unwrap().trim(),
        "⟨result: UserId(42)⟩"
    );
    assert!(
        cli(root, &["type", "main.tes"])
            .unwrap()
            .contains("UserId@")
    );
    assert!(cli(root, &["check", "main.tes", "--no-lean"]).is_ok());
    for (result, body, message) in [
        ("UserId", "keep(x)", "got Int"),
        ("UserId", "UserId(\"42\")", "expected Int, got String"),
        ("Int", "UserId(x)", "expected result: Int"),
        ("Bool", "UserId(x) = x", "same kind"),
        ("Int", "UserId(x).0", "no product field"),
    ] {
        write(result, body);
        let error = cli(root, &["type", "main.tes"]).unwrap_err();
        assert!(error.contains(message), "{error}");
    }
    write("Bool", "UserId(x) = UserId(42)");
    assert_eq!(
        cli(root, &["run", "main.tes", "input"]).unwrap().trim(),
        "⟨result: true⟩"
    );
}

#[test]
fn guarded_json_variants_execute_and_unguarded_cycles_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("empty"), "").unwrap();
    let write = |source| fs::write(root.join("tree.tes"), source).unwrap();
    write(
        "type Children ← Seq Json\n\
           type Json ← Null | Number(Int) | ArrayNode(Children)\n\
           main() → Json ← ArrayNode([Null(), Number(7), ArrayNode([])])",
    );
    assert_eq!(
        cli(root, &["run", "tree.tes", "empty"]).unwrap().trim(),
        "⟨result: ArrayNode([Null(), Number(7), ArrayNode([])])⟩"
    );
    for (source, message) in [
        ("type A ← B\ntype B ← A", "unguarded type alias cycle"),
        ("type A ← Seq A", "unguarded type alias cycle"),
        (
            "type Loop ← Again(Loop) | Twice(Loop, Int)",
            "every value of type 'Loop' would contain another one",
        ),
        (
            "type A ← B\ntype B ← Back(⟨child: A⟩)",
            "every value of type 'B' would contain another one",
        ),
        (
            "type A ← A(Missing)",
            "tree.tes:1:14: unknown name 'Missing'",
        ),
    ] {
        write(source);
        let error = cli(root, &["type", "tree.tes"]).unwrap_err();
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn opaque_exports_hide_constructors_and_reject_private_type_leaks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write_api = |source: &str| fs::write(root.join("ids.tes"), source).unwrap();
    let api = "type PrivateInt ← Int\n\
               pub opaque type UserId ← UserId(PrivateInt) | Reserved(PrivateInt)\n\
               pub make(x: Int) → UserId ← UserId(x)\n\
               pub same(x: UserId, y: UserId) → Bool ← x = y";
    let formatted = tessera::format::format(api, Language::Today).unwrap();
    assert_eq!(
        tessera::format::format(&formatted, Language::Today).unwrap(),
        formatted
    );
    write_api(api);
    fs::write(root.join("input"), "42").unwrap();
    let exports = cli(root, &["exports", "ids.tes", "--expanded", "--json"]).unwrap();
    let items: serde_json::Value = serde_json::from_str(&exports).unwrap();
    assert!(items.as_array().unwrap().iter().any(|item| {
        item["name"] == "UserId"
            && item["kind"] == "variant"
            && item["opaque"] == true
            && item.get("cases").is_none()
    }));
    assert!(
        !exports.contains("PrivateInt") && !exports.contains("Reserved"),
        "{exports}"
    );
    let main = |result: &str, body: &str| {
        fs::write(
            root.join("main.tes"),
            format!("use ids as api\nmain(x: Int) → {result} ← {body}"),
        )
        .unwrap();
    };
    main("api.UserId", "api.make(x)");
    assert_eq!(
        cli(root, &["run", "main.tes", "input"]).unwrap().trim(),
        "⟨result: <opaque UserId>⟩"
    );
    assert!(
        cli(root, &["inspect", "main.tes", "input"])
            .unwrap_err()
            .contains("opaque")
    );
    main("Bool", "api.same(api.make(x), api.make(x))");
    assert_eq!(
        cli(root, &["run", "main.tes", "input"]).unwrap().trim(),
        "⟨result: true⟩"
    );
    for constructor in ["api.UserId", "api.Reserved"] {
        main("api.UserId", format!("{constructor}(x)").as_str());
        let err = cli(root, &["type", "main.tes"]).unwrap_err();
        assert!(err.contains("private"), "{err}");
    }
    for (declaration, message) in [
        (
            "pub leak(x: Int) → ⟨id: PrivateInt⟩ ← ⟨id: x⟩",
            "exposes private type",
        ),
        (
            "pub type Leak ← Export(Seq PrivateInt)",
            "exposes private type",
        ),
        (
            "type Hidden ← Hidden(Int)\npub leak(x) ← ⟨id: Hidden(x)⟩",
            "requires an explicit signature",
        ),
    ] {
        write_api(format!("{api}\n{declaration}").as_str());
        let err = cli(root, &["exports", "ids.tes"]).unwrap_err();
        assert!(err.contains(message), "{err}");
    }
}

#[test]
fn variant_identity_is_package_instance_and_definition_not_import_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (checkout, version) in [("old", "1.0.0"), ("new", "2.0.0")] {
        let path = package(root, checkout, "");
        fs::write(
            path.join("tessera.toml"),
            format!("[package]\nname='identifiers'\nversion='{version}'\n"),
        )
        .unwrap();
        fs::write(
            path.join("src/lib.tes"),
            "pub type UserId ← UserId(Int)\npub type Other ← Other(Int)\npub keep(x: UserId) → UserId ← x",
        ).unwrap();
    }
    let app = package(
        root,
        "app",
        "old = { path='../old' }\nnew = { path='../new' }",
    );
    fs::write(app.join("src/bridge.tes"), "pub use old (UserId as Alias)").unwrap();
    fs::write(app.join("input"), "42").unwrap();
    let main = |body| {
        fs::write(
            app.join("src/main.tes"),
            format!(
                "use old as a\nuse new as b\nuse bridge (Alias)\nmain(x: Int) → a.UserId ← {body}"
            ),
        )
        .unwrap();
    };
    main("a.keep(Alias(x))");
    assert_eq!(
        cli(&app, &["run", ".", "input"]).unwrap().trim(),
        "⟨result: UserId(42)⟩"
    );
    for (body, other) in [("b.UserId(x)", "new"), ("a.Other(x)", "Other")] {
        main(body);
        let err = cli(&app, &["type", "."]).unwrap_err();
        assert!(err.contains("UserId@") && err.contains(other), "{err}");
    }
}

#[test]
fn relative_diamond_survives_relocation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("first");
    package(&root, "shared", "");
    package(&root, "left", "s = { path='../shared' }");
    package(&root, "right", "other = { path='../shared/.' }");
    package(
        &root,
        "app",
        "r = { path='../right' }\nl = { path='../left' }",
    );
    for base in [&root, &dir.path().join("second")] {
        if base != &root {
            fs::rename(&root, base).unwrap();
        }
        let w = Workspace::discover(base.join("app/src")).unwrap();
        assert_eq!(w.packages.len(), 4);
        let deps = &w.packages[&w.root].dependencies;
        assert_eq!(
            w.packages[&deps["l"]].dependencies["s"],
            w.packages[&deps["r"]].dependencies["other"]
        );
        for path in [base.join("app/tessera.toml"), base.join("app/src/lib.tes")] {
            let other = Workspace::discover(path).unwrap();
            assert_eq!(
                serde_json::to_value(&other).unwrap(),
                serde_json::to_value(&w).unwrap()
            );
        }
    }
}

#[test]
fn bad_packages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = package(root, "a", "b={path='../b'}");
    let err = || Workspace::discover(&a).unwrap_err();
    assert!(err().contains("dependency b"));
    let b = package(root, "b", "a={path='../a'}");
    assert!(err().contains("dependency cycle"));
    package(root, "b", "");
    fs::remove_file(b.join("src/lib.tes")).unwrap();
    assert!(err().contains("no src/lib.tes"));
    for (deps, message) in [
        ("std={path='../b'}", "invalid dependency alias"),
        ("b={git='https://example.invalid/b'}", "no fetch attempted"),
        ("b={path='.',rev='HEAD'}", "invalid dependency"),
        ("b={path='.'}\nb={path='.'}", "duplicate"),
    ] {
        package(root, "a", deps);
        assert!(err().contains(message), "{}", err());
    }
    for meta in ["version = 'bad'", "edition = '2'", "unexpected = true"] {
        fs::write(
            a.join("tessera.toml"),
            format!("[package]\nname='a'\n{meta}"),
        )
        .unwrap();
        assert!(err().contains("tessera.toml"));
    }
}

#[cfg(unix)]
#[test]
fn canonical_aliases_and_escaping_sources() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let b = package(dir.path(), "b", "");
    symlink(&b, dir.path().join("alias")).unwrap();
    let a = package(dir.path(), "a", "b={path='../b'}\nother={path='../alias'}");
    let w = Workspace::discover(&a).unwrap();
    assert_eq!(w.packages.len(), 2);
    symlink(b.join("src/lib.tes"), a.join("src/main.tes")).unwrap();
    assert!(
        Workspace::discover(a)
            .unwrap_err()
            .contains("escapes package")
    );
}

#[test]
fn separate_signature_line_is_rejected_with_the_corrected_definition() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("old.tes");
    std::fs::write(&file, "# sum\nf : Vec Int n → Int\n\nf(xs) ← sum xs\n").unwrap();
    for command in ["run", "check", "plan"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(command)
            .arg(&file)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!out.status.success(), "{command}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains(
                "old.tes:2:1: write the signature on the definition: `f(xs) : Vec Int n → Int ← …`"
            ),
            "{command}: {error}"
        );
    }
}

/// Exit status and combined output of `tessera check --no-lean` on `file`.
fn check_file(file: &std::path::Path) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--no-lean"])
        .arg(file)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    (out.status.success(), text)
}

#[test]
fn helpers_without_parameter_types_are_checked_where_they_are_called() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("util.tes"),
        "pub twice(f, x) ← f(f(x))\n\npub add(a, b) ← a + b\n",
    )
    .unwrap();
    let file = dir.path().join("main.tes");
    for source in [
        "use util (twice, add)\n\nmain(x: Int) → Int ← twice(n ↦ add(n, 2), x)\n",
        "use util\n\nmain(x: Int, k: Int) → Int ← util.twice(n ↦ util.add(n, k), x)\n",
        "twice(f, x) ← f(f(x))\n\nadd(a, b) ← twice(n ↦ n + b, a)\n\nmain(x: Int) → Int ← twice(y ↦ add(y, 1), x)\n",
        "twice(f, x) ← f(f(x))\n\nadd(r) ← r.a + 1\n\nmain(x: Int) → Int ← twice(n ↦ add(⟨a: n⟩), x)\n",
    ] {
        std::fs::write(&file, source).unwrap();
        let (ok, text) = check_file(&file);
        assert!(ok, "{source}{text}");
        for name in ["twice", "add"] {
            assert!(
                text.contains(&format!("{name}: checked at call sites")),
                "{source}{text}"
            );
        }
        assert!(!text.contains("warning:"), "{source}{text}");
    }
}

#[test]
fn helpers_no_checked_code_applies_are_reported_as_unchecked() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    // `bad` is ill-typed, and naming it does not check it.
    for source in [
        "bad(a, b) ← a + b + \"x\"\n\nmain(x: Int) → Int ← x + 1\n",
        "bad(a, b) ← a + b + \"x\"\n\nignore(f, x) ← x\n\nmain(x: Int) → Int ← ignore(bad, x)\n",
    ] {
        std::fs::write(&file, source).unwrap();
        let (ok, text) = check_file(&file);
        assert!(ok, "{source}{text}");
        assert!(
            text.contains("main.tes:1: warning: bad was not checked"),
            "{source}{text}"
        );
        assert!(!text.contains("bad: checked"), "{source}{text}");
    }
}

#[test]
fn errors_inside_a_helper_name_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    for (argument, error) in [
        ("x", "line 1: f is not a function"),
        ("n ↦ \"a\"", "line 1: add needs numbers, got String and Int"),
        ("(a, b) ↦ a + b", "line 1: expected data, got a function"),
    ] {
        let source = format!("next(f, x) ← f(x) + 1\n\nmain(x: Int) → Int ← next({argument}, x)\n");
        std::fs::write(&file, &source).unwrap();
        let (ok, text) = check_file(&file);
        assert!(!ok, "{text}");
        assert!(text.contains(error), "{text}");
        assert!(text.contains("called from"), "{text}");
        assert!(text.contains("main.tes:line 3"), "{text}");
    }
}

#[test]
fn failing_callback_reports_its_own_source_line() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(
        &file,
        "twice(f, x) ← f(f(x))\n\nmain(x: Int) → Int ←\n  twice(n ↦\n    quotient(6, n), x)\n",
    )
    .unwrap();
    let (ok, text) = check_file(&file);
    assert!(ok, "{text}");
    let project = Project::load(&file).unwrap();
    let linked = project.link().unwrap();
    let program = linked.composite_program().unwrap();
    let failure = linked.execution_failure(program.run_with_failure(&[0], false).unwrap_err());
    assert_eq!(failure.message, "division by zero");
    assert_eq!(failure.declaration.unwrap().line, 5);
    assert_eq!(failure.call.unwrap().line, 1);
}

#[test]
fn unsupported_spec_signatures_say_what_is_supported() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(
        &file,
        "same(n: Int) → Int\n  spec\n    ensures result = n\n  ← ?\n",
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["synth", "--no-lean"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("same: synth and spec work only for functions from a list of integers for now, such as `Vec Int n → Int`, not `Int → Int`"),
        "{error}"
    );
}
