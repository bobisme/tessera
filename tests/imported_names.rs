//! A name that an import writes out comes before a built-in one (bn-2sppr).
use std::{fs, path::Path, process::Command};

fn tessera(root: &Path, args: &[&str]) -> (bool, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    let out = command.current_dir(root).args(args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (out.status.success(), text(out.stdout), text(out.stderr))
}

/// A package `app` with this program, and a package `own` with functions that have
/// the names of built-in ones and other results.
fn project(root: &Path, main: &str) {
    for (name, dependencies) in [
        ("app", "[dependencies]\nown={path='../own'}\n"),
        ("own", ""),
    ] {
        fs::create_dir_all(root.join(name).join("src")).unwrap();
        let manifest = format!("[package]\nname='{name}'\nversion='1.0.0'\n{dependencies}");
        fs::write(root.join(name).join("tessera.toml"), manifest).unwrap();
    }
    let own = "pub sum(xs: Seq Int) → Int ← 100 + length(xs)\n\
               pub append(a: Seq Int, b: Seq Int) → Seq Int ← [7]\n\
               pub other(n: Int) → Int ← n\n\
               pub type Path ← ⟨steps: Int⟩\n";
    fs::write(root.join("own/src/lib.tes"), own).unwrap();
    fs::write(root.join("app/src/main.tes"), main).unwrap();
    fs::write(root.join("in"), "[[5, 6, 7]]").unwrap();
}

#[test]
fn what_an_import_writes_out_comes_first() {
    let dir = tempfile::tempdir().unwrap();
    for (import, body, expected) in [
        ("", "sum(xs)", "18"),
        ("use own (sum)", "sum(xs)", "103"),
        ("use own (sum)", "xs → sum", "103"),
        ("use own (sum)", "sum(map(sum, [xs, xs]))", "102"),
        ("use own (other as sum)", "sum(4)", "4"),
        ("use std.array (length as sum)", "sum(xs)", "3"),
        // The same function, only written out.
        ("use std.array (sum)", "sum(xs)", "18"),
        // Other names stay built in, and so does what the compiler writes itself.
        ("use own (sum)", "length(xs)", "3"),
        ("use own (append)", "length([..xs, 1])", "4"),
        ("use own (append)", "length(append(xs, xs))", "1"),
        ("use own as own", "own.sum(xs) + sum(xs)", "121"),
        // A parameter comes before both.
        ("use own (sum)", "((sum) ↦ sum + 1)(1)", "2"),
        // A type.
        ("use own (Path)", "steps(⟨steps: 9⟩)", "9"),
    ] {
        let helper = if body.starts_with("steps") {
            "steps(p: Path) → Int ← p.steps\n"
        } else {
            ""
        };
        let main = format!("{import}\n{helper}main(xs: Seq Int) → Int ← {body}\n");
        project(dir.path(), &main);
        let (ok, out, err) = tessera(dir.path(), &["run", "app", "in"]);
        assert!(
            ok && out.trim() == format!("⟨result: {expected}⟩"),
            "{main}{out}{err}"
        );
    }
}

/// A package may add a function at any time. With `(*)` it must not take the place
/// of a built-in one in a program that never wrote its name.
#[test]
fn a_star_never_hides_a_built_in_name() {
    let dir = tempfile::tempdir().unwrap();
    project(
        dir.path(),
        "use own (*)\nmain(xs: Seq Int) → Int ← sum(xs)\n",
    );
    let (ok, _, err) = tessera(dir.path(), &["run", "app", "in"]);
    let hint = "import the names that you use, as in '(sum)', and this one comes before";
    assert!(!ok && err.contains("import 'sum'"), "{err}");
    assert!(err.contains(hint), "{err}");
}

#[test]
fn only_commands_that_look_at_names_warn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let import = "import 'sum' shadows an edition 1 prelude name";
    let own = "declaration 'length' shadows an edition 1 prelude name";
    project(
        root,
        "use own (sum)\nlength(n: Int) → Int ← n\nmain(xs: Seq Int) → Int ← length(sum(xs))\n",
    );
    fs::write(
        root.join("alone.tes"),
        "length(n: Int) → Int ← n\nmain(xs: Seq Int) → Int ← length(sum(xs))\n",
    )
    .unwrap();
    for (args, imported) in [
        (&["check", "app", "--no-lean"][..], true),
        (&["effects", "app/src/main.tes"], true),
        (&["check", "alone.tes", "--no-lean"], false),
    ] {
        let (ok, out, err) = tessera(root, args);
        assert!(ok && err.contains(own), "{args:?}: {out}{err}");
        assert_eq!(err.contains(import), imported, "{args:?}: {err}");
    }
    // The library has such imports too, which nobody else can change.
    fs::write(
        root.join("library.tes"),
        "use std.array as arr\nmain(xs: Seq Int) → Int ← arr.sum(xs)\n",
    )
    .unwrap();
    let (ok, out, err) = tessera(root, &["check", "library.tes", "--no-lean"]);
    assert!(ok && !err.contains("shadows"), "{out}{err}");
    for args in [
        &["run", "app", "in"][..],
        &["run", "alone.tes", "in"],
        &["test", "app"],
    ] {
        let (_, out, err) = tessera(root, args);
        assert!(
            !format!("{out}{err}").contains("shadows"),
            "{args:?}: {err}"
        );
    }
}
