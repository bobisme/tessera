//! Only explicit fetch/update operations invoke Git. Read regular blobs from
//! the object database, bypassing checkout filters, hooks and submodules.
use super::Package;
use super::{package::GitIdentity, permissions};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Write,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Default)]
pub struct Fetch {
    pub offline: bool,
    pub locked: bool,
    pub update: Option<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Lock {
    format: u32,
    packages: BTreeMap<String, Record>,
    git: BTreeMap<String, Pin>,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Record {
    name: String,
    version: Option<String>,
    edition: String,
    dependencies: BTreeMap<String, String>,
    /// The effects that the code of a git package names, and those of the
    /// version that an update replaced. Only for what a refusal says: neither
    /// allows anything, and a lock without them is as good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    needs: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    needed_before: Option<BTreeSet<String>>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Pin {
    url: String,
    selector: String,
    commit: String,
    content: String,
}

pub(super) struct Resolution {
    root: PathBuf,
    options: Option<Fetch>,
    old: Option<Lock>,
    next: Lock,
    // Checkout boundaries follow nested local edges, including diamonds.
    checkouts: BTreeMap<PathBuf, (PathBuf, String, bool)>,
    // Match edges through a parent revision change by their old checkout root.
    predecessors: BTreeMap<PathBuf, String>,
    updated: bool,
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

impl Resolution {
    pub(super) fn observation_git(&self) -> BTreeMap<PathBuf, GitIdentity> {
        self.checkouts
            .iter()
            .map(|(root, (base, id, local))| {
                let (origin, commit) = id.rsplit_once(':').expect("git checkout identity");
                let identity = GitIdentity {
                    // A file:// fixture contains a host path. Its logical
                    // package route and exact revision identify it instead.
                    origin: (!local).then(|| origin.to_owned()),
                    commit: commit.to_owned(),
                    subtree: root.strip_prefix(base).unwrap().to_owned(),
                };
                (root.clone(), identity)
            })
            .collect()
    }

    pub fn new(root: &Path, options: Option<Fetch>) -> Result<Self, String> {
        let file = root.join("tessera.lock");
        let old = if file.try_exists().map_err(io)? {
            let lock: Lock = serde_json::from_slice(&fs::read(&file).map_err(io)?)
                .map_err(|e| format!("{}: {e}", file.display()))?;
            if lock.format != 1 {
                return Err("unsupported tessera.lock format".into());
            }
            Some(lock)
        } else {
            None
        };
        Ok(Self {
            root: root.into(),
            options,
            old,
            next: Lock {
                format: 1,
                packages: BTreeMap::new(),
                git: BTreeMap::new(),
            },
            checkouts: BTreeMap::new(),
            predecessors: BTreeMap::new(),
            updated: false,
        })
    }

    fn previous_identity(&self, path: &Path) -> String {
        if let Some((base, _, _)) = self.checkouts.get(path)
            && let Some(id) = self.predecessors.get(base)
        {
            return format!("{id}/{}", path.strip_prefix(base).unwrap().display());
        }
        self.identity(path)
    }

    fn identity(&self, path: &Path) -> String {
        if let Some((base, id, _)) = self.checkouts.get(path) {
            return format!("{id}/{}", path.strip_prefix(base).unwrap().display());
        }
        relative_path(&self.root, path).display().to_string()
    }

    pub fn local(&mut self, parent: &Path, path: &Path) -> Result<PathBuf, String> {
        // Git snapshots contain no symlinks. Check lexical containment before
        // probing the filesystem, including for a missing target.
        if let Some((base, _, _)) = self.checkouts.get(parent) {
            let mut depth = parent.strip_prefix(base).unwrap().components().count();
            for component in path.components() {
                match component {
                    Component::Normal(_) => depth += 1,
                    Component::CurDir => {}
                    Component::ParentDir if depth > 0 => depth -= 1,
                    _ => return Err("path dependency escapes Git checkout".into()),
                }
            }
        }
        let child = parent
            .join(path)
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(boundary) = self.checkouts.get(parent) {
            if !child.starts_with(&boundary.0) {
                return Err("path dependency escapes Git checkout".into());
            }
            self.checkouts.insert(child.clone(), boundary.clone());
        }
        Ok(child)
    }

    pub fn git(
        &mut self,
        parent: &Path,
        alias: &str,
        url: &str,
        selector: &str,
    ) -> Result<PathBuf, String> {
        let local = url.starts_with("file:///");
        let https = url
            .strip_prefix("https://")
            .is_some_and(|s| !s.starts_with('/') && !s.is_empty());
        if (!https && !local)
            || url.contains(['@', '?', '#', '\\'])
            || url.chars().any(char::is_whitespace)
            || local && self.checkouts.get(parent).is_some_and(|c| !c.2)
        {
            return Err(
                "expected HTTPS Git URL without credentials or an explicit local file:/// fixture"
                    .into(),
            );
        }
        if selector.ends_with('/')
            || selector.contains([':', '*', '?', '[', '\\'])
            || selector.contains("..")
            || selector.chars().any(char::is_whitespace)
        {
            return Err("invalid Git selector".into());
        }
        let key = format!("{}:{alias}", self.identity(parent));
        let update = parent == self.root
            && self.options.as_ref().and_then(|o| o.update.as_deref()) == Some(alias);
        self.updated |= update;
        let old_key = format!("{}:{alias}", self.previous_identity(parent));
        let old_pin = self
            .old
            .as_ref()
            .and_then(|l| l.git.get(&key).or_else(|| l.git.get(&old_key)));
        let previous = old_pin.filter(|p| p.url == url && p.selector == selector && !update);
        if previous.is_none() && self.options.as_ref().is_none_or(|o| o.locked) {
            return Err(
                "missing or stale tessera.lock; run tessera fetch (no fetch attempted)".into(),
            );
        }
        let cache = env::var_os("TESSERA_CACHE")
            .map(PathBuf::from)
            .or_else(|| env::var_os("XDG_CACHE_HOME").map(|p| PathBuf::from(p).join("tessera")))
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache/tessera")))
            .ok_or("set TESSERA_CACHE to a cache directory")?
            .join("git");
        let source = blake3::hash(url.as_bytes()).to_hex();
        let dest = |commit: &str| cache.join(format!("{source}-{commit}"));
        if let Some(p) = previous
            && !valid_commit(&p.commit)
        {
            return Err("invalid locked Git commit".into());
        }
        let pin = if let Some(p) = previous
            && dest(&p.commit).try_exists().map_err(io)?
        {
            p.clone()
        } else {
            let reference = previous.map_or(selector, |p| p.commit.as_str());
            if self.options.as_ref().is_none_or(|o| o.offline) {
                return Err(format!(
                    "missing cached Git revision {reference}; run tessera fetch"
                ));
            }
            fs::create_dir_all(&cache).map_err(io)?;
            let temp = tempfile::tempdir_in(&cache).map_err(io)?;
            let repo = temp.path();
            git(repo, &["init", "--bare", "--template="])?;
            git(
                repo,
                &[
                    "fetch",
                    "--no-tags",
                    "--no-recurse-submodules",
                    "--",
                    url,
                    reference,
                ],
            )?;
            let commit = String::from_utf8(git(
                repo,
                &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
            )?)
            .map_err(|e| e.to_string())?
            .trim()
            .to_owned();
            if !valid_commit(&commit) || valid_commit(reference) && reference != commit {
                return Err("Git revision mismatch".into());
            }
            let tree = repo.join("snapshot");
            fs::create_dir(&tree).map_err(io)?;
            extract(repo, &commit, &tree)?;
            let content = digest(&tree)?;
            if previous.is_some_and(|p| p.content != content) {
                return Err("locked Git content mismatch".into());
            }
            let path = dest(&commit);
            if let Err(e) = fs::rename(&tree, &path)
                && !path.is_dir()
            {
                return Err(io(e));
            }
            Pin {
                url: url.into(),
                selector: selector.into(),
                commit,
                content,
            }
        };
        let path = dest(&pin.commit);
        if digest(&path)? != pin.content {
            return Err(format!(
                "modified Git cache at {}; remove it and run tessera fetch",
                path.display()
            ));
        }
        let path = path.canonicalize().map_err(io)?;
        if let Some(old) = old_pin.filter(|p| p.url == url && valid_commit(&p.commit)) {
            self.predecessors
                .entry(path.clone())
                .or_insert_with(|| format!("git:{source}:{}", old.commit));
        }
        self.checkouts.insert(
            path.clone(),
            (path.clone(), format!("git:{source}:{}", pin.commit), local),
        );
        self.next.git.insert(key, pin);
        Ok(path)
    }

    /// What the lock knows of the effects of a package, now and before.
    fn known_needs(&self, path: &Path) -> [Option<BTreeSet<String>>; 2] {
        // A folder can change without a fetch, a commit can not.
        let old = self.old.as_ref().filter(|_| self.is_pinned(path));
        let record = |identity: &str| old.and_then(|lock| lock.packages.get(identity));
        if let Some(same) = record(&self.identity(path)) {
            return [same.needs.clone(), same.needed_before.clone()];
        }
        let replaced = record(&self.previous_identity(path));
        [None, replaced.and_then(|replaced| replaced.needs.clone())]
    }

    fn is_pinned(&self, path: &Path) -> bool {
        self.checkouts.contains_key(path)
    }

    pub fn finish(
        mut self,
        packages: &mut BTreeMap<PathBuf, Package>,
    ) -> Result<Vec<String>, String> {
        if self.options.as_ref().is_some_and(|o| o.update.is_some()) && !self.updated {
            return Err("update expects a direct Git dependency alias".into());
        }
        if self.next.git.is_empty() && self.old.is_none() {
            return Ok(vec![]);
        }
        let writes = self.options.as_ref().is_some_and(|o| !o.locked);
        let mut before = vec![];
        for (path, p) in &*packages {
            let [mut needs, needed_before] = self.known_needs(path);
            if writes && needs.is_none() && self.is_pinned(path) {
                needs = permissions::needs(packages, path);
            }
            before.push((path.clone(), needed_before.clone()));
            self.next.packages.insert(
                self.identity(path),
                Record {
                    name: p.name.clone(),
                    version: p.version.clone(),
                    edition: p.edition.clone(),
                    dependencies: p
                        .dependencies
                        .iter()
                        .map(|(k, v)| (k.clone(), self.identity(v)))
                        .collect(),
                    needs,
                    needed_before,
                },
            );
        }
        for (path, before) in before {
            packages.get_mut(&path).unwrap().needed_before = before;
        }
        if self.old.as_ref() == Some(&self.next) {
            return Ok(vec![]);
        }
        if self.options.as_ref().is_none_or(|o| o.locked) {
            return Err("stale tessera.lock; run tessera fetch".into());
        }
        let mut changes = vec![];
        let mut remaining = self.old.as_ref().map(|l| l.git.clone()).unwrap_or_default();
        for (path, p) in &*packages {
            for alias in p.dependencies.keys() {
                let key = format!("{}:{alias}", self.identity(path));
                let Some(pin) = self.next.git.get(&key) else {
                    continue;
                };
                let old = remaining.remove(&key).or_else(|| {
                    remaining.remove(&format!("{}:{alias}", self.previous_identity(path)))
                });
                let label = format!("{}:{alias}", p.name);
                match old {
                    None => changes.push(format!("added {label} {}", pin.commit)),
                    Some(old) if old != *pin => {
                        changes.push(format!("updated {label} {} -> {}", old.commit, pin.commit))
                    }
                    _ => {}
                }
            }
        }
        for (key, pin) in remaining {
            changes.push(format!("removed {key} {}", pin.commit));
        }
        changes.sort();
        let mut temp = tempfile::NamedTempFile::new_in(&self.root).map_err(io)?;
        serde_json::to_writer_pretty(&mut temp, &self.next).map_err(|e| e.to_string())?;
        writeln!(temp).map_err(io)?;
        temp.as_file().sync_all().map_err(io)?;
        temp.persist(self.root.join("tessera.lock"))
            .map_err(|e| e.to_string())?;
        Ok(changes)
    }
}

pub(super) fn relative_path(root: &Path, path: &Path) -> PathBuf {
    let shared = root
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::from(".");
    for _ in root.components().skip(shared) {
        relative.push("..");
    }
    relative.extend(path.components().skip(shared));
    relative
}

fn valid_commit(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn git(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env(
            "GIT_ALLOW_PROTOCOL",
            if args.iter().any(|a| a.starts_with("file:///")) {
                "file"
            } else {
                "https"
            },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "fetch.fsckObjects=true",
        ])
        .args(args)
        .output()
        .map_err(io)?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn extract(repo: &Path, commit: &str, tree: &Path) -> Result<(), String> {
    let listing = git(repo, &["ls-tree", "-rz", commit])?;
    for item in listing.split(|&b| b == 0).filter(|i| !i.is_empty()) {
        let (meta, name) = std::str::from_utf8(item)
            .map_err(|e| e.to_string())?
            .split_once('\t')
            .ok_or("invalid Git tree")?;
        let path = Path::new(name);
        // A package without its permissions could allow its own packages nothing.
        let kept = [super::package::MANIFEST, super::permissions::FILE];
        if path
            .file_name()
            .is_none_or(|name| kept.iter().all(|kept| name != *kept))
            && path.extension().is_none_or(|e| e != "tes")
        {
            continue;
        }
        let [mode, "blob", oid] = meta.split_whitespace().collect::<Vec<_>>()[..] else {
            return Err("expected a regular Git blob".into());
        };
        if !matches!(mode, "100644" | "100755")
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err("expected a regular file inside the checkout".into());
        }
        let file = tree.join(path);
        fs::create_dir_all(file.parent().unwrap()).map_err(io)?;
        fs::write(file, git(repo, &["cat-file", "blob", oid])?).map_err(io)?;
    }
    Ok(())
}

fn digest(root: &Path) -> Result<String, String> {
    fn visit(dir: &Path, h: &mut blake3::Hasher) -> Result<(), String> {
        if !dir.symlink_metadata().map_err(io)?.is_dir() {
            return Err("expected Git cache directory".into());
        }
        let mut entries = fs::read_dir(dir)
            .map_err(io)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io)?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let kind = entry.file_type().map_err(io)?;
            h.update(entry.file_name().as_encoded_bytes()).update(&[0]);
            if kind.is_dir() {
                h.update(b"d");
                visit(&entry.path(), h)?;
            } else if kind.is_file() {
                h.update(b"f")
                    .update(blake3::hash(&fs::read(entry.path()).map_err(io)?).as_bytes());
            } else {
                return Err("unexpected non-regular Git cache entry".into());
            }
        }
        h.update(&[0]);
        Ok(())
    }
    let mut h = blake3::Hasher::new();
    visit(root, &mut h)?;
    Ok(h.finalize().to_hex().to_string())
}
