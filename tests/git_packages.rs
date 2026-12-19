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
    let old = lock();
    for repo in [&a, &b] {
        assert!(old.contains(&git(repo, &["rev-parse", "HEAD"])));
    }
    assert!(cli(&app, &["modules", "."]).unwrap().lines().count() == 3);
    package(&b, "second", &edge(&a), "pub calc ← sum");
    commit(&b);
    fs::write(a.join("src/lib.tes"), "pub use dep (calc)\n").unwrap();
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
