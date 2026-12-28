//! What a package may do outside of the program that uses it (bn-x8x8z).
//!
//! An effect belongs to the package in whose code the name of the operation
//! stands, whoever calls it and however the function travels. So this follows
//! names, after resolution, and no values: nothing outside happens without an
//! operation of the standard library, and some code has to name it. That may
//! ask for a permission for a call that never happens, but misses none.
//!
//! The package that uses another one decides, in its `tessera.permissions.toml`.
use super::{
    ChannelOp, CryptoOp, HostOp, NetworkOp, Package, ProcessOp, Project, Reference, Target,
    Workspace, link::host_op, resolve::location, stdlib,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
};

pub(super) const FILE: &str = "tessera.permissions.toml";
const FS: [&str; 3] = ["fs.read", "fs.write", "fs.remove"];

/// The names in the file, as in `uses`, with what a refusal says.
const NAMES: [(&str, &str); 11] = [
    ("args", "read the arguments of the program"),
    ("env", "read variables of the environment"),
    ("stdin", "read the standard input"),
    ("stdout", "print"),
    ("stderr", "print to the error output"),
    ("fs.read", "read files"),
    ("fs.write", "write files"),
    ("fs.remove", "remove files"),
    ("net", "use the network"),
    ("time", "use the clock"),
    ("random", "use random numbers of the system"),
];

/// What each package of `[dependencies]` may do.
pub(crate) type Permissions = BTreeMap<String, BTreeSet<&'static str>>;

/// The permission that an operation needs. One that only uses what somebody
/// else has opened needs none, and neither do tasks, which stay inside.
fn needed(op: HostOp) -> Option<&'static str> {
    match op {
        HostOp::ReadText
        | HostOp::TryReadText
        | HostOp::ReadBytes
        | HostOp::TryReadBytes
        | HostOp::WithFile
        | HostOp::StreamFile
        | HostOp::Channel(ChannelOp::OpenFile) => Some("fs.read"),
        HostOp::WriteText
        | HostOp::TryWriteText
        | HostOp::Rename
        | HostOp::TryRename
        | HostOp::ReplaceFileAtomic => Some("fs.write"),
        HostOp::Print | HostOp::TryPrint | HostOp::PrintOrFail => Some("stdout"),
        HostOp::PrintError => Some("stderr"),
        HostOp::ReadStdinText | HostOp::ReadStdinBytes => Some("stdin"),
        HostOp::SystemSeed => Some("random"),
        HostOp::Crypto(CryptoOp::SecureBytes | CryptoOp::GenerateSigningKey) => Some("random"),
        HostOp::Time(op) => op.capability().map(|_| "time"),
        HostOp::Process(ProcessOp::Args) => Some("args"),
        HostOp::Process(ProcessOp::EnvGet) => Some("env"),
        HostOp::Network(
            NetworkOp::Resolve | NetworkOp::Connect | NetworkOp::Listen | NetworkOp::HttpGet,
        ) => Some("net"),
        // With an open file, connection or reply that was handed over.
        HostOp::ReadUpTo
        | HostOp::Channel(_)
        | HostOp::Network(_)
        // No effect outside of the program.
        | HostOp::Task(_)
        | HostOp::Crypto(_)
        | HostOp::Process(_) => None,
    }
}

/// Read the file of a package, if there is one.
pub(super) fn read(
    root: &Path,
    dependencies: &BTreeMap<String, PathBuf>,
) -> Result<Permissions, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Entry {
        uses: Vec<String>,
    }
    let file = root.join(FILE);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    let wrong = |why: String| format!("{}: {why}", file.display());
    let entries: BTreeMap<String, Entry> =
        toml::from_str(&text).map_err(|error| wrong(error.to_string()))?;
    let mut permissions = Permissions::new();
    for (alias, entry) in entries {
        if !dependencies.contains_key(&alias) {
            return Err(wrong(format!(
                "'{alias}' is not one of the [dependencies] in tessera.toml"
            )));
        }
        let allowed = permissions.entry(alias).or_default();
        for name in entry.uses {
            if name == "fs" {
                allowed.extend(FS);
            } else if let Some((name, _)) = NAMES.iter().find(|(known, _)| *known == name) {
                allowed.insert(*name);
            } else {
                let known: Vec<_> = NAMES.iter().map(|(name, _)| *name).collect();
                let known = known.join(", ");
                return Err(wrong(format!(
                    "unknown permission '{name}'; there are {known} and fs, for the three of files"
                )));
            }
        }
    }
    Ok(permissions)
}

/// A name in the code of a definition.
#[derive(Clone)]
struct Step {
    from: Target,
    site: super::Fragment,
}

/// The effects that some code names, each with the names that lead there.
type Named = BTreeMap<&'static str, Vec<Step>>;

struct Search<'a> {
    project: &'a Project,
    library: BTreeMap<Target, BTreeSet<&'static str>>,
}

impl<'a> Search<'a> {
    fn references(&self, target: &Target) -> &[Reference] {
        let name = target.definition.as_deref().unwrap_or_default();
        let file = self.project.files.get(&target.module);
        file.and_then(|file| file.references.get(name))
            .map_or(&[], Vec::as_slice)
    }

    fn package(&self, module: &Path) -> &'a Path {
        self.project.package_of(module)
    }

    /// The effects inside of a function of the library.
    fn library(&mut self, target: &Target) -> BTreeSet<&'static str> {
        if let Some(known) = self.library.get(target) {
            return known.clone();
        }
        let reached = self.project.reachable(target);
        let found: BTreeSet<_> = reached
            .iter()
            .filter_map(host_op)
            .filter_map(needed)
            .collect();
        self.library.insert(target.clone(), found.clone());
        found
    }

    /// What the code of packages names that `start` reaches, `start` included.
    fn named(&mut self, start: &Target) -> Named {
        let mut found = Named::new();
        let mut seen = BTreeSet::from([start.clone()]);
        let mut work = VecDeque::from([(start.clone(), vec![])]);
        while let Some((target, path)) = work.pop_front() {
            for reference in self.references(&target).to_vec() {
                let mut path = path.clone();
                path.push(Step {
                    from: target.clone(),
                    site: reference.site.clone(),
                });
                if stdlib::is_root(self.package(&reference.target.module)) {
                    for effect in self.library(&reference.target) {
                        found.entry(effect).or_insert_with(|| path.clone());
                    }
                } else if seen.insert(reference.target.clone()) {
                    work.push_back((reference.target, path));
                }
            }
        }
        found
    }

    /// The packages that a name comes through, the nearest first, and the one
    /// that it leads to.
    fn chain(&self, owner: &Path, reference: &Reference) -> Vec<PathBuf> {
        let mut chain = vec![];
        let last = self.package(&reference.target.module);
        for package in reference.through.iter().map(PathBuf::as_path).chain([last]) {
            let before = chain.last().map_or(owner, PathBuf::as_path);
            if package != before && !stdlib::is_root(package) {
                chain.push(package.to_owned());
            }
        }
        chain
    }
}

/// The effects that the code of a package names or passes on, with the packages
/// that it uses. It may be more than somebody reaches, but never less. Nothing
/// if the package can not be read, which whoever uses it hears then.
pub(super) fn needs(
    packages: &BTreeMap<PathBuf, Package>,
    package: &Path,
) -> Option<BTreeSet<String>> {
    let workspace = Workspace {
        lock_changes: vec![],
        entry: packages[package].library.clone()?,
        root: package.to_owned(),
        packages: packages.clone(),
        observation_git: BTreeMap::new(),
    };
    let project = Project::from_overlays(workspace, BTreeMap::new()).ok()?;
    let mut search = Search {
        project: &project,
        library: BTreeMap::new(),
    };
    let mut found = BTreeSet::new();
    let own = project
        .files
        .values()
        .filter(|f| !stdlib::is_root(&f.package_root));
    for file in own {
        let named = file.references.values().flatten().map(|r| &r.target);
        let passed_on = file.bindings.values().filter(|binding| binding.public);
        for target in named.chain(passed_on.map(|binding| &binding.target)) {
            if !stdlib::is_root(search.package(&target.module)) {
                continue;
            }
            if target.definition.is_some() {
                found.extend(search.library(target));
                continue;
            }
            // A whole module.
            let module = project.files.get(&target.module);
            for name in module.into_iter().flat_map(|m| m.references.keys()) {
                found.extend(search.library(&Target {
                    module: target.module.clone(),
                    definition: Some(name.clone()),
                }));
            }
        }
    }
    Some(found.into_iter().map(str::to_owned).collect())
}

/// One package that needs more than the one that uses it allows.
struct Refusal {
    first: Step,
    missing: Named,
    some_allowed: bool,
}

impl Project {
    /// Refuse a package that names an effect it is not allowed, in code that the
    /// definitions in `reached` lead to. `case` holds the names in a test.
    pub(super) fn check_permissions<'a>(
        &self,
        reached: impl IntoIterator<Item = &'a Target>,
        case: Option<(&Path, &[Reference])>,
    ) -> Result<(), String> {
        self.refused_permissions(reached, case, &mut BTreeMap::new())
    }

    /// Check every function of the package that is being checked. Gives notes
    /// on what its file allows and no package needs, as far as they reach.
    pub fn check_own_permissions(&self) -> Result<Vec<String>, String> {
        let root = &self.workspace.root;
        let mut used = BTreeMap::new();
        self.refused_permissions(&self.own_functions(), None, &mut used)?;
        let package = &self.workspace.packages[root];
        let mut notes = vec![];
        for (alias, allowed) in &package.permissions {
            let used = used.get(&(root.clone(), package.dependencies[alias].clone()));
            for name in allowed {
                // `fs` stands for three; one of them in use is enough.
                let group: &[&str] = if FS.contains(name) && FS.iter().all(|n| allowed.contains(n))
                {
                    &FS
                } else {
                    std::slice::from_ref(name)
                };
                if !used.is_some_and(|used: &BTreeSet<_>| group.iter().any(|n| used.contains(n))) {
                    let name = if group.len() > 1 { "fs" } else { name };
                    let note = format!("{FILE} allows {alias} {name}, which it does not use here");
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                }
            }
        }
        Ok(notes)
    }

    fn own_functions(&self) -> Vec<Target> {
        let own = self.files.iter();
        let own = own.filter(|(_, file)| file.package_root == self.workspace.root);
        own.flat_map(|(module, file)| {
            file.references.keys().map(|name| Target {
                module: module.clone(),
                definition: Some(name.clone()),
            })
        })
        .collect()
    }

    fn refused_permissions<'a>(
        &self,
        reached: impl IntoIterator<Item = &'a Target>,
        case: Option<(&Path, &[Reference])>,
        used: &mut BTreeMap<(PathBuf, PathBuf), BTreeSet<&'static str>>,
    ) -> Result<(), String> {
        if self
            .workspace
            .packages
            .keys()
            .filter(|root| !stdlib::is_root(root))
            .count()
            < 2
        {
            return Ok(());
        }
        let mut search = Search {
            project: self,
            library: BTreeMap::new(),
        };
        let mut named: BTreeMap<Target, Named> = BTreeMap::new();
        let mut refused: BTreeMap<(PathBuf, PathBuf), Refusal> = BTreeMap::new();
        let mut names: Vec<(Target, Reference)> = vec![];
        for target in reached {
            if !stdlib::is_root(search.package(&target.module)) {
                let references = search.references(target).iter().cloned();
                names.extend(references.map(|reference| (target.clone(), reference)));
            }
        }
        if let Some((file, references)) = case {
            let from = Target {
                module: file.to_owned(),
                definition: Some("the test".into()),
            };
            names.extend(references.iter().map(|r| (from.clone(), r.clone())));
        }
        for (from, reference) in names {
            let owner = search.package(&from.module).to_owned();
            let chain = search.chain(&owner, &reference);
            if chain.is_empty() {
                continue;
            }
            let first = Step {
                from,
                site: reference.site.clone(),
            };
            let effects: Named = if stdlib::is_root(search.package(&reference.target.module)) {
                let effects = search.library(&reference.target);
                effects.into_iter().map(|effect| (effect, vec![])).collect()
            } else if let Some(known) = named.get(&reference.target) {
                known.clone()
            } else {
                let found = search.named(&reference.target);
                named.insert(reference.target.clone(), found.clone());
                found
            };
            let users = std::iter::once(&owner).chain(&chain);
            for (user, package) in users.zip(&chain) {
                let allowed = self.workspace.packages[user].allows(package);
                let edge = (user.clone(), package.clone());
                used.entry(edge.clone()).or_default().extend(effects.keys());
                for (&effect, path) in &effects {
                    if !allowed.contains(effect) {
                        let refusal = refused.entry(edge.clone()).or_insert_with(|| Refusal {
                            first: first.clone(),
                            missing: Named::new(),
                            some_allowed: !allowed.is_empty(),
                        });
                        let whole = std::iter::once(&first).chain(path).cloned();
                        let known = refusal.missing.entry(effect);
                        known.or_insert_with(|| whole.collect());
                    }
                }
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        // The one that the package being checked can decide about comes first.
        let own = |edge: &(PathBuf, PathBuf)| edge.0 != self.workspace.root;
        let mut refused: Vec<_> = refused.iter().collect();
        refused.sort_by_key(|(edge, _)| own(edge));
        let texts = refused.into_iter().map(|(edge, r)| self.refusal(edge, r));
        Err(texts.collect::<Vec<_>>().join("\n"))
    }

    fn refusal(&self, (user, package): &(PathBuf, PathBuf), refusal: &Refusal) -> String {
        let packages = &self.workspace.packages;
        let used = &packages[package];
        let version = used
            .version
            .as_deref()
            .map_or_else(String::new, |v| format!(" {v}"));
        let missing: Vec<_> = refusal.missing.keys().copied().collect();
        let wants = say(&missing, "and");
        let mut new = missing.clone();
        new.retain(|effect| {
            used.needed_before
                .as_ref()
                .is_some_and(|b| !b.contains(*effect))
        });
        let before = if new.is_empty() {
            String::new()
        } else if new.len() == missing.len() {
            " The version before it did not.".into()
        } else {
            format!(" The version before it did not {}.", say(&new, "or"))
        };
        let also = if refusal.some_allowed {
            "also wants"
        } else {
            "wants"
        };
        let first = &refusal.first;
        let mut text = format!(
            "{}: {}{version} {also} to {wants}.{before}",
            location(&first.from.module, &first.site),
            used.name
        );
        let mut shown = BTreeSet::new();
        for path in refusal.missing.values() {
            for step in path {
                let line = format!(
                    "\n  {} uses {}\n    at {}",
                    self.shown(&step.from),
                    step.site.text,
                    location(&step.from.module, &step.site)
                );
                if shown.insert(line.clone()) {
                    text.push_str(&line);
                }
            }
        }
        text.push_str(&if *user == self.workspace.root {
            format!("\n  Whether to allow this is up to the owner of the project. Ask before you change {FILE}.")
        } else {
            format!(
                "\n  {} uses this package and has to allow it in a {FILE} of its own.",
                packages[user].name
            )
        });
        text
    }

    /// The package of a file. One of tests is no module of the project.
    fn package_of(&self, module: &Path) -> &Path {
        let file = self.files.get(module);
        file.map_or(&self.workspace.root, |file| &file.package_root)
    }

    /// `main`, or `weather.today` for a function of a package.
    fn shown(&self, target: &Target) -> String {
        let name = target.definition.as_deref().unwrap_or_default();
        let root = self.package_of(&target.module);
        if *root == self.workspace.root {
            name.to_owned()
        } else {
            format!("{}.{name}", self.workspace.packages[root].name)
        }
    }
}

/// `print, use the clock and use the network`.
fn say(effects: &[&str], last_word: &str) -> String {
    let said: Vec<_> = effects.iter().map(|effect| says(effect)).collect();
    match said.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, others)) => format!("{} {last_word} {last}", others.join(", ")),
        None => String::new(),
    }
}

fn says(effect: &str) -> &'static str {
    let mut names = NAMES.iter();
    names
        .find(|(name, _)| *name == effect)
        .map_or("", |(_, says)| says)
}

impl Package {
    /// What this package lets another one do, under each name that it has here.
    fn allows(&self, package: &Path) -> BTreeSet<&'static str> {
        let aliases = self
            .dependencies
            .iter()
            .filter(|(_, root)| *root == package);
        aliases
            .filter_map(|(alias, _)| self.permissions.get(alias))
            .flatten()
            .copied()
            .collect()
    }
}

/// Packages that a name comes through, for [`Reference::through`].
pub(super) fn passed_on(
    files: &BTreeMap<PathBuf, super::Resolved>,
    modules: &[&Path],
    own: &Path,
) -> Vec<PathBuf> {
    let mut packages: Vec<PathBuf> = vec![];
    for module in modules {
        let Some(file) = files.get(*module) else {
            continue;
        };
        let root = &file.package_root;
        if root != own && !stdlib::is_root(root) && packages.last() != Some(root) {
            packages.push(root.clone());
        }
    }
    packages
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Operations with a capability that need no permission, and why.
    const FREE: &[&str] = &[
        "readUpTo",
        "readFile", // An open file.
        "accept",
        "read",
        "write",
        "close",
        "receive",
        "respond", // A connection.
        "joinUntil",
        "receiveUntil",
        "drainUntil",
        "bothUntil",
        "mapConcurrentUntil", // Tasks.
    ];

    /// Each operation of the library is allowed by a name or has a reason not to.
    #[test]
    fn every_operation_of_the_library_is_decided() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.tes");
        fs::write(&file, "use std.io\nmain(x: Int) → Int ← x\n").unwrap();
        let mut project = Project::load(&file).unwrap();
        project.load_whole_std().unwrap();
        let (mut free, mut seen) = (BTreeSet::new(), 0);
        for (module, file) in &project.files {
            for name in file.references.keys() {
                let target = Target {
                    module: module.clone(),
                    definition: Some(name.clone()),
                };
                let Some(op) = host_op(&target) else { continue };
                seen += 1;
                let outside = op.capability().is_some() || matches!(op, HostOp::StreamFile);
                assert!(outside || needed(op).is_none(), "{name}");
                if outside && needed(op).is_none() {
                    free.insert(name.as_str());
                }
            }
        }
        assert!(seen > 60, "only {seen} operations");
        // Functions written in Tessera have what they name.
        let mut search = Search {
            project: &project,
            library: BTreeMap::new(),
        };
        let mut inside = BTreeSet::new();
        for (module, file) in &project.files {
            for name in file.references.keys() {
                let target = Target {
                    module: module.clone(),
                    definition: Some(name.clone()),
                };
                let public = file.bindings.get(name).is_some_and(|b| b.public);
                if public && host_op(&target).is_none() && !search.library(&target).is_empty() {
                    inside.insert(name.as_str());
                }
            }
        }
        assert_eq!(inside, BTreeSet::from(["every"]));
        assert_eq!(free, FREE.iter().copied().collect());
    }

    /// Ranges and `[..xs, x]` become calls of the library that no code names.
    #[test]
    fn what_the_linker_writes_has_no_effect() {
        let mut project = Project::from_stdin("main(x: Int) → Int ← x\n".into()).unwrap();
        let file = project.workspace.entry.clone();
        project.load_forms(&file, &mut vec![]).unwrap();
        let module = super::super::forms::module();
        let mut search = Search {
            project: &project,
            library: BTreeMap::new(),
        };
        for name in ["range", "rangeThrough", "append", "copied"] {
            let definition = Some(name.to_owned());
            assert!(
                project.files[&module].references.contains_key(name),
                "{name}"
            );
            let target = Target {
                module: module.clone(),
                definition,
            };
            assert!(search.library(&target).is_empty(), "{name}");
        }
    }

    #[test]
    fn each_name_is_a_word_of_the_language_and_says_what_it_is() {
        for (name, says) in NAMES {
            assert!(name.split('.').all(crate::source::identifier) && !says.is_empty());
        }
    }
}
