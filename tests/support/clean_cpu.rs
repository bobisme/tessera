//! Release tests for trusted, locally built x86-64 glibc binaries.
use serde_json::{Value, json};
use std::{path::Path, process::Command};

/// Start with an empty filesystem and a private network. Only the binary,
/// loader and explicitly listed libraries are available, even by absolute path.
pub fn command(binary: &Path, inventory: &Value) -> Command {
    assert_eq!(inventory["external_services"], json!([]));
    assert_eq!(inventory["storage"], json!([]));
    let loader = inventory["elf_interpreter"].as_str().unwrap();
    assert_eq!(loader, "/lib64/ld-linux-x86-64.so.2");
    let mut cmd = Command::new("bwrap");
    cmd.args([
        "--die-with-parent",
        "--unshare-all",
        "--clearenv",
        "--ro-bind",
        loader,
        loader,
        "--setenv",
        "LD_LIBRARY_PATH",
        "/runtime",
    ]);
    for name in inventory["system_libraries"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert!(
            matches!(
                name,
                "libc.so.6" | "libm.so.6" | "libgcc_s.so.1" | "ld-linux-x86-64.so.2"
            ),
            "unexpected library {name}"
        );
        let host = [
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib64",
            "/usr/lib",
            "/lib/x86_64-linux-gnu",
            "/lib64",
        ]
        .iter()
        .map(|dir| Path::new(dir).join(name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("missing host library {name}"));
        cmd.arg("--ro-bind")
            .arg(host)
            .arg(format!("/runtime/{name}"));
    }
    cmd.arg("--ro-bind").arg(binary).args([
        "/app",
        "--chdir",
        "/",
        "--remount-ro",
        "/",
        "--",
        "/app",
    ]);
    cmd
}
