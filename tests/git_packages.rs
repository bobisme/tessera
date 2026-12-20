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
            "use dep (calc)\nmain(xs) ← calc xs",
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
    package(&app, "app", &edge(&a), "use dep (calc)\nmain(x) ← calc x");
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
