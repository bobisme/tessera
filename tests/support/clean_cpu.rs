//! Release tests for trusted, locally built x86-64 glibc binaries.
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, process::Command};

const LOADER: &str = "/lib64/ld-linux-x86-64.so.2";
const LIBRARIES: &[&str] = &[
    "libc.so.6",
    "libm.so.6",
    "libgcc_s.so.1",
    "ld-linux-x86-64.so.2",
];

#[derive(Debug)]
pub struct Elf {
    pub interpreter: String,
    pub libraries: BTreeSet<String>,
}

pub fn inspect(binary: &Path) -> Result<Elf, String> {
    let output = Command::new("readelf")
        .env("LC_ALL", "C")
        .args(["-Whlds", "--demangle", "--"])
        .arg(binary)
        .output()
        .map_err(|error| format!("readelf: {error}"))?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(format!(
            "readelf: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let headers = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    if !headers.contains("Advanced Micro Devices X86-64") {
        return Err("expected an x86-64 ELF executable".into());
    }
    for forbidden in [
        "(RPATH)",
        "(RUNPATH)",
        "(AUDIT)",
        "(DEPAUDIT)",
        "(FILTER)",
        "(AUXILIARY)",
        "tessera::",
    ] {
        if headers.contains(forbidden) {
            return Err(format!(
                "unexpected ELF search path or runtime symbol: {forbidden}"
            ));
        }
    }
    let mut interpreters = headers
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("[Requesting program interpreter: ")
        })
        .filter_map(|line| line.strip_suffix(']'));
    let interpreter = interpreters.next().filter(|path| *path == LOADER);
    if interpreter.is_none() || interpreters.next().is_some() {
        return Err(format!("expected one ELF interpreter at {LOADER}"));
    }
    let libraries = headers
        .lines()
        .filter_map(|line| line.split_once("(NEEDED)"))
        .map(|(_, entry)| {
            entry
                .trim()
                .strip_prefix("Shared library: [")
                .and_then(|entry| entry.strip_suffix(']'))
                .filter(|name| LIBRARIES.contains(name))
                .map(str::to_owned)
                .ok_or_else(|| format!("unexpected ELF dependency: {entry}"))
        })
        .collect::<Result<_, _>>()?;
    Ok(Elf {
        interpreter: LOADER.into(),
        libraries,
    })
}

pub fn verify(binary: &Path, inventory: &Value) -> Result<Elf, String> {
    if inventory["external_services"] != json!([]) {
        return Err("expected no external services".into());
    }
    // Rust builds are made for this processor, the others for all.
    let target_cpu = if inventory["runtime_components"] == json!(["cpu-core-v1"]) {
        "x86-64-baseline"
    } else {
        "native"
    };
    if inventory["version"] != 1
        || inventory["target"] != "cpu"
        || inventory["os"] != "linux"
        || inventory["arch"] != "x86_64"
        || inventory["target_cpu"] != target_cpu
    {
        return Err("expected the version 1 Linux x86-64 CPU inventory".into());
    }
    let elf = inspect(binary)?;
    if inventory["elf_interpreter"] != elf.interpreter {
        return Err("ELF interpreter differs from the inventory".into());
    }
    let declared = inventory["system_libraries"]
        .as_array()
        .ok_or("expected an array of declared ELF dependencies")?;
    if declared.len() != elf.libraries.len()
        || elf
            .libraries
            .iter()
            .any(|name| !declared.contains(&json!(name)))
    {
        return Err(format!(
            "ELF dependencies differ from the inventory: {:?}",
            elf.libraries
        ));
    }
    Ok(elf)
}

/// Start with an empty filesystem and a private network. Only the binary,
/// loader and explicitly listed libraries are available, even by absolute path.
#[allow(dead_code)] // Used by native_deployment; native_ordered mounts data.
pub fn command(binary: &Path, inventory: &Value) -> Command {
    namespace(binary, inventory, None, false, None, None)
}

#[allow(dead_code)] // Directory deployments in native_ordered.
pub fn command_with_storage(binary: &Path, inventory: &Value, storage: &Path) -> Command {
    namespace(binary, inventory, Some(storage), false, None, None)
}

#[allow(dead_code)] // Negative controls in native_deployment.
pub fn command_without(binary: &Path, inventory: &Value, omitted: &str) -> Command {
    namespace(binary, inventory, None, false, Some(omitted), None)
}

#[allow(dead_code)] // Private HTTP peer in native_tasks.
pub fn command_with_loopback_peer(binary: &Path, inventory: &Value) -> Command {
    namespace(binary, inventory, None, true, None, None)
}

#[allow(dead_code)] // Used by native_simulation_profiles.
pub fn command_with_transcripts(binary: &Path, inventory: &Value, transcripts: &Path) -> Command {
    namespace(binary, inventory, None, false, None, Some(transcripts))
}

fn namespace(
    binary: &Path,
    inventory: &Value,
    storage: Option<&Path>,
    private_loopback_peer: bool,
    omitted: Option<&str>,
    transcripts: Option<&Path>,
) -> Command {
    let elf =
        verify(binary, inventory).unwrap_or_else(|error| panic!("{}: {error}", binary.display()));
    assert_eq!(
        inventory["storage"].as_array().unwrap().len(),
        usize::from(storage.is_some())
    );
    let mut cmd = Command::new("bwrap");
    cmd.args(["--die-with-parent", "--unshare-all"]);
    if private_loopback_peer {
        assert_eq!(inventory["network"]["provider"], "loopback");
        let devices = std::fs::read_to_string("/proc/net/dev").unwrap();
        let interfaces: Vec<_> = devices
            .lines()
            .skip(2)
            .map(|line| line.split_once(':').unwrap().0.trim())
            .collect();
        assert_eq!(interfaces, ["lo"], "expected the test's private network");
        cmd.arg("--share-net");
    }
    cmd.args(["--clearenv", "--setenv", "LD_LIBRARY_PATH", "/runtime"]);
    if omitted != Some(elf.interpreter.as_str()) {
        cmd.args(["--ro-bind", &elf.interpreter, &elf.interpreter]);
    }
    for name in elf.libraries {
        if omitted == Some(name.as_str()) {
            continue;
        }
        let host = [
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib64",
            "/usr/lib",
            "/lib/x86_64-linux-gnu",
            "/lib64",
        ]
        .iter()
        .map(|dir| Path::new(dir).join(&name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("missing host library {name}"));
        cmd.arg("--ro-bind")
            .arg(host)
            .arg(format!("/runtime/{name}"));
    }
    if let Some(storage) = storage {
        let binding = &inventory["storage"][0];
        let flag = if binding["provider"] == "sqlite" {
            assert_eq!(binding["binding"], "--journal=PATH");
            assert_eq!(binding["access"], json!(["read", "write"]));
            "--bind"
        } else {
            assert_eq!(binding["provider"], "directory");
            assert_eq!(binding["binding"], "--fs-root=DIR");
            match &binding["access"] {
                access if *access == json!(["read"]) => "--ro-bind",
                access
                    if *access == json!(["atomic_replace"])
                        || *access == json!(["read", "atomic_replace"]) =>
                {
                    "--bind"
                }
                access => panic!("unexpected directory access: {access}"),
            }
        };
        cmd.arg(flag).arg(storage).arg("/data");
    }
    if let Some(transcripts) = transcripts {
        assert!(inventory.get("network").is_none());
        assert_eq!(inventory["transcripts"]["read"], "--replay FILE");
        let flag = match inventory["profile"].as_str() {
            Some("simulation") => {
                assert_eq!(inventory["transcripts"]["create"], "--record FILE");
                "--bind"
            }
            Some("replay") => {
                assert_eq!(inventory["transcripts"]["create"], Value::Null);
                "--ro-bind"
            }
            profile => panic!("unexpected transcript profile: {profile:?}"),
        };
        cmd.arg(flag).arg(transcripts).arg("/transcripts");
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
