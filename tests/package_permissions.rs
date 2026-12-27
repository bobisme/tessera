//! What a package may do outside of the program that uses it (bn-x8x8z). An
//! effect belongs to the package in whose code the name of the operation stands,
//! after resolution, however the function travels from there.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Packages {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Packages {
    /// Each package with its dependencies, its source and what it allows.
    fn new(packages: &[(&str, &[&str], &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (name, uses, source) in packages {
            let folder = root.join(name);
            fs::create_dir_all(folder.join("src")).unwrap();
            let mut manifest = format!("[package]\nname = \"{name}\"\nversion = \"1.2.0\"\n");
            if !uses.is_empty() {
                manifest += "\n[dependencies]\n";
            }
            for other in *uses {
                manifest += &format!("{other} = {{ path = \"../{other}\" }}\n");
            }
            fs::write(folder.join("tessera.toml"), manifest).unwrap();
            let file = if *name == "app" { "main" } else { "lib" };
            fs::write(folder.join(format!("src/{file}.tes")), source).unwrap();
        }
        Self { _dir: dir, root }
    }

    fn allow(&self, package: &str, text: &str) {
        fs::write(
            self.root.join(package).join("tessera.permissions.toml"),
            text,
        )
        .unwrap();
    }

    fn tessera(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(&self.root)
            .args(args)
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        let said = text(out.stdout) + &text(out.stderr);
        (
            out.status.success(),
            said.replace(&format!("{}/", self.root.display()), ""),
        )
    }
}

const SLUG: &str = "\
use std.io as io
use std.io (printOrFail as put)
pub use std.io (printOrFail as handed)
use self.inner (deep)
pub use self.inner (deeper as again)

pub show(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")
pub renamed(n: Int) → Unit ← put(f\"pkg {n}\")
pub throughPrivate(n: Int) → Unit ← hidden(n)
hidden(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")
pub throughFile(n: Int) → Unit ← deep(n)
pub out ← io.printOrFail
pub toolOf(f) ← ⟨run: f ∥ name: \"t\"⟩
pub tool(n) ← toolOf(show)
pub choice(n) ← ⟨keep: yes ∥ name: \"t\"⟩
pub maker(n) ← x ↦ io.printOrFail(f\"pkg {n} {x}\")
pub chosen(n) ← show
pub yes(n: Int) → Bool ←
  io.printOrFail(\"pkg yes\")
  n > 0
pub ticks() ← unfoldStream(step, 0)
step(n: Int) → Result (Option (Int, Int)) Int ←
  io.printOrFail(\"pkg step\")
  if n > 1 then Ok(None) else if n > 9 then Err(1) else Ok(Some((n, n + 1)))
pub each(f: (Int → Unit), xs: Seq Int) → Seq Unit ← map(f, xs)
pub quiet(n: Int) → Int ← length([..[n], 1]) + sum(0..<n)
";

const INNER: &str = "\
use std.io as io
pub deep(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")
pub deeper(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")
";

fn app(body: &str, ty: &str) -> String {
    format!(
        "use slug as slug\nuse slug (show as renamedShow)\nuse std.io as io\n\
         mine(n: Int) → Unit ← io.printOrFail(f\"app {{n}}\")\n\
         main() → {ty} ← {body}\n"
    )
}

fn with_slug(body: &str, ty: &str) -> Packages {
    let packages = Packages::new(&[("app", &["slug"], &app(body, ty)), ("slug", &[], SLUG)]);
    fs::write(packages.root.join("slug/src/inner.tes"), INNER).unwrap();
    packages
}

/// Every way in which a function of the package gets to run.
#[rustfmt::skip]
const OF_THE_PACKAGE: &[(&str, &str, &str)] = &[
    ("called", "slug.show(1)", "Unit"),
    ("called under another name", "renamedShow(1)", "Unit"),
    ("named in the package under another name", "slug.renamed(1)", "Unit"),
    ("through a private function", "slug.throughPrivate(1)", "Unit"),
    ("through another file of the package", "slug.throughFile(1)", "Unit"),
    ("passed on from another file of the package", "slug.again(1)", "Unit"),
    ("the library's function, passed on by the package", "slug.handed(\"pkg\")", "Unit"),
    ("a constant that is the library's function", "slug.out(\"pkg\")", "Unit"),
    ("as a value", "map(slug.show, [1])", "Seq Unit"),
    ("in a lambda", "map(n ↦ slug.show(n), [1])", "Seq Unit"),
    ("in a pipeline", "[1] → map(slug.show)", "Seq Unit"),
    ("returned by a function", "slug.chosen(1)(1)", "Unit"),
    ("in a record", "slug.tool(1).run(1)", "Unit"),
    ("in a record, then map", "map(slug.tool(1).run, [1])", "Seq Unit"),
    ("in a record, then filter", "filter(slug.choice(1).keep, [1])", "Seq Int"),
    ("in a record that the app makes", "map(slug.toolOf(slug.show).run, [1])", "Seq Unit"),
    ("in a closure", "slug.maker(1)(2)", "Unit"),
    ("in a stream", "takeUpTo(5, slug.ticks())", "Result (Seq Int) Int"),
    ("to the package and back", "slug.each(slug.show, [1])", "Seq Unit"),
];

#[test]
fn an_effect_named_by_a_package_needs_a_permission() {
    let mut wrong = vec![];
    for (way, body, ty) in OF_THE_PACKAGE {
        let packages = with_slug(body, ty);
        for args in [
            &["run", "app", "--stdout"][..],
            &["check", "app", "--no-lean"],
        ] {
            let (done, said) = packages.tessera(args);
            if done || !said.contains("slug 1.2.0 wants to print.") || said.contains("pkg ") {
                wrong.push(format!("{way}, {}: not refused: {said}", args[0]));
            }
        }
        packages.allow("app", "[slug]\nuses = [\"stdout\"]\n");
        let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
        if !done || !said.starts_with("pkg") {
            wrong.push(format!("{way}: does not run with the permission: {said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The app's own function stays the app's, wherever the package has it.
#[test]
fn a_function_of_the_app_needs_no_permission_for_the_package() {
    let mut wrong = vec![];
    for (way, body, ty) in [
        ("handed over", "slug.each(mine, [1])", "Seq Unit"),
        (
            "a lambda",
            "slug.each(n ↦ io.printOrFail(f\"app {n}\"), [1])",
            "Seq Unit",
        ),
        (
            "in a record of the package",
            "slug.toolOf(mine).run(1)",
            "Unit",
        ),
        (
            "in a record, then map",
            "map(slug.toolOf(mine).run, [1])",
            "Seq Unit",
        ),
        ("beside the package", "mine(slug.quiet(1))", "Unit"),
    ] {
        let packages = with_slug(body, ty);
        let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
        if !done || !said.starts_with("app") {
            wrong.push(format!("{way}: {said}"));
        }
        // It may refuse helpers without types, but not for a permission.
        let (_, said) = packages.tessera(&["check", "app", "--no-lean"]);
        if said.contains("wants to") {
            wrong.push(format!("{way}, check: {said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_effect_of_the_app_does_not_hide_one_of_the_package() {
    let body = "\n  mine(1)\n  slug.show(2)";
    let packages = with_slug(body, "Unit");
    let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
    assert!(!done && !said.contains("app 1"), "{said}");
    assert!(said.contains("slug 1.2.0 wants to print."), "{said}");
}

#[test]
fn the_refusal_names_the_way_to_the_operation_and_who_decides() {
    let packages = with_slug("slug.throughPrivate(1)", "Unit");
    let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
    assert!(!done);
    assert_eq!(
        said.trim_end(),
        "app/src/main.tes:5:21: slug 1.2.0 wants to print.\n  \
         main uses slug.throughPrivate\n    at app/src/main.tes:5:21\n  \
         slug.throughPrivate uses hidden\n    at slug/src/lib.tes:9:41\n  \
         slug.hidden uses io.printOrFail\n    at slug/src/lib.tes:10:29\n  \
         Whether to allow this is up to the owner of the project. \
         Ask before you change tessera.permissions.toml."
    );
    // The file is never shown filled in, and nothing changes it.
    assert!(
        !said.contains("uses = ") && !packages.root.join("app/tessera.permissions.toml").exists()
    );
}

/// Names in clauses, constants, rows and tests count as well.
#[test]
fn names_outside_of_bodies_count() {
    let slug = "use std.io as io\npub loud(n: Int) → Bool ←\n  io.printOrFail(\"pkg\")\n  n > 0\n\
                pub limit ← 3\n";
    let main = "use slug as slug\n";
    for (way, source, args) in [
        (
            "a test",
            "main(n: Int) → Int ← n\ntest \"t\"\n  assert slug.loud(1)\n",
            &["test", "app"][..],
        ),
        (
            "a row",
            "main(n: Int) → Int ← n\ntest slug.loud\n  \"one\": 1 ⇒ true\n",
            &["test", "app"],
        ),
        (
            "a function that main does not reach, in check",
            "other(n: Int) → Bool ← slug.loud(n)\nmain(n: Int) → Int ← n\n",
            &["check", "app", "--no-lean"],
        ),
        (
            "the same without types, which nobody compiles",
            "other(n) ← slug.loud(n)\nmain(n: Int) → Int ← n\n",
            &["check", "app", "--no-lean"],
        ),
    ] {
        let source = format!("{main}{source}");
        let packages = Packages::new(&[("app", &["slug"], &source), ("slug", &[], slug)]);
        let (done, said) = packages.tessera(args);
        assert!(
            !done && said.contains("slug 1.2.0 wants to print."),
            "{way}: {said}"
        );
    }
    // What main does not reach does not stop a run.
    let source = format!("{main}other(n: Int) → Bool ← slug.loud(n)\nmain() → Int ← slug.limit\n");
    let packages = Packages::new(&[("app", &["slug"], &source), ("slug", &[], slug)]);
    let (done, said) = packages.tessera(&["run", "app"]);
    assert!(done, "{said}");
}

#[test]
fn a_package_answers_for_the_packages_it_uses() {
    let weather = "use fetch as fetch\npub today(n: Int) → Unit ← fetch.send(n)\npub parse(n: Int) → Int ← n\n";
    let fetch = "use std.io as io\npub send(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")\n";
    let main = "use weather as weather\nmain() → Unit ← weather.today(1)\n";
    let all = [
        ("app", &["weather"][..], main),
        ("weather", &["fetch"], weather),
        ("fetch", &[], fetch),
    ];
    let packages = Packages::new(&all);
    let run = || packages.tessera(&["run", "app", "--stdout"]);

    let (done, said) = run();
    assert!(
        !done && said.contains("weather 1.2.0 wants to print."),
        "{said}"
    );
    // The app allows its own package; that one has to allow its own.
    packages.allow("app", "[weather]\nuses = [\"stdout\"]\n");
    let (done, said) = run();
    assert!(
        !done && said.contains("fetch 1.2.0 wants to print."),
        "{said}"
    );
    assert!(
        said.contains("weather uses this package and has to allow it"),
        "{said}"
    );
    packages.allow("weather", "[fetch]\nuses = [\"stdout\"]\n");
    let (done, said) = run();
    assert!(done && said.starts_with("pkg 1"), "{said}");
    // A package cannot give what it does not have.
    fs::remove_file(packages.root.join("app/tessera.permissions.toml")).unwrap();
    let (done, said) = run();
    assert!(
        !done && said.contains("weather 1.2.0 wants to print."),
        "{said}"
    );
}

/// The app cannot reach past a package that passes on a function of another.
#[test]
fn a_function_passed_on_by_a_package_counts_for_each_on_the_way() {
    let front = "pub use back (send)\n";
    let back = "use std.io as io\npub send(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")\n";
    let main = "use front (send)\nmain() → Unit ← send(1)\n";
    let packages = Packages::new(&[
        ("app", &["front"], main),
        ("front", &["back"], front),
        ("back", &[], back),
    ]);
    let run = || packages.tessera(&["run", "app", "--stdout"]);
    // The same for the function that the rows of a test call.
    let rows = "use front (send)\nmain(n: Int) → Int ← n\ntest send\n  \"one\": 1 ⇒ ()\n";
    fs::write(packages.root.join("app/src/main.tes"), rows).unwrap();
    let (done, said) = packages.tessera(&["test", "app"]);
    assert!(
        !done && said.contains("front 1.2.0 wants to print."),
        "{said}"
    );
    fs::write(packages.root.join("app/src/main.tes"), main).unwrap();
    assert!(run().1.contains("front 1.2.0 wants to print."));
    packages.allow("app", "[front]\nuses = [\"stdout\"]\n");
    assert!(run().1.contains("back 1.2.0 wants to print."));
    packages.allow("front", "[back]\nuses = [\"stdout\"]\n");
    let (done, said) = run();
    assert!(done && said.starts_with("pkg 1"), "{said}");
}

/// Two packages use a third one: a permission for one says nothing of the other.
#[test]
fn a_shared_package_is_asked_for_on_each_way() {
    let shared = "use std.io as io\npub send(n: Int) → Unit ← io.printOrFail(f\"pkg {n}\")\n";
    let one = "use shared as shared\npub go(n: Int) → Unit ← shared.send(n)\n";
    let main =
        "use left as left\nuse right as right\nmain() → Unit ←\n  left.go(1)\n  right.go(2)\n";
    let all = [
        ("app", &["left", "right"][..], main),
        ("left", &["shared"], one),
        ("right", &["shared"], one),
        ("shared", &[], shared),
    ];
    let packages = Packages::new(&all);
    packages.allow("left", "[shared]\nuses = [\"stdout\"]\n");
    packages.allow("right", "[shared]\nuses = [\"stdout\"]\n");
    packages.allow("app", "[left]\nuses = [\"stdout\"]\n");
    let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
    assert!(
        !done && said.contains("right 1.2.0 wants to print."),
        "{said}"
    );
    assert!(!said.contains("left 1.2.0"), "{said}");
}

/// Opening needs a permission, and using what somebody else opened does not.
#[test]
fn an_open_file_can_be_handed_over() {
    let slug = "use std.fs as fs\npub start(f) ← fs.readUpTo(3, f)\n\
                pub all(path: String) → Result String IOError ← fs.tryReadText(path)\n";
    let main = |body| format!("use slug as slug\nuse std.fs as fs\nmain() → Bool ← isOk({body})\n");
    let grants = ["run", "app", "--fs-root=.", "--read=data"];
    let given = main("fs.withFile(\"data\", ReadOnly, f ↦ slug.start(f))");
    let packages = Packages::new(&[("app", &["slug"], &given), ("slug", &[], slug)]);
    fs::write(packages.root.join("data"), "text").unwrap();
    let (done, said) = packages.tessera(&grants);
    assert!(done && said.contains("true"), "{said}");

    let opened = main("slug.all(\"data\")");
    let packages = Packages::new(&[("app", &["slug"], &opened), ("slug", &[], slug)]);
    let (done, said) = packages.tessera(&grants);
    assert!(
        !done && said.contains("slug 1.2.0 wants to read files."),
        "{said}"
    );
    // One permission does not stand for another.
    packages.allow("app", "[slug]\nuses = [\"fs.write\", \"net\"]\n");
    let (done, said) = packages.tessera(&grants);
    assert!(
        !done && said.contains("slug 1.2.0 also wants to read files."),
        "{said}"
    );
    packages.allow("app", "[slug]\nuses = [\"fs\"]\n");
    fs::write(packages.root.join("data"), "text").unwrap();
    let (done, said) = packages.tessera(&grants);
    assert!(done, "{said}");
}

/// `every` is written in Tessera and waits inside. It fails at once with 0, so
/// that this test ends if nobody asks.
#[test]
fn an_effect_inside_of_a_library_function_counts() {
    let slug = "use std.time as time\n\
                pub ticks(n: Int) → Int ← time.every(time.nanoseconds(n), u ↦ (), r ↦ 1)\n";
    let main = "use slug as slug\nmain() → Int ← slug.ticks(0)\n";
    let packages = Packages::new(&[("app", &["slug"], main), ("slug", &[], slug)]);
    let (done, said) = packages.tessera(&["run", "app", "--timer", "--clock-monotonic"]);
    assert!(
        !done && said.contains("slug 1.2.0 wants to use the clock."),
        "{said}"
    );
}

/// A package that the program never calls is not asked for anything.
#[test]
fn tests_and_functions_of_a_package_that_nobody_reaches_do_not_count() {
    let slug = "use std.io as io\npub loud(n: Int) → Unit ← io.printOrFail(\"pkg\")\n\
                pub quiet(n: Int) → Int ← n\ntest \"own\"\n  assert quiet(1) = 1\n";
    let main = "use slug as slug\nmain() → Int ← slug.quiet(1)\n";
    let packages = Packages::new(&[("app", &["slug"], main), ("slug", &[], slug)]);
    for args in [
        &["run", "app"][..],
        &["check", "app", "--no-lean"],
        &["check", "slug", "--no-lean"],
    ] {
        let (done, said) = packages.tessera(args);
        assert!(done, "{args:?}: {said}");
    }
}

#[test]
fn the_file_is_read_strictly() {
    let slug = "pub quiet(n: Int) → Int ← n\n";
    let main = "use slug as slug\nmain() → Int ← slug.quiet(1)\n";
    let packages = Packages::new(&[("app", &["slug"], main), ("slug", &[], slug)]);
    for (text, says) in [
        (
            "[other]\nuses = [\"net\"]\n",
            "'other' is not one of the [dependencies]",
        ),
        (
            "[slug]\nuses = [\"network\"]\n",
            "unknown permission 'network'; there are args, env",
        ),
        (
            "[slug]\nuses = [\"net\"]\nhosts = [\"a\"]\n",
            "unknown field `hosts`",
        ),
        ("[slug]\n", "missing field `uses`"),
        ("[slug]\nuses = \"net\"\n", "invalid type"),
        ("uses = [\"net\"]\n", "uses"),
    ] {
        packages.allow("app", text);
        let (done, said) = packages.tessera(&["run", "app"]);
        assert!(!done && said.contains(says), "{text}: {said}");
        assert!(said.contains("tessera.permissions.toml"), "{said}");
    }
    packages.allow("app", "[slug]\nuses = [\"net\", \"fs\"]\n");
    let (done, said) = packages.tessera(&["check", "app", "--no-lean"]);
    assert!(done, "{said}");
    for unused in ["net", "fs"] {
        let note =
            format!("tessera.permissions.toml allows slug {unused}, which it does not use here");
        assert_eq!(said.matches(&note).count(), 1, "{said}");
    }
}

/// A file in the package itself allows nothing to that package.
#[test]
fn a_package_cannot_allow_itself_anything() {
    let packages = with_slug("slug.show(1)", "Unit");
    packages.allow("slug", "");
    let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
    assert!(!done && said.contains("wants to print"), "{said}");
    packages.allow("slug", "[slug]\nuses = [\"stdout\"]\n");
    let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
    assert!(
        !done && said.contains("'slug' is not one of the [dependencies]"),
        "{said}"
    );
}

/// Operations that only the library may name.
#[test]
fn a_package_cannot_name_a_private_operation() {
    let main = "use slug as slug\nmain() → Int ← slug.quiet(1)\n";
    for (source, says) in [
        (
            "use std.task (runServe)\npub quiet(n: Int) → Int ← n\n",
            "private name 'runServe'",
        ),
        (
            "use std.task as task\npub quiet(n) ← task.runBracket(u ↦ n, o ↦ ())\n",
            "private name 'runBracket'",
        ),
        (
            "pub quiet(n: Int) → Int ← length(jsonQuote(9, \"a\"))\n",
            "unknown name 'jsonQuote'",
        ),
        (
            "pub quiet(n: Int) → Int ← length(byteFind(1, 2))\n",
            "unknown name 'byteFind'",
        ),
        (
            "printOrFail(text: String) → Unit ← ?\npub quiet(n: Int) → Int ←\n  printOrFail(\"a\")\n  n\n",
            "has no implementation",
        ),
    ] {
        let packages = Packages::new(&[("app", &["slug"], main), ("slug", &[], source)]);
        let (done, said) = packages.tessera(&["run", "app", "--stdout"]);
        assert!(!done && said.contains(says), "{source}: {said}");
    }
}

#[test]
fn builds_refuse_as_run_does() {
    let packages = with_slug("slug.show(1)", "Unit");
    let (done, said) = packages.tessera(&["build", "app", "-o", "tool"]);
    assert!(
        !done && said.contains("slug 1.2.0 wants to print."),
        "{said}"
    );
    assert!(!Path::new(&packages.root.join("tool")).exists());
}
