//! Packaging contract for prebuilt CPU objects.
//! A digest detects accidental corruption; it does not authenticate a package.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const MANIFEST: &str = "runtime-manifest.json";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub target: String,
    pub features: BTreeSet<String>,
    pub abi: String,
    pub toolchain: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub identity: Identity,
    /// Logical component name to object filename, already staged in the package.
    pub components: BTreeMap<String, String>,
    /// Per-component host requirements, checked against the consumer.
    #[serde(default)]
    pub component_requirements: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    pub component_dependencies: BTreeMap<String, BTreeSet<String>>,
    /// Programs that a build runs or finishes: name to staged filename.
    #[serde(default)]
    pub tools: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub identity: Identity,
    pub components: BTreeSet<String>,
    #[serde(default)]
    pub available_system_requirements: BTreeSet<String>,
    /// The exact SHA-256 of each tool a build may use.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Object {
    file: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    identity: Identity,
    components: BTreeMap<String, Object>,
    #[serde(default)]
    component_requirements: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    component_dependencies: BTreeMap<String, BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    tools: BTreeMap<String, Object>,
}

const ET_REL: u16 = 1;
const ET_DYN: u16 = 3;

fn label(value: &str, name: &str) -> Result<(), String> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(format!("{name} must be a nonempty printable identity"));
    }
    Ok(())
}

fn identity(identity: &Identity) -> Result<(), String> {
    label(&identity.target, "target")?;
    label(&identity.abi, "ABI version")?;
    label(&identity.toolchain, "toolchain identity")?;
    if identity.target != "x86_64-unknown-linux-gnu" {
        return Err(format!("unsupported runtime target {:?}", identity.target));
    }
    for feature in &identity.features {
        label(feature, "feature")?;
    }
    Ok(())
}

fn object_file(root: &Path, name: &str) -> Result<(u64, String), String> {
    if !single_filename(name) || !name.ends_with(".o") {
        return Err(format!(
            "component file {name:?} must be a single .o filename"
        ));
    }
    elf_file(root, name, ET_REL, "ELF relocatable object")
}

fn single_filename(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
}

/// A program is a position-independent executable that its owner may run.
fn tool_file(root: &Path, name: &str) -> Result<(u64, String), String> {
    if !single_filename(name) {
        return Err(format!("tool file {name:?} must be a single filename"));
    }
    let found = elf_file(root, name, ET_DYN, "position-independent ELF executable")?;
    // Files have no modes in the browser build of the website.
    #[cfg(not(target_os = "wasi"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(root.join(name))
            .map_err(|e| format!("tool {name:?}: {e}"))?
            .permissions()
            .mode();
        if mode & 0o100 == 0 {
            return Err(format!("tool {name:?} is not executable"));
        }
    }
    Ok(found)
}

/// Size and SHA-256 of a regular x86-64 ELF file of one type.
fn elf_file(root: &Path, name: &str, kind: u16, expected: &str) -> Result<(u64, String), String> {
    let path = root.join(name);
    let metadata = fs::symlink_metadata(&path)
        .map_err(|e| format!("component {name:?} missing or unreadable: {e}"))?;
    if !metadata.file_type().is_file() {
        return Err(format!(
            "component {name:?} must be a regular file, not a symlink"
        ));
    }
    let mut file = File::open(&path).map_err(|e| format!("component {name:?}: {e}"))?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 16384];
    let mut header = Vec::new();
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("component {name:?}: {e}"))?;
        if n == 0 {
            break;
        }
        if header.len() < 20 {
            let take = (20 - header.len()).min(n);
            header.extend_from_slice(&buf[..take]);
        }
        size = size
            .checked_add(n as u64)
            .ok_or("component size overflow")?;
        hasher.update(&buf[..n]);
    }
    if size == 0 {
        return Err(format!("component {name:?} is empty"));
    }
    if header.len() < 20
        || &header[..4] != b"\x7fELF"
        || header[4] != 2
        || header[5] != 1
        || header[6] != 1
        || u16::from_le_bytes([header[16], header[17]]) != kind
        || u16::from_le_bytes([header[18], header[19]]) != 62
    {
        return Err(format!(
            "component {name:?} is not a little-endian x86-64 {expected}"
        ));
    }
    Ok((size, format!("{:x}", hasher.finalize())))
}

/// Create a manifest for staged objects; never overwrite an existing manifest.
pub fn create(root: &Path, spec: Spec) -> Result<(), String> {
    identity(&spec.identity)?;
    if spec.components.is_empty() {
        return Err("at least one runtime component is required".into());
    }
    for (name, requirements) in &spec.component_requirements {
        if !spec.components.contains_key(name) {
            return Err(format!("requirements name missing component {name:?}"));
        }
        for requirement in requirements {
            label(requirement, "system requirement")?;
        }
    }
    for (name, dependencies) in &spec.component_dependencies {
        if !spec.components.contains_key(name) {
            return Err(format!("dependencies name missing component {name:?}"));
        }
        for dependency in dependencies {
            if name == dependency || !spec.components.contains_key(dependency) {
                return Err(format!(
                    "component {name:?} has invalid dependency {dependency:?}"
                ));
            }
        }
    }
    let mut files = BTreeSet::new();
    let mut components = BTreeMap::new();
    for (name, file) in spec.components {
        label(&name, "component name")?;
        if !files.insert(file.clone()) {
            return Err(format!("duplicate component file {file:?}"));
        }
        let (bytes, sha256) = object_file(root, &file)?;
        components.insert(
            name,
            Object {
                file,
                bytes,
                sha256,
            },
        );
    }
    let mut tools = BTreeMap::new();
    for (name, file) in spec.tools {
        label(&name, "tool name")?;
        if !files.insert(file.clone()) {
            return Err(format!("duplicate package file {file:?}"));
        }
        let (bytes, sha256) = tool_file(root, &file)?;
        let object = Object {
            file,
            bytes,
            sha256,
        };
        tools.insert(name, object);
    }
    let manifest = Manifest {
        schema: 1,
        identity: spec.identity,
        components,
        component_requirements: spec.component_requirements,
        component_dependencies: spec.component_dependencies,
        tools,
    };
    let content = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    let path = root.join(MANIFEST);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    file.write_all(&content)
        .and_then(|_| file.write_all(b"\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(())
}

/// Check exact identity, required components, and all manifest object bytes.
pub fn verify(root: &Path, expected: &Requirement) -> Result<(), String> {
    verified_components(root, expected).map(|_| ())
}

/// Check one tool against the package and the requirement, and return its path.
/// Tools are large, so only a build that runs one pays for reading it.
#[allow(dead_code)] // Package writers include this module but run no tools.
pub fn verified_tool(root: &Path, expected: &Requirement, name: &str) -> Result<PathBuf, String> {
    let manifest = matching_manifest(root, expected)?;
    let (Some(object), Some(pinned)) = (manifest.tools.get(name), expected.tools.get(name)) else {
        return Err(format!(
            "tool {name:?} is not in both the runtime package and its requirement"
        ));
    };
    let (bytes, sha256) = tool_file(root, &object.file)?;
    if &sha256 != pinned || bytes != object.bytes || sha256 != object.sha256 {
        return Err(format!(
            "tool {name:?} ({:?}) is not the one this package requires: size or SHA-256 differs",
            object.file
        ));
    }
    Ok(root.join(&object.file))
}

/// Check that this file is the program with this SHA-256, and executable.
#[allow(dead_code)] // Package writers include this module but run nothing.
pub fn check_program(path: &Path, sha256: &str) -> Result<(), String> {
    let path = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (Some(root), Some(name)) = (
        path.parent(),
        path.file_name().and_then(|name| name.to_str()),
    ) else {
        return Err("it has no readable name".into());
    };
    if tool_file(root, name)?.1 != sha256 {
        return Err("its SHA-256 differs".into());
    }
    Ok(())
}

/// Read one tool that a build uses as data, and check exactly those bytes.
#[allow(dead_code)] // Package writers include this module but link nothing.
pub fn verified_bytes(root: &Path, expected: &Requirement, name: &str) -> Result<Vec<u8>, String> {
    let manifest = matching_manifest(root, expected)?;
    let (Some(object), Some(pinned)) = (manifest.tools.get(name), expected.tools.get(name)) else {
        return Err(format!(
            "{name:?} is not in both the runtime package and its requirement"
        ));
    };
    if !single_filename(&object.file) {
        return Err(format!("file {:?} must be a single filename", object.file));
    }
    let path = root.join(&object.file);
    let data = fs::read(&path).map_err(|e| format!("read {name:?} ({:?}): {e}", object.file))?;
    let sha256 = format!("{:x}", Sha256::digest(&data));
    if &sha256 != pinned || data.len() as u64 != object.bytes || sha256 != object.sha256 {
        return Err(format!(
            "{name:?} ({:?}) is not the one this package requires: size or SHA-256 differs",
            object.file
        ));
    }
    Ok(data)
}

/// Read the manifest and require the exact identity.
fn matching_manifest(root: &Path, expected: &Requirement) -> Result<Manifest, String> {
    identity(&expected.identity)?;
    let path = root.join(MANIFEST);
    let bytes = fs::read(&path).map_err(|e| {
        format!(
            "runtime manifest {} missing or unreadable: {e}",
            path.display()
        )
    })?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid runtime manifest {}: {e}", path.display()))?;
    if manifest.schema != 1 {
        return Err(format!(
            "unsupported runtime manifest schema {}",
            manifest.schema
        ));
    }
    identity(&manifest.identity)?;
    for (name, actual, want) in [
        (
            "target",
            &manifest.identity.target,
            &expected.identity.target,
        ),
        (
            "ABI version",
            &manifest.identity.abi,
            &expected.identity.abi,
        ),
        (
            "toolchain identity",
            &manifest.identity.toolchain,
            &expected.identity.toolchain,
        ),
    ] {
        if actual != want {
            return Err(format!(
                "runtime {name} mismatch: package {actual:?}, required {want:?}"
            ));
        }
    }
    if manifest.identity.features != expected.identity.features {
        return Err(format!(
            "runtime features mismatch: package {:?}, required {:?}",
            manifest.identity.features, expected.identity.features
        ));
    }
    Ok(manifest)
}

/// Validate every component and return the paths of the selected ones.
/// The trusted installation must remain immutable until the caller is done.
/// Tools are not read; see [`verified_tool`].
pub fn verified_components(root: &Path, expected: &Requirement) -> Result<Vec<PathBuf>, String> {
    let manifest = matching_manifest(root, expected)?;
    if manifest.components.is_empty() {
        return Err("runtime manifest has no components".into());
    }
    for (name, requirements) in &manifest.component_requirements {
        if !manifest.components.contains_key(name) {
            return Err(format!("requirements name missing component {name:?}"));
        }
        for requirement in requirements {
            label(requirement, "system requirement")?;
            if !expected.available_system_requirements.contains(requirement) {
                return Err(format!(
                    "component {name:?} requires unavailable system requirement {requirement:?}"
                ));
            }
        }
    }
    for (name, dependencies) in &manifest.component_dependencies {
        if !manifest.components.contains_key(name) {
            return Err(format!("dependencies name missing component {name:?}"));
        }
        for dependency in dependencies {
            if name == dependency || !manifest.components.contains_key(dependency) {
                return Err(format!(
                    "component {name:?} has invalid dependency {dependency:?}"
                ));
            }
            if expected.components.contains(name) && !expected.components.contains(dependency) {
                return Err(format!(
                    "component {name:?} requires selected component {dependency:?}"
                ));
            }
        }
    }
    for name in &expected.components {
        if !manifest.components.contains_key(name) {
            return Err(format!("required runtime component {name:?} is missing"));
        }
    }
    let mut files = BTreeSet::new();
    let mut selected = Vec::new();
    for (name, object) in manifest.components {
        label(&name, "component name")?;
        if !files.insert(object.file.clone()) {
            return Err(format!("duplicate component file {:?}", object.file));
        }
        let (bytes, sha256) = object_file(root, &object.file)?;
        if bytes != object.bytes || sha256 != object.sha256 {
            return Err(format!(
                "runtime component {name:?} ({:?}) is corrupted: size or SHA-256 differs",
                object.file
            ));
        }
        if expected.components.contains(&name) {
            selected.push(root.join(&object.file));
        }
    }
    Ok(selected)
}
