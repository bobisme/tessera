//! Release tests for trusted, locally built x86-64 glibc binaries.
use serde_json::{Value, json};
use std::{path::Path, process::Command};

/// Start with an empty filesystem and a private network. Only the binary,
/// loader and explicitly listed libraries are available, even by absolute path.
#[allow(dead_code)] // Used by native_deployment; native_ordered mounts data.
pub fn command(binary: &Path, inventory: &Value) -> Command {
    command_with_storage(binary, inventory, None)
}

pub fn command_with_storage(binary: &Path, inventory: &Value, storage: Option<&Path>) -> Command {
    command_with_loopback(binary, inventory, storage, false)
}

pub fn command_with_loopback(
    binary: &Path,
    inventory: &Value,
    storage: Option<&Path>,
    share_network: bool,
) -> Command {
    isolated(binary, inventory, storage, share_network, None)
}

#[allow(dead_code)] // Used by native_simulation_profiles.
pub fn command_with_transcripts(binary: &Path, inventory: &Value, transcripts: &Path) -> Command {
    isolated(binary, inventory, None, false, Some(transcripts))
}

fn isolated(
    binary: &Path,
    inventory: &Value,
    storage: Option<&Path>,
    share_network: bool,
    transcripts: Option<&Path>,
) -> Command {
    assert_eq!(inventory["external_services"], json!([]));
    assert_eq!(
        inventory["storage"].as_array().unwrap().len(),
        usize::from(storage.is_some())
    );
    let loader = inventory["elf_interpreter"].as_str().unwrap();
    assert_eq!(loader, "/lib64/ld-linux-x86-64.so.2");
    let mut cmd = Command::new("bwrap");
    cmd.args(["--die-with-parent", "--unshare-all"]);
    if share_network {
        cmd.arg("--share-net");
    }
    cmd.args([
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
    if let Some(storage) = storage {
        let flag = if inventory["storage"][0]["access"]
            .as_array()
            .unwrap()
            .contains(&json!("atomic_replace"))
        {
            "--bind"
        } else {
            "--ro-bind"
        };
        cmd.arg(flag).arg(storage).arg("/data");
    }
    if let Some(transcripts) = transcripts {
        cmd.arg("--bind").arg(transcripts).arg("/transcripts");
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
