use std::{
    fs,
    path::{Path, PathBuf},
};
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
    assert_eq!(exports.as_array().unwrap().len(), 2);
    assert_eq!(exports[0]["name"], "mean");
    assert!(
        exports[0]["origin"]["module"]
            .as_str()
            .unwrap()
            .ends_with("basic.tes")
    );
    assert!(!report.contains("center"));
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
    fs::write(&file, "use a (f)\nmain(x) ←\n  f ← f x\n  f").unwrap();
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
    fs::write(&file, "use a (f)\nmain(x) ← f x").unwrap();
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
fn qualified_names_and_diamond_reexports_preserve_scope() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lib = package(root, "libpkg", "");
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
    fs::write(&file,"use dep (*)\nuse dep.api as s\nmain(x) ←\n  total ← s.total x\n  ⟨count: count x ∥ size: size x ∥ total: total⟩").unwrap();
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
    fs::write(&file, "use dep.base (total)\nmain(x) ← total x").unwrap();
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
fn no_silent_execution_of_contracts_or_holes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("values"), "1 2").unwrap();
    let helpers = root.join("helpers.tes");
    fs::write(&helpers,"pub ok ← sum\npub hole(xs) ← ?\npub guarded(xs)\n  spec\n    requires length xs > 0\n  ← sum xs\npub fail(xs) ← xs → take 3").unwrap();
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

const STATS: &str = "use std.math (sqrt)\n\
pub use super.basic (mean as μ, variance)\n\
## Population standard deviation.\n\
pub stddev(xs) : Vec Real n → Real\n  spec\n    requires n > 0\n    ensures result ≥ 0\n  ←\n    μ ← mean xs\n    mean ((xs - μ)²) → sqrt\n";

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
    assert_eq!(stddev.signature[0].text, ": Vec Real n → Real");
    assert_eq!(stddev.clauses[1].text, "ensures result ≥ 0");
    assert_eq!(stddev.body[0].text, "μ ← mean xs");
    assert!(helper.clauses.is_empty() && helper.docs.is_empty() && !helper.public);
    assert!(helper.parameters.is_none());
    assert_eq!(missing.parameters.as_deref(), Some([].as_slice()));
    assert!(missing.is_hole());
}

#[test]
fn format_module_layout() {
    let format = tessera::format::format;
    assert_eq!(format(STATS).unwrap(), STATS);
    let source = "use stats(*)\npub f(a,b)\n    : Matrix F32 m k\n    × Matrix F32 k n\n    → Matrix F32 m n\n    spec\n        requires  k > 0\n        # permitted syntax, predicate support checked later\n        ensures custom(result)\n    ←\n        y←a@b\n        y\npub g(x):Int→Int←?\n";
    let formatted = format(source).unwrap();
    assert_eq!(format(&formatted).unwrap(), formatted);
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
