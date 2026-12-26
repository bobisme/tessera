use std::{collections::BTreeSet, path::Path, process::Command};

/// Inspect the finished binary without running it or loading its libraries.
pub(crate) fn report(
    binary: &Path,
    destination: &Path,
    components: &BTreeSet<&str>,
    numerical_policy: Option<&str>,
    profile: Option<&str>,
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
    let replace = components.contains("directory_atomic_replacement");
    let access = [("read", read), ("atomic_replace", replace)];
    let mut storage = directory(&access);
    if components.contains("sqlite_journal") {
        storage.push(serde_json::json!({
            "provider": "sqlite",
            "binding": "--journal=PATH",
            "access": ["read", "write"],
            "writer": "exclusive",
            "journal_mode": "delete",
            "synchronous": "extra",
            "requires": "private writable local directory with SQLite locking and durable sync",
        }));
    }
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
    if let Some(profile) = profile {
        report["profile"] = profile.into();
        if components.contains("standalone_simulation_replay") {
            report["transcripts"] = serde_json::json!({
                "read": "--replay FILE",
                "create": (profile == "simulation").then_some("--record FILE"),
            });
        }
    }
    if components.contains("loopback_network") {
        report["network"] = network();
    }
    serde_json::to_string_pretty(&report).map_err(|error| format!("dependency inventory: {error}"))
}

/// The `storage` of a program with these kinds of access to files. Both backends
/// use the same directory provider.
pub(crate) fn directory(access: &[(&str, bool)]) -> Vec<serde_json::Value> {
    let access = access.iter().filter(|(_, used)| *used);
    let access: Vec<_> = access.map(|&(name, _)| name).collect();
    if access.is_empty() {
        return Vec::new();
    }
    let mut grants = Vec::new();
    if access.contains(&"read") {
        grants.push("--read=KEY");
    }
    if access.iter().any(|&name| name != "read") {
        grants.push("--write=KEY");
    }
    let filesystems: &[_] = if access.contains(&"atomic_replace") {
        &["ext-family", "XFS", "Btrfs"]
    } else {
        &[]
    };
    vec![serde_json::json!({
        "provider": "directory",
        "binding": "--fs-root=DIR",
        "access": access,
        "grants": format!("exact keys: {}", grants.join(" and ")),
        "kernel": "Linux 5.6, with procfs at /proc before 7.2",
        "atomic_replacement_filesystems": filesystems,
    })]
}

/// The `network` of a program that uses it. Both backends use the same
/// transport and grants.
pub(crate) fn network() -> serde_json::Value {
    serde_json::json!({
        "provider": "loopback",
        "binding": "--network",
        "transports": ["tcp", "http/1.x"],
        "resolution": "numeric addresses and explicit static loopback host mappings",
        "grants": ["--net-listen=ADDR", "--net-connect=SCHEME,HOST,ADDR", "--net-resolve=HOST,PORT"],
    })
}
