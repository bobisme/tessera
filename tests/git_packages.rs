use std::{fs, path::Path, process::Command};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn cli(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .env("TESSERA_CACHE", dir.join("cache"))
        .args(args)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(String::from_utf8(out.stdout).unwrap())
    } else {
        Err(String::from_utf8(out.stderr).unwrap())
    }
}

fn package(dir: &Path, name: &str, deps: &str, body: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("tessera.toml"),
        format!("[package]\nname='{name}'\nversion='1.0.0'\n[dependencies]\n{deps}\n"),
    )
    .unwrap();
    fs::write(
        dir.join(if name == "app" {
            "src/main.tes"
        } else {
            "src/lib.tes"
        }),
        body,
    )
    .unwrap();
}
fn commit(dir: &Path) -> String {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "fixture"]);
    git(dir, &["rev-parse", "HEAD"])
}

fn snapshot(dir: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

fn overlay_target(app: &Path, dep: &str) -> String {
    use serde_json::json;
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("lsp")
        .current_dir(app)
        .env("TESSERA_CACHE", app.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let uri = format!("file://{}", app.join("src/main.tes").display());
    let mut input = child.stdin.take().unwrap();
    for msg in [
        json!({"id":1,"method":"initialize","params":{"capabilities":{}}}),
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":format!("use {dep} (prefix)\nmain(xs) ← prefix(xs)")}}}),
        json!({"id":2,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":12}}}),
        json!({"id":3,"method":"shutdown","params":null}),
        json!({"method":"exit","params":null}),
    ] {
        let mut msg = msg;
        msg["jsonrpc"] = json!("2.0");
        let text = msg.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let body = String::from_utf8(out.stdout).unwrap();
    body.split("Content-Length: ")
        .skip(1)
        .find_map(|frame| {
            let (_, text) = frame.split_once("\r\n\r\n").unwrap();
            let msg: serde_json::Value = serde_json::from_str(text).unwrap();
            msg["result"]["uri"].as_str().map(String::from)
        })
        .unwrap_or_else(|| panic!("{body}"))
}

#[test]
fn moved_tag_keeps_diamond_pinned_and_overlays_offline() {
    diamond(false);
}

#[test]
fn std_identity_survives_offline_git_reexport_and_editor_overlay() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let leaf = tmp.path().join("leaf");
    let source = "pub use std.array (length as prefix)";
    package(&leaf, "leaf", "", source);
    let local = tessera::modules::Project::interface(&leaf).unwrap();
    let origin = local.public_definitions().into_iter().next().unwrap();
    git(&leaf, &["init", "-b", "main"]);
    commit(&leaf);
    let src = "use dep (prefix)\nmain(xs) ← prefix(xs)";
    let deps = format!("dep={{git='file://{}'}}", leaf.display());
    package(&app, "app", &deps, src);
    cli(&app, &["fetch"]).unwrap();
    // Loading, checking and navigation use only the locked checkout and toolchain.
    fs::rename(&leaf, tmp.path().join("unavailable")).unwrap();
    cli(&app, &["fetch", "--locked", "--offline"]).unwrap();
    cli(&app, &["check", ".", "--no-lean"]).unwrap();
    let report = cli(&app, &["modules", ".", "--json"]).unwrap();
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    let entry = report["workspace"]["entry"].as_str().unwrap();
    assert_eq!(
        report["files"][entry]["bindings"]["prefix"]["target"],
        serde_json::to_value(&origin).unwrap()
    );
    fs::write(app.join("src/main.tes"), "main(xs) ← xs").unwrap();
    assert_eq!(overlay_target(&app, "dep"), origin.module.to_str().unwrap());
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn moved_tag_rechecks_only_new_prefix_in_live_batch() {
    diamond(true);
}

fn diamond(verify: bool) {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let app = base.join("app");
    let leaf = base.join("leaf");
    let tag = format!("{{git='file://{}',tag='current'}}", leaf.display());
    package(&leaf, "leaf", "", "pub prefix(xs) ← xs → sort → take(2)");
    git(&leaf, &["init", "-b", "main"]);
    let old = commit(&leaf);
    git(&leaf, &["tag", "current"]);
    let mut deps = format!("direct={tag}");
    for name in ["left", "right"] {
        let repo = base.join(name);
        package(
            &repo,
            name,
            &format!("shared={tag}"),
            "pub use shared (prefix)",
        );
        git(&repo, &["init", "-b", "main"]);
        commit(&repo);
        deps.push_str(&format!("\n{name}={{git='file://{}'}}", repo.display()));
    }
    let src = "use left (prefix as a)\nuse right (prefix as b)\nuse direct (prefix as c)\nmain(xs) ← ⟨a: a(xs) ∥ b: b(xs) ∥ c: c(xs)⟩";
    package(&app, "app", &deps, src);
    fs::write(app.join("input"), "4 1 3 2").unwrap();
    cli(&app, &["fetch"]).unwrap();
    let mut batch = Command::new(env!("CARGO_BIN_EXE_tessera"));
    batch
        .current_dir(&app)
        .env("TESSERA_CACHE", app.join("cache"))
        .env("TESSERA_CACHE_DIR", app.join("proofs"))
        .args([
            "check",
            "--batch",
            "--offline",
            "--locked",
            "--input",
            "input",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if verify {
        batch.args(["--fresh", "--explain-reuse"]);
    } else {
        batch.arg("--no-lean");
    }
    let mut batch = batch.spawn().unwrap();
    let mut output = BufReader::new(batch.stdout.take().unwrap());
    let mut check = |definitions| {
        writeln!(batch.stdin.as_mut().unwrap(), ".").unwrap();
        let mut report = String::new();
        for _ in 0..definitions {
            loop {
                let mut line = String::new();
                assert_ne!(output.read_line(&mut line).unwrap(), 0, "{report}");
                report.push_str(&line);
                if line.starts_with("Status:") {
                    assert!(line.contains("passed"), "{report}");
                    break;
                }
            }
        }
        report
    };
    let cold = check(2);
    assert_eq!(cold.matches("[1, 2]").count(), 3);
    let run = || cli(&app, &["run", ".", "input", "--offline", "--locked"]).unwrap();
    let plan = || cli(&app, &["plan", ".", "--offline", "--locked"]).unwrap();
    let before = plan();
    let original = run();
    assert_eq!(original.matches("[1, 2]").count(), 3);
    fs::write(
        leaf.join("src/lib.tes"),
        "pub prefix(xs) ← xs → sort → take(3)",
    )
    .unwrap();
    let new = commit(&leaf);
    git(&leaf, &["tag", "-f", "current"]);
    cli(&app, &["fetch"]).unwrap();
    assert_eq!(original, run());
    assert_eq!(before, plan());
    let warm = check(2);
    let ids = |s: &str| {
        s.lines()
            .filter(|l| l.starts_with("Resolved source:"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&cold), ids(&warm));
    if verify {
        assert!(cold.contains("1 checked"), "{cold}");
        assert!(!warm.contains("1 checked"), "{warm}");
    }
    let changes = cli(&app, &["update", "direct"]).unwrap();
    assert!(
        changes.contains(&old) && changes.contains(&new),
        "{changes}"
    );
    let lock = fs::read(app.join("tessera.lock")).unwrap();
    let pins: serde_json::Value = serde_json::from_slice(&lock).unwrap();
    assert_eq!(pins["format"], 1);
    let records = pins["packages"].as_object().unwrap();
    assert!(records.len() >= 4);
    assert!(records.values().all(|record| record["edition"] == "1"));
    for (key, pin) in pins["git"].as_object().unwrap() {
        if key.ends_with(":shared") {
            assert_eq!(pin["commit"], old);
        }
        if key.ends_with(":direct") {
            assert_eq!(pin["commit"], new);
        }
    }
    let cache = snapshot(&app.join("cache"));
    fs::rename(&leaf, base.join("unavailable")).unwrap();
    let after = plan();
    assert_ne!(before, after);
    let result = run();
    let updated = check(3);
    assert!(updated.contains("c: [1, 2, 3]"), "{updated}");
    if verify {
        assert!(
            updated.contains("Claims: 1 retained, 0 restored, 1 checked"),
            "{updated}"
        );
        assert_ne!(ids(&cold)[0], ids(&updated)[0]);
        assert!(ids(&updated).contains(&ids(&cold)[1]));
    }
    assert!(batch.wait().unwrap().success());
    assert_eq!(result.matches("[1, 2]").count(), 2);
    assert!(result.contains("c: [1, 2, 3]"), "{result}");
    let left = overlay_target(&app, "left");
    assert!(left.contains(&old));
    assert_eq!(left, overlay_target(&app, "right"));
    assert!(overlay_target(&app, "direct").contains(&new));
    assert_eq!(after, plan());
    assert_eq!(result, run());
    assert_eq!(cache, snapshot(&app.join("cache")));
    assert_eq!(lock, fs::read(app.join("tessera.lock")).unwrap());
    assert_eq!(src, fs::read_to_string(app.join("src/main.tes")).unwrap());
}

#[test]
fn locked_fetch_update_and_cache_miss() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let repo = temp.path().join("library");
    package(&repo, "libpkg", "", "pub calc ← sum");
    git(&repo, &["init", "-b", "stable"]);
    let a = commit(&repo);
    git(&repo, &["tag", "initial"]);
    let manifest = |selector: &str| {
        package(
            &app,
            "app",
            &format!("dep={{git='file://{}'{selector}}}", repo.display()),
            "use dep (calc)\nmain(xs) ← calc(xs)",
        )
    };
    manifest("");
    fs::write(app.join("input"), "3 4").unwrap();
    let run = || cli(&app, &["run", ".", "input", "--offline", "--locked"]);
    let lock = || fs::read_to_string(app.join("tessera.lock")).unwrap();
    assert!(run().unwrap_err().contains("tessera fetch"));
    assert!(!app.join("cache").exists());
    cli(&app, &["fetch"]).unwrap();
    let initial = lock();
    assert!(initial.contains(&a));
    fs::write(repo.join("src/lib.tes"), "pub calc ← length").unwrap();
    let b = commit(&repo);
    cli(&app, &["fetch", "--locked", "--offline"]).unwrap();
    cli(&app, &["fetch"]).unwrap();
    assert!(run().unwrap().contains("result: 7"));
    assert_eq!(lock(), initial);
    let snapshot = fs::read_dir(app.join("cache/git"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(snapshot.join("src/lib.tes"), "pub calc ← length").unwrap();
    assert!(run().unwrap_err().contains("modified Git cache"));
    assert_eq!(lock(), initial);
    fs::remove_dir_all(app.join("cache")).unwrap();
    assert!(run().unwrap_err().contains(&a));
    assert!(
        cli(&app, &["fetch", "--offline"])
            .unwrap_err()
            .contains("tessera fetch")
    );
    cli(&app, &["fetch", "--locked"]).unwrap();
    assert!(run().unwrap().contains("result: 7"));
    cli(&app, &["update", "dep"]).unwrap();
    assert!(lock().contains(&b));
    assert!(run().unwrap().contains("result: 2"));
    for (selector, expected) in [
        (",tag='initial'".to_string(), &a),
        (",branch='stable'".into(), &b),
        (format!(",rev='{a}'"), &a),
    ] {
        let old = lock();
        manifest(&selector);
        assert!(cli(&app, &["fetch", "--locked"]).is_err());
        assert_eq!(lock(), old);
        cli(&app, &["fetch"]).unwrap();
        assert!(lock().contains(expected));
    }
    let old = lock();
    manifest(",rev='0000000000000000000000000000000000000000'");
    assert!(cli(&app, &["fetch"]).is_err());
    assert_eq!(lock(), old);
}

#[test]
fn nominal_types_stay_distinct_across_locked_revisions_of_one_repository() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let repo = temp.path().join("identifiers");
    package(
        &repo,
        "identifiers",
        "",
        "pub type UserId ← UserId(Int)\npub keep(x: UserId) → UserId ← x",
    );
    git(&repo, &["init", "-b", "main"]);
    let old = commit(&repo);
    fs::write(
        repo.join("README"),
        "A revision with identical Tessera source",
    )
    .unwrap();
    let new = commit(&repo);
    package(
        &app,
        "app",
        &format!(
            "old={{git='file://{}',rev='{old}'}}\nnew={{git='file://{}',rev='{new}'}}",
            repo.display(),
            repo.display(),
        ),
        "use old as a\nuse new as b\nmain(x: Int) → a.UserId ← a.keep(b.UserId(x))",
    );
    cli(&app, &["fetch"]).unwrap();
    cli(&app, &["fetch", "--locked", "--offline"]).unwrap();
    let error = cli(&app, &["type", "."]).unwrap_err();
    assert!(
        error.contains("expected UserId@") && error.contains(&old) && error.contains(&new),
        "{error}"
    );
}

/// (bn-3ny1d)
#[test]
fn a_git_package_can_allow_its_own_packages_something() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, mid) = (tmp.path().join("app"), tmp.path().join("mid"));
    let low = "use std.io as io\npub loud(n: Int) → Int ←\n  io.printOrFail(\"low\")\n  n\n";
    package(&mid.join("low"), "low", "", low);
    let twice = "use low as low\npub twice(n: Int) → Int ← low.loud(n) + n\n";
    package(&mid, "mid", "low={path='low'}", twice);
    git(&mid, &["init", "-b", "main"]);
    commit(&mid);
    let deps = format!("mid={{git='file://{}'}}", mid.display());
    let main = "use mid as mid\nmain(n: Int) → Int ← mid.twice(n)\n";
    package(&app, "app", &deps, main);
    fs::write(app.join("in"), "[2]").unwrap();
    let allow = |package: &Path, alias: &str| {
        let text = format!("[{alias}]\nuses = [\"stdout\"]\n");
        fs::write(package.join("tessera.permissions.toml"), text).unwrap();
    };
    allow(&app, "mid");
    cli(&app, &["fetch"]).unwrap();
    // The app allows its package, and only that one can allow the next.
    let refused = cli(&app, &["run", ".", "in", "--stdout"]).unwrap_err();
    assert!(refused.contains("low 1.0.0 wants to print"), "{refused}");
    allow(&mid, "low");
    commit(&mid);
    cli(&app, &["update", "mid"]).unwrap();
    let out = cli(&app, &["run", ".", "in", "--stdout"]).unwrap();
    assert!(out.starts_with("low"), "{out}");
    cli(&app, &["fetch", "--locked", "--offline"]).unwrap();
    // The file counts for the pinned content, so nobody can add a permission to it.
    let mut kept = snapshot(&app.join("cache")).into_keys();
    let file = kept
        .find(|file| file.ends_with("tessera.permissions.toml"))
        .unwrap();
    fs::write(file, "[low]\nuses = [\"stdout\", \"net\"]\n").unwrap();
    let changed = cli(&app, &["run", ".", "in", "--stdout"]).unwrap_err();
    assert!(changed.contains("modified Git cache"), "{changed}");
}

/// What it keeps counts for the packages that it uses, never for itself.
#[test]
fn a_git_package_cannot_allow_itself_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, mid) = (tmp.path().join("app"), tmp.path().join("mid"));
    package(&mid.join("low"), "low", "", "pub same(n: Int) → Int ← n\n");
    let loud = "use std.io as io\nuse low as low\npub loud(n: Int) → Int ←\n  io.printOrFail(\"mid\")\n  low.same(n)\n";
    package(&mid, "mid", "low={path='low'}", loud);
    let all = "\"args\", \"env\", \"stdin\", \"stdout\", \"stderr\", \"fs\", \"net\", \"time\", \"random\"";
    let allow = |package: &Path, alias: &str, uses: &str| {
        let text = format!("[{alias}]\nuses = [{uses}]\n");
        fs::write(package.join("tessera.permissions.toml"), text).unwrap();
    };
    allow(&mid, "low", all);
    git(&mid, &["init", "-b", "main"]);
    commit(&mid);
    let deps = format!("mid={{git='file://{}'}}", mid.display());
    let main = "use mid as mid\nmain(n: Int) → Int ← mid.loud(n)\n";
    package(&app, "app", &deps, main);
    fs::write(app.join("in"), "[2]").unwrap();
    cli(&app, &["fetch"]).unwrap();
    let kept = snapshot(&app.join("cache")).into_keys();
    let kept = kept.filter(|file| file.ends_with("tessera.permissions.toml"));
    assert_eq!(kept.count(), 1);
    let run = || cli(&app, &["run", ".", "in", "--stdout"]);
    let refused = run().unwrap_err();
    assert!(refused.contains("mid 1.0.0 wants to print"), "{refused}");
    // Only the project can allow it.
    allow(&app, "mid", "\"stdout\"");
    assert!(run().unwrap().starts_with("mid"));
    fs::remove_file(app.join("tessera.permissions.toml")).unwrap();
    // A file that names the package itself is refused as a whole.
    allow(&mid, "mid", all);
    commit(&mid);
    let own = cli(&app, &["update", "mid"]).unwrap_err();
    assert!(
        own.contains("'mid' is not one of the [dependencies]"),
        "{own}"
    );
}

#[test]
fn update_reports_added_and_removed_edges_without_advancing_a_shared_leaf() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let leaf = dir.path().join("leaf");
    let edge = |name: &str, path: &Path| format!("{name}={{git='file://{}'}}", path.display());
    package(
        &app,
        "app",
        &format!("{}\n{}", edge("a", &a), edge("b", &b)),
        "main ← sum",
    );
    package(&leaf, "leaf", "", "pub calc ← sum");
    for parent in [&a, &b] {
        package(
            parent,
            "wrapper",
            &edge("common", &leaf),
            "pub use common (calc)",
        );
    }
    for repo in [&a, &b, &leaf] {
        git(repo, &["init", "-b", "main"]);
        commit(repo);
    }
    let first = git(&leaf, &["rev-parse", "HEAD"]);
    cli(&app, &["fetch"]).unwrap();
    fs::write(leaf.join("src/lib.tes"), "pub calc ← length").unwrap();
    let second = commit(&leaf);
    package(
        &a,
        "wrapper",
        &format!("{}\n{}", edge("common", &leaf), edge("extra", &leaf)),
        "pub use common (calc)",
    );
    commit(&a);
    let report = cli(&app, &["update", "a"]).unwrap();
    assert!(report.contains(&format!("added wrapper:extra {second}")));
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(app.join("tessera.lock")).unwrap()).unwrap();
    let shared: Vec<_> = lock["git"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, _)| k.ends_with(":common"))
        .collect();
    assert_eq!(shared.len(), 2);
    assert!(shared.iter().all(|(_, v)| v["commit"] == first));
    package(
        &a,
        "wrapper",
        &edge("common", &leaf),
        "pub use common (calc)",
    );
    commit(&a);
    let report = cli(&app, &["update", "a"]).unwrap();
    assert!(report.contains(&format!(":extra {second}")) && report.contains("removed "));
}

#[test]
fn transitive_commits_and_cycles() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    let edge = |dir: &Path| format!("dep={{git='file://{}'}}", dir.display());
    package(&app, "app", &edge(&a), "use dep (calc)\nmain(x) ← calc(x)");
    package(&a, "first", &edge(&b), "pub use dep (calc)");
    package(&b, "second", "", "pub calc ← sum");
    for repo in [&a, &b] {
        git(repo, &["init", "-b", "main"]);
        commit(repo);
    }
    cli(&app, &["fetch"]).unwrap();
    let lock = || fs::read_to_string(app.join("tessera.lock")).unwrap();
    let initial = lock();
    for repo in [&a, &b] {
        assert!(initial.contains(&git(repo, &["rev-parse", "HEAD"])));
    }
    assert!(cli(&app, &["modules", "."]).unwrap().lines().count() == 3);
    package(&b, "second", &edge(&a), "pub calc ← sum");
    let cyclic = commit(&b);
    fs::write(a.join("src/lib.tes"), "pub use dep (calc)\n").unwrap();
    let moved = commit(&a);
    let report = cli(&app, &["update", "dep"]).unwrap();
    assert!(report.contains("updated app:dep") && report.contains(&moved));
    assert!(!report.contains("updated first:dep"));
    let old = lock();
    assert!(!old.contains(&cyclic));
    cli(&app, &["fetch", "--locked", "--offline"]).unwrap();
    // A changed selector explicitly opts into the new, cyclic leaf.
    package(
        &a,
        "first",
        &format!("dep={{git='file://{}',branch='main'}}", b.display()),
        "pub use dep (calc)",
    );
    commit(&a);
    assert!(
        cli(&app, &["update", "dep"])
            .unwrap_err()
            .contains("dependency cycle")
    );
    assert_eq!(lock(), old);
    package(&a, "first", "outside={path='../outside'}", "pub calc ← sum");
    commit(&a);
    assert!(
        cli(&app, &["update", "dep"])
            .unwrap_err()
            .contains("escapes Git checkout")
    );
    assert_eq!(lock(), old);
}

/// `app` uses `mid` over git, and `mid` uses `low` from its own folder.
struct Versions {
    _tmp: tempfile::TempDir,
    app: std::path::PathBuf,
    mid: std::path::PathBuf,
}

impl Versions {
    fn new(low: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let (app, mid) = (tmp.path().join("app"), tmp.path().join("mid"));
        package(&mid.join("low"), "low", "", low);
        let twice = "use low as low\npub twice(n: Int) → Int ← low.same(n) + n\n";
        package(&mid, "mid", "low={path='low'}", twice);
        git(&mid, &["init", "-b", "main"]);
        commit(&mid);
        let deps = format!("mid={{git='file://{}'}}", mid.display());
        let main = "use mid as mid\nmain(n: Int) → Int ← mid.twice(n)\n";
        package(&app, "app", &deps, main);
        fs::write(app.join("in"), "[2]").unwrap();
        cli(&app, &["fetch"]).unwrap();
        Self {
            _tmp: tmp,
            app,
            mid,
        }
    }

    fn update(&self, low: &str) {
        fs::write(self.mid.join("low/src/lib.tes"), low).unwrap();
        commit(&self.mid);
        cli(&self.app, &["update", "mid"]).unwrap();
    }

    fn run(&self) -> Result<String, String> {
        cli(&self.app, &["run", ".", "in"])
    }

    fn lock(&self) -> serde_json::Value {
        serde_json::from_slice(&fs::read(self.app.join("tessera.lock")).unwrap()).unwrap()
    }

    /// What the lock says of a package.
    fn record(&self, name: &str) -> serde_json::Value {
        let lock = self.lock();
        let mut records = lock["packages"].as_object().unwrap().values();
        records.find(|r| r["name"] == name).unwrap().clone()
    }
}

const QUIET: &str = "pub same(n: Int) → Int ← n\n";
const PRINTS: &str = "use std.io as io\npub same(n: Int) → Int ←\n  io.printOrFail(\"low\")\n  n\n";

/// (bn-x8x8z)
#[test]
fn a_refusal_says_what_the_version_before_did_not_do() {
    let versions = Versions::new(QUIET);
    assert_eq!(versions.record("low")["needs"], serde_json::json!([]));
    assert!(versions.record("app").get("needs").is_none());
    versions.run().unwrap();
    versions.update(PRINTS);
    // Both the package that the app names and the one behind it are new here.
    let refused = versions.run().unwrap_err();
    for name in ["mid", "low"] {
        let said = format!("{name} 1.0.0 wants to print. The version before it did not.\n");
        assert!(refused.contains(&said), "{refused}");
        assert_eq!(
            versions.record(name)["needs"],
            serde_json::json!(["stdout"])
        );
    }
    // An update that finds nothing new forgets nothing.
    cli(&versions.app, &["update", "mid"]).unwrap();
    assert_eq!(versions.run().unwrap_err(), refused);
    // The version before that printed too, so only the file is new.
    versions.update(
        "use std.io as io\nuse std.fs as fs\npub same(n: Int) → Int ←\n  io.printOrFail(\"low\")\n  length(fs.readText(\"a\")) + n\n",
    );
    let refused = versions.run().unwrap_err();
    let said = "mid 1.0.0 wants to read files and print. The version before it did not read files.";
    assert!(refused.contains(said), "{refused}");
}

/// A folder can change without a fetch, so the lock would be wrong about it.
#[test]
fn the_lock_keeps_no_needs_of_a_folder() {
    let versions = Versions::new(QUIET);
    let app = &versions.app;
    package(&app.join("near"), "near", "", PRINTS);
    let manifest = fs::read_to_string(app.join("tessera.toml")).unwrap();
    fs::write(app.join("tessera.toml"), manifest + "near={path='near'}\n").unwrap();
    cli(app, &["fetch"]).unwrap();
    assert!(versions.record("near").get("needs").is_none());
    assert!(versions.record("mid").get("needs").is_some());
}

/// The version before is only said not to do what nobody could make it do.
#[test]
fn what_a_package_passes_on_counts_for_the_version_before() {
    for passes_on in [
        "pub use std.io (printOrFail)\npub same(n: Int) → Int ← n\n",
        "pub use std.io as out\npub same(n: Int) → Int ← n\n",
        "use std.io as io\npub same(n: Int) → Int ← n\nhidden(n: Int) → Int ←\n  io.printOrFail(\"x\")\n  n\n",
    ] {
        let versions = Versions::new(passes_on);
        versions.run().unwrap();
        versions.update(PRINTS);
        let refused = versions.run().unwrap_err();
        assert!(refused.contains("low 1.0.0 wants to print.\n"), "{refused}");
        assert!(!refused.contains("version before"), "{refused}");
    }
}

#[test]
fn a_lock_without_the_needs_of_packages_is_as_good() {
    let versions = Versions::new(QUIET);
    let file = versions.app.join("tessera.lock");
    let whole = fs::read(&file).unwrap();
    let mut lock = versions.lock();
    for record in lock["packages"].as_object_mut().unwrap().values_mut() {
        record.as_object_mut().unwrap().remove("needs");
    }
    let old = serde_json::to_vec_pretty(&lock).unwrap();
    assert_ne!(old, whole);
    fs::write(&file, &old).unwrap();
    versions.run().unwrap();
    cli(&versions.app, &["fetch", "--locked", "--offline"]).unwrap();
    assert_eq!(fs::read(&file).unwrap(), old);
    // An update can not know what the version before did.
    versions.update(PRINTS);
    let refused = versions.run().unwrap_err();
    assert!(refused.contains("low 1.0.0 wants to print.\n"), "{refused}");
    // A fetch adds them, without a change of any version.
    fs::write(&file, &old).unwrap();
    assert!(!cli(&versions.app, &["fetch"]).unwrap().contains("updated"));
    assert_eq!(fs::read(&file).unwrap(), whole);
}

/// A lock never allows anything: it only says what was before.
#[test]
fn needs_in_the_lock_allow_nothing_and_a_broken_package_has_none() {
    let versions = Versions::new(PRINTS);
    let text = fs::read_to_string(versions.app.join("tessera.lock")).unwrap();
    assert!(text.contains("\"stdout\""), "{text}");
    let refused = versions.run().unwrap_err();
    assert!(refused.contains("mid 1.0.0 wants to print.\n"), "{refused}");
    versions.update("use missing\npub same(n: Int) → Int ← n\n");
    assert!(versions.record("low").get("needs").is_none());
    assert!(versions.run().is_err());
}
