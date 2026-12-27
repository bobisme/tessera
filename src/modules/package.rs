//! Local package identity is the canonical directory, never the dependency
//! alias or declared name. Only explicit dependency edges may cross roots.
use super::{
    EffectGrants,
    git::{Fetch, Resolution},
    identifier,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) const MANIFEST: &str = "tessera.toml";

#[derive(Clone, Debug, Serialize)]
pub struct Workspace {
    #[serde(skip)]
    pub lock_changes: Vec<String>,
    pub entry: PathBuf,
    pub root: PathBuf,
    pub packages: BTreeMap<PathBuf, Package>,
    #[serde(skip)]
    pub(crate) observation_git: BTreeMap<PathBuf, GitIdentity>,
}

#[derive(Clone, Debug)]
pub(crate) struct GitIdentity {
    pub(crate) origin: Option<String>,
    pub(crate) commit: String,
    pub(crate) subtree: PathBuf,
}

#[derive(Clone, Debug, Serialize)]
pub struct Package {
    pub name: String,
    pub version: Option<String>,
    pub edition: String,
    pub source: PathBuf,
    pub library: Option<PathBuf>,
    pub main: Option<PathBuf>,
    pub dependencies: BTreeMap<String, PathBuf>,
    #[serde(skip)]
    pub(crate) grants: Option<EffectGrants>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    package: Metadata,
    #[serde(default)]
    dependencies: BTreeMap<String, Dependency>,
    grants: Option<EffectGrants>,
    build: Option<BuildSettings>,
}

/// How `tessera build` builds this package when no option says so.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct BuildSettings {
    pub backend: Option<BuildBackend>,
    /// Whether a native program goes on when an Int leaves 64 bits.
    pub large_int: Option<bool>,
}

/// The names that `--backend` takes.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BuildBackend {
    Rust,
    Cranelift,
    Llvm,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    name: String,
    version: String,
    edition: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    path: Option<String>,
    git: Option<String>,
    branch: Option<String>,
    tag: Option<String>,
    rev: Option<String>,
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn owner(path: &Path) -> Result<Option<&Path>, String> {
    for dir in path.ancestors() {
        if exists(&dir.join(MANIFEST))? {
            return Ok(Some(dir));
        }
    }
    Ok(None)
}

/// Source grammar is independent of manifest, lock and evidence formats.
pub fn supported_edition(requested: &str) -> Result<&'static str, String> {
    match requested {
        super::EDITION => Ok(super::EDITION),
        _ => Err(format!(
            "unsupported edition '{requested}' (supported: {})",
            super::EDITION
        )),
    }
}

/// Editors and source-only commands need the owner's grammar even when
/// dependencies are unavailable. Never traverse or fetch dependencies here.
pub fn source_edition(file: &Path, requested: Option<&str>) -> Result<&'static str, String> {
    if file.starts_with(super::stdlib::root()) {
        return Ok(super::stdlib::EDITION);
    }
    if file != Path::new("-") {
        let real = canonical(file)?;
        let dir = if real.is_dir() {
            &real
        } else {
            real.parent().ok_or("missing parent directory")?
        };
        if let Some(root) = owner(dir)? {
            let manifest = root.join(MANIFEST);
            let metadata = read_manifest(root, &manifest)
                .map_err(|e| format!("{}: {e}", manifest.display()))?
                .package;
            if requested.is_some() {
                return Err(format!(
                    "{}: --edition is for standalone sources; set the package edition in {}",
                    file.display(),
                    manifest.display()
                ));
            }
            return supported_edition(metadata.edition.as_deref().unwrap_or(super::EDITION));
        }
    }
    supported_edition(requested.unwrap_or(super::EDITION))
}

pub fn standalone_source_id(edition: &str, source: &str) -> blake3::Hash {
    let mut hash = blake3::Hasher::new_derive_key("tessera standalone source v1");
    hash.update(&(edition.len() as u64).to_le_bytes());
    hash.update(edition.as_bytes());
    hash.update(source.as_bytes());
    hash.finalize()
}

pub(super) fn source_file(root: &Path, src: &Path, path: &Path) -> Result<Option<PathBuf>, String> {
    if !exists(path)? {
        return Ok(None);
    }
    let real = canonical(path)?;
    let owning = owner(real.parent().unwrap_or(&real))?;
    if !real.starts_with(src) || owning.is_some_and(|dir| dir != root) {
        return Err(format!(
            "{} escapes package {}",
            path.display(),
            root.display()
        ));
    }
    if !real.is_file() || real.extension().is_none_or(|s| s != "tes") {
        return Err(format!("{}: expected a .tes file", path.display()));
    }
    for candidate in [path, real.as_path()] {
        if let Ok(relative) = candidate.strip_prefix(src)
            && (relative.starts_with("std") || relative == Path::new("std.tes"))
        {
            return Err(format!(
                "{}: reserved root module 'std'",
                candidate.display()
            ));
        }
    }
    Ok(Some(real))
}

fn valid_name(name: &str) -> bool {
    identifier(name)
        && !matches!(
            name,
            "self"
                | "super"
                | "package"
                | "std"
                | "use"
                | "pub"
                | "as"
                | "spec"
                | "requires"
                | "ensures"
        )
}

impl Workspace {
    /// Whether the entry belongs to a package with a manifest.
    pub(crate) fn packaged(&self) -> bool {
        self.packages[&self.root].version.is_some()
    }

    pub(crate) fn standalone(entry: PathBuf, root: PathBuf) -> Self {
        let package = Package {
            name: "standalone".into(),
            version: None,
            edition: super::EDITION.into(),
            source: root.clone(),
            library: None,
            main: None,
            dependencies: BTreeMap::new(),
            grants: None,
        };
        Self {
            lock_changes: vec![],
            entry,
            root: root.clone(),
            packages: BTreeMap::from([(root, package)]),
            observation_git: BTreeMap::new(),
        }
    }

    pub fn owns_file(input: &Path) -> Result<bool, String> {
        let file = canonical(input)?;
        let owning = owner(file.parent().ok_or("missing parent directory")?)?;
        if owning.is_none() {
            validate_standalone_name(&file)?;
        }
        Ok(owning.is_some())
    }
    /// The `[build]` table of the package that has this source. It is empty if the
    /// manifest cannot be read, which loading the package then reports.
    pub fn build_settings(input: &Path) -> BuildSettings {
        let read = || {
            let path = canonical(input).ok()?;
            let folder = if path.is_dir() {
                &*path
            } else {
                path.parent()?
            };
            let root = owner(folder).ok()??;
            read_manifest(root, &root.join(MANIFEST)).ok()?.build
        };
        read().unwrap_or_default()
    }

    pub fn discover(input: impl AsRef<Path>) -> Result<Self, String> {
        Self::resolve(input.as_ref(), None, false, false)
    }

    pub(super) fn discover_observed(input: &Path) -> Result<Self, String> {
        Self::resolve(input, None, false, true)
    }

    pub(super) fn discover_for_tests(input: &Path) -> Result<Self, String> {
        Self::resolve(input, None, true, false)
    }

    pub(super) fn discover_for_migration(input: &Path) -> Result<Self, String> {
        Self::resolve(input, None, true, true)
    }

    pub fn fetch(input: impl AsRef<Path>, options: Fetch) -> Result<Self, String> {
        Self::resolve(input.as_ref(), Some(options), false, false)
    }

    fn resolve(
        input: &Path,
        options: Option<Fetch>,
        tests: bool,
        observe: bool,
    ) -> Result<Self, String> {
        if let Some(workspace) = Self::standard_library(input) {
            return Ok(workspace);
        }
        let path = canonical(input)?;
        let dir = if path.is_dir() {
            path.as_path()
        } else {
            path.parent().ok_or("missing parent directory")?
        };
        let Some(root) = owner(dir)? else {
            if options.is_some() {
                return Err("fetch requires tessera.toml".into());
            }
            if !path.is_file() || path.extension().is_none_or(|x| x != "tes") {
                return Err(format!(
                    "{}: expected a .tes file or a package with {MANIFEST}",
                    input.display()
                ));
            }
            validate_standalone_name(&path)?;
            return Ok(Self::standalone(path.clone(), dir.to_owned()));
        };
        let mut packages = BTreeMap::new();
        let mut resolution = Resolution::new(root, options)?;
        load(root, &mut packages, &mut vec![], &mut resolution)?;
        let package = &packages[root];
        let entry = if tests && path.is_file() && path.starts_with(root.join("tests")) {
            source_file(root, &root.join("tests"), &path)?.ok_or("missing test source file")?
        } else if path.is_dir() || path == root.join(MANIFEST) {
            package
                .main
                .as_ref()
                .or(package.library.as_ref())
                .ok_or_else(|| format!("{}: expected src/main.tes or src/lib.tes", root.display()))?
                .clone()
        } else {
            source_file(root, &package.source, &path)?.ok_or("missing source file")?
        };
        let observation_git = if observe {
            resolution.observation_git()
        } else {
            BTreeMap::new()
        };
        let lock_changes = resolution.finish(&packages)?;
        Ok(Self {
            lock_changes,
            entry,
            root: root.to_owned(),
            packages,
            observation_git,
        })
    }
}

impl Workspace {
    /// The toolchain package with one of its own modules as the entry, so
    /// an editor can check a standard library source.
    fn standard_library(entry: &Path) -> Option<Self> {
        super::stdlib::source(entry)?;
        let root = super::stdlib::root().to_owned();
        Some(Self {
            lock_changes: vec![],
            entry: entry.to_owned(),
            root: root.clone(),
            packages: BTreeMap::from([(root, super::stdlib::package())]),
            observation_git: BTreeMap::new(),
        })
    }
}

fn validate_standalone_name(file: &Path) -> Result<(), String> {
    if file.file_name().is_some_and(|name| name == "std.tes") {
        return Err(format!("{}: reserved root module 'std'", file.display()));
    }
    Ok(())
}

fn load(
    root: &Path,
    packages: &mut BTreeMap<PathBuf, Package>,
    stack: &mut Vec<PathBuf>,
    resolution: &mut Resolution,
) -> Result<(), String> {
    if packages.contains_key(root) {
        return Ok(());
    }
    if let Some(index) = stack.iter().position(|p| p == root) {
        let chain = stack[index..]
            .iter()
            .map(PathBuf::as_path)
            .chain([root])
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(" → ");
        return Err(format!("package dependency cycle: {chain}"));
    }
    stack.push(root.to_owned());
    let file = root.join(MANIFEST);
    let manifest = read_manifest(root, &file).map_err(|e| format!("{}: {e}", file.display()))?;
    let source = canonical(&root.join("src"))?;
    if !source.is_dir()
        || !source.starts_with(root)
        || source.starts_with(root.join("tests"))
        || owner(&source)? != Some(root)
    {
        return Err(format!(
            "{}: src must be a directory within the package",
            root.display()
        ));
    }
    let library = source_file(root, &source, &source.join("lib.tes"))?;
    let main = source_file(root, &source, &source.join("main.tes"))?;
    if library.is_some() && library == main {
        return Err(format!(
            "{}: main and library resolve to the same file",
            root.display()
        ));
    }
    let mut dependencies = BTreeMap::new();
    for (alias, dep) in manifest.dependencies {
        let child = dep
            .resolve(root, &alias, resolution)
            .map_err(|e| format!("{}: dependency {alias}: {e}", file.display()))?;
        load(&child, packages, stack, resolution)
            .map_err(|e| format!("{}: dependency {alias}: {e}", file.display()))?;
        if packages[&child].library.is_none() {
            return Err(format!(
                "{}: dependency {alias} at {} has no src/lib.tes",
                file.display(),
                child.display()
            ));
        }
        dependencies.insert(alias, child);
    }
    let Metadata {
        name,
        version,
        edition,
    } = manifest.package;
    packages.insert(
        root.to_owned(),
        Package {
            name,
            version: Some(version),
            edition: edition.unwrap_or_else(|| super::EDITION.into()),
            source,
            library,
            main,
            dependencies,
            grants: manifest.grants,
        },
    );
    stack.pop();
    Ok(())
}

fn read_manifest(root: &Path, file: &Path) -> Result<Manifest, String> {
    if canonical(file)?.parent() != Some(root) || !file.is_file() {
        return Err("expected a manifest file within the package".into());
    }
    let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
    let manifest: Manifest = toml::from_str(&text).map_err(|e| e.to_string())?;
    let meta = &manifest.package;
    if !valid_name(&meta.name) {
        return Err(format!("invalid package name '{}'", meta.name));
    }
    semver::Version::parse(&meta.version).map_err(|e| format!("invalid package version: {e}"))?;
    if let Some(edition) = &meta.edition {
        supported_edition(edition)?;
    }
    Ok(manifest)
}

/// Preflight an isolated, regular-file-only checkout before invoking any
/// resolver. Every dependency must be a local path inside the same snapshot.
pub fn validate_review_packages(snapshot: &Path, root: &Path) -> Result<(), String> {
    use std::{collections::BTreeSet, path::Component};

    let mut seen = BTreeSet::new();
    let mut pending = vec![root.to_owned()];
    while let Some(package) = pending.pop() {
        if !seen.insert(package.clone()) {
            continue;
        }
        let file = package.join(MANIFEST);
        let manifest = read_manifest(&package, &file)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        for (alias, dep) in manifest.dependencies {
            let invalid = || {
                format!(
                    "{}: dependency {alias} must stay inside the Git snapshot",
                    file.display()
                )
            };
            let path = dep
                .path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .ok_or_else(invalid)?;
            if dep.git.is_some() || dep.branch.is_some() || dep.tag.is_some() || dep.rev.is_some() {
                return Err(invalid());
            }
            let mut child = package.clone();
            for component in Path::new(path).components() {
                match component {
                    Component::Normal(part) => child.push(part),
                    Component::CurDir => {}
                    Component::ParentDir if child != snapshot => {
                        child.pop();
                    }
                    _ => return Err(invalid()),
                }
            }
            pending.push(child);
        }
    }
    Ok(())
}

impl Dependency {
    fn resolve(
        &self,
        root: &Path,
        alias: &str,
        resolution: &mut Resolution,
    ) -> Result<PathBuf, String> {
        if !valid_name(alias) {
            return Err(format!("invalid dependency alias '{alias}'"));
        }
        let selectors = [&self.branch, &self.tag, &self.rev]
            .iter()
            .filter(|v| v.is_some())
            .count();
        match (&self.path, &self.git, selectors) {
            (Some(path), None, 0) if !path.trim().is_empty() => {
                resolution.local(root, Path::new(path))
            }
            (None, Some(url), 0 | 1) => {
                let selector = match (&self.branch, &self.tag, &self.rev) {
                    (Some(b), _, _) => format!("refs/heads/{b}"),
                    (_, Some(t), _) => format!("refs/tags/{t}"),
                    (_, _, Some(r))
                        if matches!(r.len(), 40 | 64)
                            && r.bytes().all(|c| c.is_ascii_hexdigit()) =>
                    {
                        r.to_ascii_lowercase()
                    }
                    (_, _, Some(_)) => return Err("rev requires a full Git commit ID".into()),
                    _ => "HEAD".into(),
                };
                resolution.git(root, alias, url, &selector)
            }
            _ => Err(format!(
                "invalid dependency {alias}: expected path or git with at most one of branch, tag, rev"
            )),
        }
    }
}
