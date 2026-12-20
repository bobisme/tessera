use tessera::testing::roundtrip::Regression;

#[test]
fn reviewed_fixtures_pass_independent_oracles() {
    for bytes in [
        include_bytes!("fixtures/roundtrip/escaped-text.json").as_slice(),
        include_bytes!("fixtures/roundtrip/multibyte-prefix-truncation.json").as_slice(),
        include_bytes!("fixtures/roundtrip/isolated-surrogate.json").as_slice(),
    ] {
        Regression::from_json(bytes).unwrap().check().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn roundtrip_cli_keeps_cases_private_until_review() {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    let directory = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(directory.path())
            .args(args)
            .output()
            .unwrap()
    };
    let private = "campaign.json";
    let regression = "regression.json";
    let args = [
        "test",
        "--roundtrip",
        "--draws",
        "64",
        "--save-private",
        private,
    ];
    let out = run(&args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["passed"], 64);
    assert!(report.get("cases").is_none());
    assert!(report.get("seed").is_none());
    let path = directory.path().join(private);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let original = fs::read(&path).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(fs::read(&path).unwrap(), original);

    let replay = ["case", "roundtrip", "replay", private, "0"];
    assert!(run(&replay).status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!run(&replay).status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        !run(&["case", "roundtrip", "check", private])
            .status
            .success()
    );
    assert!(
        !run(&[
            "case",
            "roundtrip",
            "promote",
            private,
            "0",
            "--to",
            regression
        ])
        .status
        .success()
    );
    assert!(
        run(&[
            "case",
            "roundtrip",
            "promote",
            private,
            "0",
            "--reviewed-public",
            "--to",
            regression
        ])
        .status
        .success()
    );
    let published: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.path().join(regression)).unwrap()).unwrap();
    assert_eq!(published["classification"], "reviewed_public");
    assert!(published.get("recipe").is_none());
    assert!(published.get("seed").is_none());
    assert!(
        run(&["case", "roundtrip", "check", regression])
            .status
            .success()
    );
}
