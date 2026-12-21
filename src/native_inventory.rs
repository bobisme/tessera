use std::{collections::BTreeSet, path::Path, process::Command};

/// Inspect the finished binary without running it or loading its libraries.
pub(crate) fn report(
    binary: &Path,
    destination: &Path,
    components: &BTreeSet<&str>,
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
    serde_json::to_string_pretty(&serde_json::json!({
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
        "storage": [],
    }))
    .map_err(|error| format!("dependency inventory: {error}"))
}
