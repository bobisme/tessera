use std::{collections::BTreeSet, path::Path, process::Command};

/// Inspect the finished binary without running it or loading its libraries.
pub(crate) fn report(
    binary: &Path,
    destination: &Path,
    components: &BTreeSet<&str>,
    numerical_policy: Option<&str>,
) -> Result<String, String> {
    let output = Command::new("readelf")
        .env("LC_ALL", "C")
        .args(["--wide", "--program-headers", "--dynamic", "--"])
        .arg(binary)
        .output()
        .map_err(|error| format!("dependency inventory requires readelf: {error}"))?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(format!(
            "readelf dependency inspection failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let headers =
        std::str::from_utf8(&output.stdout).map_err(|error| format!("readelf: {error}"))?;
    let mut elf_interpreter = None;
    let mut system_libraries = BTreeSet::new();
    for line in headers.lines().map(str::trim) {
        if let Some(path) = line.strip_prefix("[Requesting program interpreter: ") {
            elf_interpreter = Some(path.strip_suffix(']').ok_or("invalid ELF interpreter")?);
        }
        if let Some((_, needed)) = line.split_once("(NEEDED)") {
            let library = needed
                .trim()
                .strip_prefix("Shared library: [")
                .and_then(|value| value.strip_suffix(']'))
                .ok_or("invalid ELF shared library")?;
            system_libraries.insert(library);
        }
    }
    let read = components.contains("directory_bounded_read")
        || components.contains("directory_file_stream");
    let write = components.contains("directory_atomic_replacement");
    let storage = if read || write {
        let mut access = Vec::new();
        if read {
            access.push("read");
        }
        if write {
            access.push("atomic_replace");
        }
        let filesystems: &[_] = if write {
            &["ext-family", "XFS", "Btrfs"]
        } else {
            &[]
        };
        vec![serde_json::json!({
            "provider": "directory",
            "binding": "--fs-root=DIR",
            "access": access,
            "grants": "exact keys: --read=KEY and --write=KEY",
            "kernel": "openat2 with regular-only opens",
            "atomic_replacement_filesystems": filesystems,
        })]
    } else {
        Vec::new()
    };
    let mut report = serde_json::json!({
        "version": 1,
        "artifact": destination,
        "target": "cpu",
        "os": "linux",
        "arch": std::env::consts::ARCH,
        "target_cpu": "native",
        "runtime_components": components,
        "elf_interpreter": elf_interpreter,
        "system_libraries": system_libraries,
        "external_services": [],
        "storage": storage,
    });
    if let Some(policy) = numerical_policy {
        report["numerical_policy"] = policy.into();
        report["checkpoint_transport"] = "json_stdio".into();
    }
    serde_json::to_string_pretty(&report).map_err(|error| format!("dependency inventory: {error}"))
}
