use super::{
    Definition, Fragment, Import, ImportedName, Module, PRELUDE, Selection, TestCase, TestCaseId,
    TestDeclarationId, Workspace, errors::Errors, forms, native, package::source_file, stdlib,
    syntax::parse_production,
};
use crate::language::Language;
use crate::source;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Target {
    pub module: PathBuf,
    /// None denotes a namespace.
    pub definition: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AliasHop {
    pub module: PathBuf,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Binding {
    pub target: Target,
    pub public: bool,
    pub site: Fragment,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) upstream: Vec<AliasHop>,
}

#[derive(Debug, Serialize)]
pub struct Resolved {
    #[serde(skip)]
    pub(crate) snapshot: blake3::Hash,
    #[serde(skip)]
    pub(crate) package_root: PathBuf,
    /// Retain wildcard origins even when the selected module exports nothing.
    #[serde(skip)]
    pub(super) wildcards: Vec<(PathBuf, Fragment)>,
    #[serde(skip)]
    pub confusables: Vec<(crate::names::Span, String)>,
    pub contracts: BTreeMap<String, Vec<super::ContractReference>>,
    pub module: Module,
    pub bindings: BTreeMap<String, Binding>,
    pub references: BTreeMap<String, Vec<Reference>>,
    pub effects: BTreeMap<String, super::EffectSummary>,
    /// Groups of functions that call each other, all known to finish.
    #[serde(skip)]
    pub(super) recursive: Vec<std::collections::BTreeSet<String>>,
    #[serde(skip)]
    pub(super) codecs: BTreeMap<String, super::codec::Schema>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Serialize)]
pub struct Warning {
    pub site: Fragment,
    pub message: String,
}

impl Warning {
    pub fn diagnostic(&self, file: &Path) -> String {
        format!("{}: warning: {}", location(file, &self.site), self.message)
    }
}

pub fn prelude_warnings(text: &str, language: Language) -> Vec<Warning> {
    shadowing(&crate::names::symbols(text, language))
}

/// The first use of a planned type that the program does not declare, with its
/// line and byte column. A program may use these names for types of its own.
fn planned_type(text: &str, declared: impl Fn(&str) -> bool) -> Option<(usize, usize, &str)> {
    if !source::PLANNED.iter().any(|name| text.contains(name)) {
        return None;
    }
    let tokens = source::scan(text).tokens;
    let word = |i: usize| tokens.get(i).map(|token| &text[token.span.clone()]);
    let found = (0..tokens.len()).find(|&i: &usize| {
        let name = word(i).unwrap();
        tokens[i].kind == source::Kind::Name
            && source::PLANNED.contains(&name)
            && !matches!(i.checked_sub(1).and_then(word), Some("." | "Type"))
            && !matches!(word(i + 1), Some("(" | ":" | "."))
            && !declared(name)
    })?;
    let span = tokens[found].span.clone();
    let line_start = text[..span.start].rfind('\n').map_or(0, |at| at + 1);
    let line = text[..span.start].matches('\n').count();
    Some((line, span.start - line_start, &text[span]))
}

fn shadowing(symbols: &[crate::names::Symbol]) -> Vec<Warning> {
    symbols
        .iter()
        .filter(|s| PRELUDE.contains(&s.name.as_str()))
        .map(|s| Warning {
            message: format!(
                "{} '{}' shadows an edition {} prelude name",
                if s.kind == crate::names::Kind::Import {
                    "import"
                } else {
                    "declaration"
                },
                s.name,
                super::EDITION
            ),
            site: Fragment {
                text: s.name.clone(),
                line: s.declaration.line,
                start: s.declaration.start,
                end: s.declaration.end,
            },
        })
        .collect()
}

#[derive(Debug, Serialize, Clone)]
pub struct Reference {
    pub site: Fragment,
    pub target: Target,
    /// Whether the target is a value and not a function.
    #[serde(skip)]
    pub(super) constant: bool,
    /// Other packages that pass the name on with `pub use`, the nearest first.
    #[serde(skip)]
    pub(super) through: Vec<PathBuf>,
    /// How to write a range or a list with `..xs` as a call of the target.
    /// Otherwise the name of the target replaces the site.
    #[serde(skip)]
    pub(super) edits: Vec<super::forms::Edit>,
}

pub(super) struct ReferenceError {
    pub line: usize,
    pub private: bool,
    pub(super) message: String,
}

impl From<ReferenceError> for String {
    fn from(error: ReferenceError) -> Self {
        error.message
    }
}

#[derive(Debug, Serialize)]
pub struct Project {
    #[serde(skip)]
    overlays: BTreeMap<PathBuf, String>,
    #[serde(skip)]
    pub(crate) loaded_sources: Option<BTreeMap<PathBuf, String>>,
    /// Whether only the outcome of loading matters, not what the errors advise.
    #[serde(skip)]
    trial: bool,
    /// Load all of the standard library instead of what is imported.
    #[serde(skip)]
    whole_std: bool,
    pub workspace: Workspace,
    pub files: BTreeMap<PathBuf, Resolved>,
}

pub struct NativeSuite {
    pub project: Project,
    pub cases: Vec<TestCase>,
    pub benches: Vec<TestCase>,
}

pub struct IntegrationSuite(pub(crate) NativeSuite);

impl IntegrationSuite {
    pub fn cases(&self) -> &[TestCase] {
        &self.0.cases
    }
}

pub(super) fn location(file: &Path, at: &Fragment) -> String {
    format!("{}:{}:{}", file.display(), at.line + 1, at.start + 1)
}

impl Resolved {
    // Module imports already form a DAG, so every remaining cycle is local.
    // Traverse even unused definitions, with an explicit stack for long chains.
    pub(super) fn is_recursive(&self, name: &str) -> bool {
        self.recursive.iter().any(|group| group.contains(name))
    }

    pub(super) fn dependency_order(&self) -> Result<Vec<&str>, String> {
        let mut done = std::collections::BTreeSet::new();
        let mut order = Vec::new();
        let file = &self.module.file;
        for root in self.references.keys() {
            if done.contains(root.as_str()) {
                continue;
            }
            let mut active = BTreeMap::new();
            let mut stack = vec![(root.as_str(), 0usize)];
            active.insert(root.as_str(), 0usize);
            while let Some((caller, next)) = stack.last_mut() {
                let Some(edge) = self.references[*caller].get(*next) else {
                    active.remove(*caller);
                    done.insert(*caller);
                    order.push(*caller);
                    stack.pop();
                    continue;
                };
                *next += 1;
                if &edge.target.module != file {
                    continue;
                }
                let callee = edge.target.definition.as_deref().unwrap();
                if done.contains(callee) {
                    continue;
                }
                if let Some(&start) = active.get(callee) {
                    if self.is_recursive(callee) {
                        continue;
                    }
                    let mut cycle = stack[start..]
                        .iter()
                        .map(|(name, index)| {
                            let site = &self.references[*name][index - 1].site;
                            format!("{name} at {}", location(file, site))
                        })
                        .collect::<Vec<_>>();
                    cycle.push(callee.to_owned());
                    let kind = if self
                        .module
                        .definitions
                        .iter()
                        .any(|d| d.name.text == callee && d.type_alias.is_some())
                    {
                        "unguarded type alias cycle"
                    } else {
                        "recursive call cycle"
                    };
                    return Err(format!("{kind}: {}", cycle.join(" → ")));
                }
                active.insert(callee, stack.len());
                stack.push((callee, 0));
            }
        }
        Ok(order)
    }

    fn bind(
        &mut self,
        site: &Fragment,
        public: bool,
        binding: ImportedBinding,
    ) -> Result<(), String> {
        let ImportedBinding { target, upstream } = binding;
        if site.text == "std" {
            return Err(format!(
                "{}: 'std' is reserved for the toolchain namespace; use 'as' to rename an import",
                location(&self.module.file, site)
            ));
        }
        if crate::composite::scalars::is_secret_type_name(&site.text) {
            return Err(format!(
                "{}: '{}' is reserved for classified types",
                location(&self.module.file, site),
                site.text,
            ));
        }
        if let Some(first) = self.bindings.get_mut(&site.text) {
            if first.target == target
                && first.site.line != site.line
                && target.module != self.module.file
            {
                if public && !first.public {
                    first.site = site.clone();
                    first.upstream = upstream;
                    first.public = true;
                }
                return Ok(());
            }
            return Err(format!(
                "{}: duplicate binding '{}'; first at {} ({}), second from {}; use 'as' to rename",
                location(&self.module.file, site),
                site.text,
                location(&self.module.file, &first.site),
                first.target.module.display(),
                target.module.display()
            ));
        }
        self.bindings.insert(
            site.text.clone(),
            Binding {
                target,
                public,
                site: site.clone(),
                upstream,
            },
        );
        Ok(())
    }

    pub fn exported(&self, name: &str) -> Result<&Target, String> {
        match self.bindings.get(name) {
            Some(b) if b.public => Ok(&b.target),
            Some(b) => Err(format!(
                "private name '{name}' declared at {}",
                location(&self.module.file, &b.site)
            )),
            None => Err(format!(
                "no export '{name}' in {}{}",
                self.module.file.display(),
                stdlib::known_as(&self.module.file, name)
                    .map(str::to_owned)
                    .or_else(|| {
                        super::renames::export_hint(name)
                            .filter(|_| stdlib::is_root(&self.package_root))
                    })
                    .unwrap_or_default()
            )),
        }
    }
}

/// Files with their test declarations, by the name of their module, and
/// whether they stand outside the sources of the package.
type Selected = BTreeMap<String, (PathBuf, bool, Vec<super::TestDeclaration>)>;

/// Errors of the names in tests.
#[derive(Default)]
pub struct TestErrors {
    pub found: Vec<String>,
    /// The line that says what `tessera fmt` adds.
    pub formatter: Option<String>,
    /// The files with simulations, and their text.
    pub simulations: Vec<(PathBuf, String)>,
}

struct ImportedBinding {
    target: Target,
    upstream: Vec<AliasHop>,
}

struct SelectionResult {
    /// None if the import failed.
    module: Option<PathBuf>,
    entries: Vec<(Fragment, ImportedBinding)>,
}

impl ImportedBinding {
    fn selected(module: &Path, name: &str, binding: &Binding, prefix: &[AliasHop]) -> Self {
        let mut upstream = prefix.to_vec();
        upstream.push(AliasHop {
            module: module.to_owned(),
            name: name.to_owned(),
        });
        upstream.extend_from_slice(&binding.upstream);
        Self {
            target: binding.target.clone(),
            upstream,
        }
    }
}

impl Project {
    pub fn warnings(&self) -> impl Iterator<Item = (&Path, &Warning)> {
        self.files
            .iter()
            .flat_map(|(file, resolved)| resolved.warnings.iter().map(move |w| (file.as_path(), w)))
    }

    pub fn from_stdin(source: String) -> Result<Self, String> {
        let entry = PathBuf::from("-");
        if !parse_production(&entry, &source)?.imports.is_empty() {
            return Err("Module imports require a file path.".into());
        }
        let workspace = Workspace::standalone(entry.clone(), PathBuf::new());
        Self::from_overlays(workspace, BTreeMap::from([(entry, source)]))
    }

    /// The language of a loaded file.
    pub(crate) fn language(&self, file: &Path) -> Language {
        Language::of(self.files[file].module.edition)
    }

    /// Load a source only to see what it is or how it fails.
    pub(super) fn trial(source: String) -> Result<Self, String> {
        Self::restricted(source, true)
    }

    /// Resolve a single in-memory source without discovering packages or
    /// loading sibling files. Only embedded standard-library imports are valid.
    pub fn from_restricted_source(source: String) -> Result<Self, String> {
        Self::restricted(source, false)
    }

    fn restricted(source: String, trial: bool) -> Result<Self, String> {
        let entry = PathBuf::from("restricted.tes");
        if parse_production(&entry, &source)?
            .imports
            .iter()
            .any(|import| import.path[0].text != "std")
        {
            return Err("restricted source may import only embedded std modules".into());
        }
        let workspace = Workspace::standalone(entry.clone(), PathBuf::new());
        let overlays = BTreeMap::from([(entry.clone(), source)]);
        let mut project = Self {
            whole_std: whole_std(&workspace, &overlays),
            overlays,
            loaded_sources: None,
            trial,
            workspace,
            files: BTreeMap::new(),
        };
        let root = project.workspace.root.clone();
        project.visit(&root, &entry, false, &mut vec![])?;
        Ok(project)
    }

    pub fn check_order(&self) -> Vec<(&PathBuf, &Resolved)> {
        let src = &self.workspace.packages[&self.workspace.root].source;
        // Embedded generic wrappers are checked at their use sites, where the
        // caller chooses the numeric type. They have no standalone Int entry.
        let mut files = self
            .files
            .iter()
            .filter(|(_, resolved)| !stdlib::is_root(&resolved.package_root))
            .collect::<Vec<_>>();
        files.sort_by_cached_key(|(path, _)| match path.strip_prefix(src) {
            Ok(relative) => (
                false,
                logical_name(relative).unwrap_or_else(|_| relative.to_owned()),
            ),
            Err(_) => (true, (*path).clone()),
        });
        files
    }

    /// Resolve `file` again with `text` added at its end.
    pub(super) fn with_appended(&self, file: &Path, text: &str) -> Result<Self, String> {
        let source = match self.overlays.get(file) {
            Some(source) => source.clone(),
            None => fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?,
        };
        let resolved = &self.files[file];
        if blake3::hash(source.as_bytes()) != resolved.snapshot {
            return Err(format!("{}: the file changed", file.display()));
        }
        let mut project = Self {
            overlays: self.overlays.clone(),
            loaded_sources: None,
            trial: false,
            whole_std: self.whole_std,
            workspace: self.workspace.clone(),
            files: BTreeMap::new(),
        };
        project
            .overlays
            .insert(file.into(), format!("{}\n{text}", source.trim_end()));
        project.visit(&resolved.package_root, file, false, &mut vec![])?;
        Ok(project)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::load_edition(path, None)
    }

    pub fn load_edition(path: impl AsRef<Path>, requested: Option<&str>) -> Result<Self, String> {
        Self::load_with_sources(path.as_ref(), requested, false)
    }

    pub(crate) fn load_with_sources(
        path: &Path,
        requested: Option<&str>,
        keep_sources: bool,
    ) -> Result<Self, String> {
        let edition = requested
            .map(|s| super::source_edition(path, Some(s)))
            .transpose()?;
        let mut workspace = if keep_sources {
            Workspace::discover_observed(path)?
        } else {
            Workspace::discover(path)?
        };
        if let Some(edition) = edition {
            let package = workspace.packages.get_mut(&workspace.root).unwrap();
            if package.version.is_some() {
                return Err("--edition is for standalone sources".into());
            }
            package.edition = edition.into();
        }
        Self::resolve_entry(workspace, BTreeMap::new(), keep_sources)
    }

    /// For a package path, prefer the library even when an executable exists.
    pub fn interface(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let mut workspace = Workspace::discover_observed(path)?;
        if (path.is_dir() || path.ends_with("tessera.toml"))
            && let Some(lib) = &workspace.packages[&workspace.root].library
        {
            workspace.entry.clone_from(lib);
        }
        Self::from_workspace(workspace)
    }

    fn from_workspace(workspace: Workspace) -> Result<Self, String> {
        Self::from_overlays(workspace, BTreeMap::new())
    }

    /// Overlay keys use canonical file identities from the workspace.
    pub fn from_overlays(
        workspace: Workspace,
        overlays: BTreeMap<PathBuf, String>,
    ) -> Result<Self, String> {
        Self::resolve_entry(workspace, overlays, false)
    }

    pub(crate) fn resolve_entry(
        workspace: Workspace,
        overlays: BTreeMap<PathBuf, String>,
        keep_sources: bool,
    ) -> Result<Self, String> {
        let mut project = Self {
            whole_std: whole_std(&workspace, &overlays),
            overlays,
            loaded_sources: keep_sources.then(BTreeMap::new),
            trial: false,
            workspace,
            files: BTreeMap::new(),
        };
        let root = project.workspace.root.clone();
        let entry = project.workspace.entry.clone();
        let package = &project.workspace.packages[&root];
        if package.version.is_some()
            && !stdlib::is_root(&root)
            && Some(&entry) != package.library.as_ref()
            && Some(&entry) != package.main.as_ref()
        {
            let relative = entry
                .strip_prefix(&package.source)
                .map_err(|e| e.to_string())?;
            let name = logical_name(relative)?;
            local_file(&root, &package.source, &name)?;
        }
        project.visit(&root, &entry, false, &mut vec![])?;
        Ok(project)
    }

    /// Include every module owned by the selected package. Dependency packages
    /// still expose only the reachable closure of their library interfaces.
    pub fn load_package(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::package_from_overlays(Workspace::discover(path)?, BTreeMap::new())
    }

    /// Is this file among the resolved sources owned by the selected package?
    pub fn owns_source(&self, file: &Path) -> bool {
        self.files
            .get(file)
            .is_some_and(|resolved| resolved.package_root == self.workspace.root)
    }

    /// [`Project::load_package`] with editor buffers in place of disk files,
    /// so every module that might import a name is resolved.
    pub fn package_from_overlays(
        workspace: Workspace,
        overlays: BTreeMap<PathBuf, String>,
    ) -> Result<Self, String> {
        let root = workspace.root.clone();
        let src = &workspace.packages[&root].source;
        let mut modules = BTreeMap::new();
        inventory(&root, src, src, &mut modules, None)?;
        let mut project = Self {
            whole_std: whole_std(&workspace, &overlays),
            workspace,
            files: BTreeMap::new(),
            overlays,
            loaded_sources: None,
            trial: false,
        };
        for file in modules.into_values() {
            project.visit(&root, &file, false, &mut vec![])?;
        }
        Ok(project)
    }

    /// Discover the selected package, including modules outside its entry closure.
    /// A standalone file selects just that file's suite.
    pub fn discover_tests(path: impl AsRef<Path>) -> Result<NativeSuite, String> {
        Self::tests_from_overlays(path.as_ref(), BTreeMap::new())
    }

    /// Discover only the selected package's external integration suite.
    pub fn discover_integration_tests(path: impl AsRef<Path>) -> Result<IntegrationSuite, String> {
        let workspace = Workspace::discover_for_tests(path.as_ref())?;
        if workspace.packages[&workspace.root].version.is_none() {
            return Err("integration tests require a package with tessera.toml".into());
        }
        Self::native_suite_in_workspace(workspace, BTreeMap::new(), false, true)
            .map(IntegrationSuite)
    }

    /// Use canonical editor buffers for both declarations and imported helpers.
    pub fn tests_from_overlays(
        path: &Path,
        overlays: BTreeMap<PathBuf, String>,
    ) -> Result<NativeSuite, String> {
        Self::tests_in_workspace(Workspace::discover_for_tests(path)?, overlays, false)
    }

    pub(super) fn tests_in_workspace(
        workspace: Workspace,
        overlays: BTreeMap<PathBuf, String>,
        keep_sources: bool,
    ) -> Result<NativeSuite, String> {
        Self::native_suite_in_workspace(workspace, overlays, keep_sources, false)
    }

    fn native_suite_in_workspace(
        workspace: Workspace,
        overlays: BTreeMap<PathBuf, String>,
        keep_sources: bool,
        integration: bool,
    ) -> Result<NativeSuite, String> {
        let root = workspace.root.clone();
        let package = &workspace.packages[&root];
        let mut modules = BTreeMap::new();
        let mut external = BTreeMap::new();
        if package.version.is_some() {
            if !integration {
                inventory(&root, &package.source, &package.source, &mut modules, None)?;
            }
            let tests = root.join("tests");
            let integration_dir = tests.join("integration");
            let external_dir = if integration {
                &integration_dir
            } else {
                &tests
            };
            for dir in std::iter::once(&tests).chain(integration.then_some(&integration_dir)) {
                if dir.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
                    return Err(format!(
                        "{}: tests must be an ordinary directory",
                        dir.display()
                    ));
                }
            }
            let contains_suites = external_dir
                .try_exists()
                .map_err(|e| format!("{}: {e}", external_dir.display()))?;
            let manifest = integration_dir.join("tessera.toml");
            let nested_package = integration
                && manifest
                    .try_exists()
                    .map_err(|e| format!("{}: {e}", manifest.display()))?;
            if contains_suites && !nested_package {
                inventory(
                    &root,
                    &tests,
                    external_dir,
                    &mut external,
                    (!integration).then_some(integration_dir.as_path()),
                )?;
            }
        } else {
            modules.insert(
                workspace.entry.file_stem().unwrap().into(),
                workspace.entry.clone(),
            );
        }
        let mut project = Self {
            whole_std: whole_std(&workspace, &overlays),
            workspace,
            files: BTreeMap::new(),
            overlays,
            loaded_sources: keep_sources.then(BTreeMap::new),
            trial: false,
        };
        let mut selected = Selected::new();
        let mut seen = BTreeSet::new();
        for (prefix, inventory) in [("src", modules), ("tests", external)] {
            for (name, file) in inventory {
                if !seen.insert(file.clone()) {
                    return Err(format!(
                        "{}: file belongs to multiple logical test modules",
                        file.display()
                    ));
                }
                let text = match project.overlays.remove(&file) {
                    Some(text) => text,
                    None => {
                        fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?
                    }
                };
                let (_, tests) = native::declarations(&file, &text)?;
                let module = format!("{prefix}/{}", name.display());
                project.overlays.insert(file.clone(), text);
                selected.insert(module, (file, prefix == "tests", tests));
            }
        }
        project.attach_tests(selected, None)
    }

    /// The tests of the files that are loaded, and of a package's `tests`
    /// folder, with the errors of their names. A test with such an error is
    /// left out of the suite.
    pub fn with_tests(mut self, package: bool) -> (NativeSuite, TestErrors) {
        let mut errors = TestErrors::default();
        let mut selected = Selected::new();
        let root = self.workspace.root.clone();
        let mut files: Vec<_> = self
            .files
            .keys()
            .filter(|file| self.owns_source(file))
            .cloned()
            .collect();
        let loaded = files.len();
        if package {
            let tests = root.join("tests");
            let mut external = BTreeMap::new();
            if tests.is_dir() {
                let integration = tests.join("integration");
                match inventory(&root, &tests, &tests, &mut external, Some(&integration)) {
                    Ok(()) => files.extend(external.into_values()),
                    Err(error) => errors.found.push(error),
                }
            }
        }
        for (at, file) in files.into_iter().enumerate() {
            let text = self.overlays.get(&file).cloned();
            let Some(text) = text.or_else(|| fs::read_to_string(&file).ok()) else {
                continue;
            };
            let is_sim = |line: &str| {
                let line = line.strip_prefix("pub ").unwrap_or(line);
                line.strip_prefix("sim").is_some_and(|rest| {
                    rest.trim_start().starts_with('"') || rest.trim().is_empty()
                })
            };
            if text.lines().any(is_sim) {
                errors.simulations.push((file.clone(), text.clone()));
            }
            if at < loaded
                && !["test", "property", "bench"]
                    .iter()
                    .any(|word| text.contains(word))
            {
                continue;
            }
            match native::declarations(&file, &text) {
                Ok((_, tests)) => {
                    let module = format!("{at:06}");
                    selected.insert(module, (file.clone(), at >= loaded, tests));
                    self.overlays.insert(file, text);
                }
                Err(error) => errors.found.push(error),
            }
        }
        let suite = self.attach_tests(selected, Some(&mut errors));
        (suite.expect("the errors are collected"), errors)
    }

    /// Resolve the names in tests. Without `collect`, the first file with an
    /// error is refused.
    fn attach_tests(
        mut self,
        selected: Selected,
        mut collect: Option<&mut TestErrors>,
    ) -> Result<NativeSuite, String> {
        let project = &mut self;
        let root = project.workspace.root.clone();
        let mut cases = Vec::new();
        let mut benches = Vec::new();
        for (module, (file, external, tests)) in selected {
            if let Err(error) = project.visit(&root, &file, external, &mut vec![]) {
                let Some(collect) = &mut collect else {
                    return Err(error);
                };
                collect.found.extend(super::errors::separate(&error).0);
                continue;
            }
            let mut errors = Errors::default();
            for test in &tests {
                let case_id = |row| TestCaseId {
                    module: module.clone(),
                    declaration: test.id.clone(),
                    row,
                };
                if let TestDeclarationId::Table(name) = &test.id {
                    let header = std::slice::from_ref(&test.header);
                    let known = errors.count();
                    let reference = project.test_references(&file, header, &mut errors).pop();
                    if errors.count() > known {
                        continue;
                    }
                    if reference
                        .as_ref()
                        .is_some_and(|r| r.site.end != test.header.end)
                        || (reference.is_none() && !PRELUDE.contains(&name.as_str()))
                    {
                        errors.push(format!(
                            "{}: expected a callable name as table target",
                            location(&file, &test.header)
                        ));
                        continue;
                    }
                    if let Some(value) = reference.as_ref().filter(|r| r.constant) {
                        let at = location(&file, &value.site);
                        errors.push(super::constants::called_value(&at, &value.site.text));
                        continue;
                    }
                    let (target, through) = reference.map(|r| (r.target, r.through)).unzip();
                    let through = through.unwrap_or_default();
                    for row in &test.rows {
                        let known = errors.count();
                        let mut refs = vec![];
                        for part in [&row.arguments, &row.expected] {
                            let part = std::slice::from_ref(part);
                            refs.extend(project.test_references(&file, part, &mut errors));
                            match project.test_forms(&file, part, true) {
                                Ok(forms) => refs.extend(forms),
                                Err(error) => errors.push(error),
                            }
                        }
                        if errors.count() > known {
                            continue;
                        }
                        cases.push(TestCase {
                            id: case_id(Some(row.id.clone())),
                            file: file.clone(),
                            site: row.arguments.clone(),
                            target: target.clone(),
                            through: through.clone(),
                            references: refs,
                        });
                    }
                } else {
                    let list = if matches!(test.id, TestDeclarationId::Bench(_)) {
                        &mut benches
                    } else {
                        &mut cases
                    };
                    let known = errors.count();
                    let body = &test.body;
                    let stated = test.local_types.iter().map(|local| &local.ty);
                    let drawn = test.generators.iter().map(|generator| &generator.ty);
                    let resolved = &project.files[&file];
                    for (path, error) in project.unknown_types(resolved, stated.chain(drawn)) {
                        errors.name(&path, error);
                    }
                    let mut references = project.test_references(&file, body, &mut errors);
                    match project.test_forms(&file, body, false) {
                        Ok(forms) => references.extend(forms),
                        Err(error) => errors.push(error),
                    }
                    if errors.count() > known {
                        continue;
                    }
                    list.push(TestCase {
                        id: case_id(None),
                        file: file.clone(),
                        site: test.header.clone(),
                        target: None,
                        through: vec![],
                        references,
                    });
                }
            }
            if !errors.is_empty() {
                let text = project.overlays.get(&file).map_or("", String::as_str);
                let Some(collect) = &mut collect else {
                    return Err(errors.finish(text, project.language(&file)));
                };
                let (found, formatter) = errors.parts(text, project.language(&file));
                collect.found.extend(found);
                collect.formatter = collect.formatter.take().or(formatter);
            }
            project.files.get_mut(&file).unwrap().module.tests = tests;
        }
        Ok(NativeSuite {
            project: self,
            cases,
            benches,
        })
    }

    /// Identity of the resolved source closure, including exact buffer bytes,
    /// editions and package links. Does not read sources again.
    pub fn source_snapshot(&self) -> blake3::Hash {
        // Assign portable package IDs by following sorted aliases from the root.
        // A file inventory alone cannot distinguish swapped import targets.
        let (roots, ids) = self.package_order();
        let mut links = Vec::new();
        for (index, root) in roots.iter().enumerate() {
            for (alias, child) in &self.workspace.packages[*root].dependencies {
                links.push((index, alias, ids[child]));
            }
        }
        let mut sources = self
            .files
            .iter()
            .map(|(path, resolved)| {
                let root = &resolved.package_root;
                let package = &self.workspace.packages[root];
                (
                    ids.get(root).copied().unwrap_or(roots.len()), // embedded std
                    &package.name,
                    &package.version,
                    &package.edition,
                    path.strip_prefix(root).unwrap_or(path),
                    resolved.snapshot,
                )
            })
            .collect::<Vec<_>>();
        // A program that uses any of the standard library is identified by all
        // of it, whichever modules were loaded.
        let deferred: Vec<_> = self
            .deferred_std()
            .map(|file| {
                let text = stdlib::source(&file).unwrap_or_default();
                (file, blake3::hash(text.as_bytes()))
            })
            .collect();
        sources.extend(deferred.iter().map(|(path, snapshot)| {
            let mut libraries = self.libraries().into_iter();
            let std = libraries.find(|std| path.starts_with(std)).unwrap();
            let package = &self.workspace.packages[std];
            (
                roots.len(),
                &package.name,
                &package.version,
                &package.edition,
                path.strip_prefix(std).unwrap_or(path),
                *snapshot,
            )
        }));
        sources.sort_unstable_by(|a, b| {
            (&a.0, a.1, a.2, a.3, a.4, a.5.as_bytes()).cmp(&(
                &b.0,
                b.1,
                b.2,
                b.3,
                b.4,
                b.5.as_bytes(),
            ))
        });
        let mut hash = blake3::Hasher::new();
        hash.update(b"tessera.native-sources/1\0");
        hash.update(&(links.len() as u64).to_le_bytes());
        for (parent, alias, child) in links {
            hash.update(&(parent as u64).to_le_bytes());
            hash.update(&(alias.len() as u64).to_le_bytes());
            hash.update(alias.as_bytes());
            hash.update(&(child as u64).to_le_bytes());
        }
        for (id, name, version, edition, path, digest) in sources {
            hash.update(&(id as u64).to_le_bytes());
            for input in [
                name.as_bytes(),
                version.as_deref().unwrap_or_default().as_bytes(),
                edition.as_bytes(),
                path.as_os_str().as_encoded_bytes(),
                digest.as_bytes(),
            ] {
                hash.update(&(input.len() as u64).to_le_bytes());
                hash.update(input);
            }
        }
        hash.finalize()
    }

    pub(super) fn package_order(&self) -> (Vec<&PathBuf>, BTreeMap<&PathBuf, usize>) {
        let mut roots = vec![&self.workspace.root];
        let mut ids = BTreeMap::from([(&self.workspace.root, 0)]);
        let mut index = 0;
        while index < roots.len() {
            for child in self.workspace.packages[roots[index]].dependencies.values() {
                ids.entry(child).or_insert_with(|| {
                    roots.push(child);
                    roots.len() - 1
                });
            }
            index += 1;
        }
        (roots, ids)
    }

    fn test_references(
        &self,
        file: &Path,
        body: &[Fragment],
        errors: &mut Errors,
    ) -> Vec<Reference> {
        let mut references = vec![];
        for path in crate::names::test_references(body) {
            let reference = self.value_reference(&self.files[file], &path);
            let reference = reference.map_err(String::from).and_then(|reference| {
                if let Some(reference) = &reference {
                    super::constants::refuse_call(file, reference, body)?;
                }
                Ok(reference)
            });
            match reference {
                Ok(reference) => references.extend(reference),
                Err(error) => errors.name(&path, error),
            }
        }
        references
    }

    /// The ranges and lists with `..xs` in a test, with their definitions loaded.
    fn test_forms(
        &mut self,
        file: &Path,
        parts: &[Fragment],
        arguments: bool,
    ) -> Result<Vec<Reference>, String> {
        let forms = forms::of_parts(parts, self.language(file), arguments)
            .map_err(|(at, why)| format!("{}: {why}", location(file, &at)))?;
        if !forms.is_empty() {
            self.load_forms(file, &mut vec![])?;
        }
        Ok(forms)
    }

    /// Load the definitions that ranges and lists with `..xs` call.
    pub(super) fn load_forms(
        &mut self,
        file: &Path,
        stack: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let std = stdlib::root();
        if file == forms::module() {
            return Ok(());
        }
        self.workspace
            .packages
            .entry(std.to_owned())
            .or_insert_with(|| stdlib::package(std));
        // As for an import, any use of the library counts as a use of it all.
        if !file.starts_with(std) {
            self.visit(std, &std.join("lib.tes"), false, stack)?;
        }
        self.visit(std, &forms::module(), false, stack)
    }

    pub(super) fn resolve_reference(
        &self,
        resolved: &Resolved,
        path: &[Fragment],
    ) -> Result<Option<Reference>, ReferenceError> {
        let file = &resolved.module.file;
        let error = |at: &Fragment, private, why| ReferenceError {
            line: at.line + 1,
            private,
            message: format!("{}: {why}", location(file, at)),
        };
        let mut site = path[0].clone();
        let Some(binding) = resolved.bindings.get(&site.text) else {
            if crate::names::builtin(&site.text) || stdlib::private_primitive(file, &site.text) {
                return Ok(None);
            }
            let name = &site.text;
            let module = path.len() > 1 && stdlib::is_module(name);
            let hint = module
                .then(|| format!("; import it with 'use std.{name} as {name}'"))
                .or_else(|| {
                    let module = stdlib::exporter(name)?;
                    Some(format!("; import it with 'use {module} ({name})'"))
                })
                .or_else(|| super::renames::hint(name))
                .or_else(|| {
                    let ty = name.strip_prefix("tryTo").or_else(|| name.strip_prefix("to"))?;
                    source::PLANNED.contains(&ty).then(|| format!("; {}", source::planned(ty)))
                })
                .or_else(|| {
                    let lambda = resolved.module.long_argument(&site)?;
                    Some(format!(
                        "; the lambda on line {lambda} is inside brackets and must fit on that line, so bind it to a name first, as in 'step ← x ↦ match x'"
                    ))
                })
                .unwrap_or_default();
            return Err(error(&site, false, format!("unknown name '{name}'{hint}")));
        };
        let mut target = &binding.target;
        let mut through: Vec<_> = binding.upstream.iter().map(|hop| &*hop.module).collect();
        for part in &path[1..] {
            if target.definition.is_some() {
                break; // field projection
            }
            let owner = &self.files[&target.module];
            target = owner
                .exported(&part.text)
                .map_err(|e| error(part, owner.bindings.contains_key(&part.text), e))?;
            through.push(&owner.module.file);
            let upstream = &owner.bindings[&part.text].upstream;
            through.extend(upstream.iter().map(|hop| &*hop.module));
            site.end = part.end;
            site.text.push('.');
            site.text.push_str(&part.text);
        }
        if target.definition.is_none() {
            return Err(error(
                &site,
                false,
                format!("expected member of namespace '{}'", site.text),
            ));
        }
        Ok(Some(Reference {
            site,
            target: target.clone(),
            constant: self.definition(&target).is_some_and(|d| d.constant),
            through: super::permissions::passed_on(&self.files, &through, &resolved.package_root),
            edits: vec![],
        }))
    }

    /// Resolve a virtual doc consumer using the already-resolved entry and
    /// embedded std only. The example cannot trigger package discovery or reads.
    pub(super) fn doc_consumer(&mut self, module: Module) -> Result<Resolved, usize> {
        let mut consumer = Resolved {
            snapshot: blake3::hash(b""),
            package_root: self.workspace.root.clone(),
            wildcards: vec![],
            confusables: vec![],
            contracts: BTreeMap::new(),
            module,
            bindings: BTreeMap::new(),
            references: BTreeMap::new(),
            effects: BTreeMap::new(),
            recursive: vec![],
            codecs: BTreeMap::new(),
            warnings: vec![],
        };
        for index in 0..consumer.module.imports.len() {
            let import = &consumer.module.imports[index];
            let line = import.path[0].line + 1;
            let all = matches!(import.selection, Selection::All);
            let entries = match import.path[0].text.as_str() {
                "package" => self.select_from(&self.workspace.entry, import),
                "std" => {
                    let std = stdlib::root();
                    self.workspace
                        .packages
                        .entry(std.to_owned())
                        .or_insert_with(|| stdlib::package(std));
                    self.package_import(std, import, &mut vec![])
                }
                _ => return Err(line),
            }
            .map_err(|_| line)?;
            for (site, binding) in entries.entries {
                if all && PRELUDE.contains(&site.text.as_str()) {
                    return Err(line);
                }
                consumer.bind(&site, false, binding).map_err(|_| line)?;
            }
        }
        Ok(consumer)
    }

    fn visit(
        &mut self,
        root: &Path,
        file: &Path,
        external_test: bool,
        stack: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        if self.files.contains_key(file) {
            return Ok(());
        }
        if stack.iter().any(|p| p == file) {
            return Err(format!("module import cycle back to {}", file.display()));
        }
        stack.push(file.to_owned());
        // An editor buffer may replace a toolchain source while it is edited.
        let text = if stdlib::is_root(root) && !self.overlays.contains_key(file) {
            stdlib::source(file)
                .ok_or_else(|| format!("unknown toolchain source {}", file.display()))?
                .to_owned()
        } else {
            match self.overlays.get(file) {
                Some(text) => text.clone(),
                None => fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?,
            }
        };
        // To find what the formatter adds can start a trial of its own.
        let hinted = if self.trial { "" } else { &text };
        let edition = &self.workspace.packages[root].edition;
        let language = Language::of(edition);
        let production = super::production_source(&text);
        let mut errors = Errors::default();
        let (module, production) = match super::syntax::parse_code(file, &production, edition) {
            Ok(module) => (module, production),
            Err(first) => match errors.recover(file, &production, edition, first) {
                Some((module, rest)) => (module, rest.into()),
                None => return Err(errors.finish(hinted, language)),
            },
        };
        let erased = super::local_types::erase(&production).text;
        let (names, confusables) = crate::names::with_confusables(&erased, language);
        let long = |problem: &&source::Problem| problem.message == crate::syntax_tree::TOO_LONG;
        for problem in names.tree.problems.iter().filter(long) {
            let (line, column) = (problem.line + 1, problem.column + 1);
            let message = &problem.message;
            errors.push(format!("{}:{line}:{column}: {message}", file.display()));
        }
        let mut resolved = Resolved {
            snapshot: blake3::hash(text.as_bytes()),
            package_root: root.to_owned(),
            wildcards: vec![],
            confusables,
            contracts: BTreeMap::new(),
            module,
            bindings: BTreeMap::new(),
            references: BTreeMap::new(),
            effects: BTreeMap::new(),
            recursive: vec![],
            codecs: BTreeMap::new(),
            // Nobody who reads a warning can change the library.
            warnings: if stdlib::is_root(root) {
                vec![]
            } else {
                shadowing(&names.symbols)
            },
        };
        for index in 0..resolved.module.definitions.len() {
            let def = &resolved.module.definitions[index];
            let site = def.name.clone();
            let target = Target {
                module: file.to_owned(),
                definition: Some(site.text.clone()),
            };
            let binding = ImportedBinding {
                target,
                upstream: vec![],
            };
            if let Err(error) = resolved.bind(&site, def.public, binding) {
                errors.push(error);
            }
        }
        for i in 0..resolved.module.imports.len() {
            let import = &resolved.module.imports[i];
            let depth = stack.len();
            let mut entries = match self.import(root, file, import, external_test, stack) {
                Ok(entries) => entries,
                // `visit` leaves its file on the stack if that one is broken.
                Err(error) if stack.len() > depth => {
                    let error = format!("{}: {error}", location(file, &import.path[0]));
                    if errors.is_empty() {
                        return Err(error);
                    }
                    errors.push(super::errors::separate(&error).0.swap_remove(0));
                    return Err(errors.finish(hinted, language));
                }
                Err(error) => {
                    errors.push(format!("{}: {error}", location(file, &import.path[0])));
                    self.import_each(root, file, import, external_test, stack, &mut errors)
                }
            };
            let public = import.public;
            let all = matches!(import.selection, Selection::All);
            if all && let Some(module) = entries.module.take() {
                resolved
                    .wildcards
                    .push((module, import.path.last().unwrap().clone()));
            }
            for (site, binding) in entries.entries {
                // A package may add a function at any time, so what comes in
                // with `(*)` never takes the place of a built-in name.
                if !stdlib::is_root(root) && all && PRELUDE.contains(&site.text.as_str()) {
                    errors.push(format!(
                        "{}: import '{}' from {} conflicts with an edition {} prelude name; import the names that you use, as in '({})', and this one comes before the built-in one",
                        location(file, &site),
                        site.text,
                        binding.target.module.display(),
                        super::EDITION,
                        site.text,
                    ));
                    // The built-in one stays.
                    continue;
                }
                if let Err(error) = resolved.bind(&site, public, binding) {
                    errors.push(error);
                }
            }
        }
        if let Some((line, start, name)) = planned_type(&production, |name| {
            resolved.bindings.contains_key(name) || names.symbols.iter().any(|s| s.name == name)
        }) {
            let site = Fragment {
                text: name.into(),
                line,
                start,
                end: start + name.len(),
            };
            errors.push(format!(
                "{}: {}",
                location(file, &site),
                source::planned(name)
            ));
        }
        let mut found = |found: Result<Vec<Reference>, (Fragment, String)>| match found {
            Ok(forms) => forms,
            Err((at, why)) => {
                errors.push(format!("{}: {why}", location(file, &at)));
                vec![]
            }
        };
        let mut forms = found(forms::of_tree(&names.tree));
        let clauses = resolved.module.definitions.iter().flat_map(|d| &d.clauses);
        for clause in clauses {
            forms.extend(found(forms::of_parts(
                std::slice::from_ref(clause),
                names.tree.language,
                false,
            )));
        }
        if !forms.is_empty() {
            self.load_forms(file, stack)?;
        }
        for def in &resolved.module.definitions {
            let mut refs = match self.header_references(&resolved, def) {
                Ok((contracts, refs)) => {
                    if !contracts.is_empty() {
                        resolved.contracts.insert(def.name.text.clone(), contracts);
                    }
                    refs
                }
                Err(error) => {
                    errors.push(error);
                    vec![]
                }
            };
            let mut unknown = self.unknown_types(&resolved, {
                let local = def.local_types.iter().map(|local| &local.ty);
                def.signature.iter().chain(def.type_parts()).chain(local)
            });
            for (path, error) in &mut unknown {
                if error.ends_with(&format!("unknown name '{}'", path[0].text))
                    && def.returns_loop_step(&path[0])
                {
                    error.push_str(
                        "; a loop step returns 'Transition S R': S is the type of the state, R that of the result",
                    );
                }
            }
            for path in crate::names::body_references(def, &names.lambdas) {
                match self.body_reference(&resolved, def, &path) {
                    Ok(reference) => refs.extend(reference),
                    Err(error) => unknown.push((path, error)),
                }
            }
            unknown.sort_by_key(|(path, _)| (path[0].line, path[0].start));
            for (path, error) in unknown {
                errors.name(&path, error);
            }
            let parts = def.body.iter().chain(&def.clauses);
            refs.extend(forms.extract_if(.., |form| {
                parts.clone().any(|part| part.line == form.site.line)
            }));
            resolved.references.insert(def.name.text.clone(), refs);
        }
        if !errors.is_empty() {
            return Err(errors.finish(hinted, language));
        }
        if let Err(cycle) = resolved.dependency_order() {
            self.admit_recursion(&mut resolved, &erased, &cycle)?;
        }
        resolved.effects =
            self.infer_effects(&resolved, names.tree, resolved.dependency_order()?)?;
        self.mark_constants(&mut resolved)?;
        if let Some(sources) = &mut self.loaded_sources {
            sources.insert(file.to_owned(), text);
        }
        self.files.insert(file.to_owned(), resolved);
        let codecs = self.derive_codecs(file)?;
        self.files.get_mut(file).unwrap().codecs = codecs;
        self.validate_public_types(file)?;
        self.validate_variant_cycles(file)?;
        self.validate_variant_payloads(file)?;
        self.validate_public_scalar_boundaries(file)?;
        stack.pop();
        Ok(())
    }

    /// The names in these types that are no type. A name in lower case can be
    /// a length of the signature.
    fn unknown_types<'a>(
        &self,
        resolved: &Resolved,
        types: impl Iterator<Item = &'a Fragment>,
    ) -> Vec<(Vec<Fragment>, String)> {
        types
            .flat_map(super::aliases::type_paths)
            .filter(|path| {
                let name = &path[0].text;
                (name.starts_with(char::is_uppercase) || path.len() > 1 && stdlib::is_module(name))
                    && !resolved.bindings.contains_key(name)
                    && !source::PLANNED.contains(&name.as_str())
                    && !crate::composite::scalars::type_word(name)
            })
            .filter_map(|path| {
                let error = self.resolve_reference(resolved, &path).err()?;
                Some((path, error.into()))
            })
            .collect()
    }

    /// The contracts of a definition, and what its header refers to.
    fn header_references(
        &self,
        resolved: &Resolved,
        def: &Definition,
    ) -> Result<(Vec<super::ContractReference>, Vec<Reference>), String> {
        let file = &resolved.module.file;
        let calls = self.predicate_calls(resolved, def)?;
        let contracts = def
            .scoped_contract_references(&calls)
            .map_err(|e| format!("{}: {e}", file.display()))?;
        let mut refs = if def.has_scalar_contract() {
            calls
        } else {
            vec![]
        };
        let local = def.local_types.iter().map(|local| &local.ty);
        for alias in def.type_parts().chain(local) {
            for path in super::aliases::type_paths(alias) {
                if resolved.bindings.contains_key(&path[0].text)
                    && let Some(reference) = self
                        .resolve_reference(resolved, &path)
                        .map_err(|error| super::codec::with_request(error.into(), file, def))?
                {
                    let declaration = self.declaration(resolved, &reference.target);
                    if declaration.is_none_or(|d| d.type_alias.is_none()) {
                        return Err(super::codec::with_request(
                            format!(
                                "{}: '{}' is not a type alias",
                                location(file, &reference.site),
                                reference.site.text
                            ),
                            file,
                            def,
                        ));
                    }
                    if def.variant.is_none() && declaration.unwrap().variant.is_none() {
                        refs.push(reference);
                    }
                }
            }
        }
        Ok((contracts, refs))
    }

    /// The definition of a target that can be in the file being resolved.
    pub(super) fn declaration<'a>(
        &'a self,
        resolved: &'a Resolved,
        target: &Target,
    ) -> Option<&'a Definition> {
        if target.module != resolved.module.file {
            return self.definition(target);
        }
        let mut definitions = resolved.module.definitions.iter();
        definitions.find(|d| Some(&d.name.text) == target.definition.as_ref())
    }

    /// What a name in the body of a definition refers to.
    fn body_reference(
        &self,
        resolved: &Resolved,
        def: &Definition,
        path: &[Fragment],
    ) -> Result<Option<Reference>, String> {
        let Some(mut reference) = self.value_reference(resolved, path)? else {
            return Ok(None);
        };
        let target = &reference.target;
        if self
            .declaration(resolved, target)
            .is_some_and(|d| d.type_alias.is_some() && d.codec.is_none())
            && self.constructor(resolved, target).is_none()
        {
            return Err(format!(
                "{}: '{}' is a type alias, not a value",
                location(&resolved.module.file, &reference.site),
                reference.site.text
            ));
        }
        let site = &mut reference.site;
        let body = def.body.iter().find(|b| b.line == site.line).unwrap();
        site.text = body.text[site.start - body.start..site.end - body.start].into();
        Ok(Some(reference))
    }

    /// Import one by one the names of an import that failed, and report each
    /// that fails. Nothing is known about what those would bind.
    fn import_each(
        &mut self,
        root: &Path,
        file: &Path,
        import: &Import,
        external_test: bool,
        stack: &mut Vec<PathBuf>,
        errors: &mut Errors,
    ) -> SelectionResult {
        let mut all = SelectionResult {
            module: None,
            entries: vec![],
        };
        let names = match &import.selection {
            Selection::Names(names) if names.len() > 1 => names,
            _ => {
                errors.unbound(import);
                return all;
            }
        };
        for name in names {
            let single = Import {
                public: import.public,
                path: import.path.clone(),
                selection: Selection::Names(vec![ImportedName {
                    name: name.name.clone(),
                    alias: name.alias.clone(),
                }]),
                docs: vec![],
            };
            match self.import(root, file, &single, external_test, stack) {
                Ok(found) => all.entries.extend(found.entries),
                Err(error) => {
                    errors.push(format!("{}: {error}", location(file, &import.path[0])));
                    errors.unbound(&single);
                }
            }
        }
        all
    }

    fn import(
        &mut self,
        root: &Path,
        file: &Path,
        import: &Import,
        external_test: bool,
        stack: &mut Vec<PathBuf>,
    ) -> Result<SelectionResult, String> {
        let path = &import.path;
        let first = &path[0].text;
        if first == "std" {
            let std = stdlib::root_for(Language::of(&self.workspace.packages[root].edition));
            self.workspace
                .packages
                .entry(std.to_owned())
                .or_insert_with(|| stdlib::package(std));
            return self.package_import(std, import, stack);
        }
        let package = &self.workspace.packages[root];
        if external_test {
            if first == "package" {
                return self.package_import(root, import, stack);
            }
            if let Some(child) = package.dependencies.get(first).cloned() {
                return self.package_import(&child, import, stack);
            }
            return Err(
                "external test imports must use 'package', a dependency alias or 'std'".into(),
            );
        }
        let src = &package.source;
        let relative = file.strip_prefix(src).map_err(|e| e.to_string())?;
        let mut here = relative.with_extension("");
        if package.version.is_none() && file == self.workspace.entry
            || relative == Path::new("lib.tes")
            || relative == Path::new("main.tes")
            || relative.ends_with("mod.tes")
        {
            here.pop();
        }
        let mut parts = path.as_slice();
        let mut dep = None;
        match first.as_str() {
            "package" => {
                here.clear();
                parts = &parts[1..];
            }
            "self" => parts = &parts[1..],
            "super" => {
                while parts.first().is_some_and(|s| s.text == "super") {
                    if !here.pop() {
                        return Err("super escapes package root".into());
                    }
                    parts = &parts[1..];
                }
            }
            _ => {
                here.pop();
                dep = package.dependencies.get(first).cloned();
            }
        }
        if let Some(child) = dep {
            if local_file(root, src, &here.join(first))?.is_some()
                || src.join(&here).join(first).is_dir()
            {
                return Err(format!(
                    "ambiguous module '{first}': sibling and dependency; qualify the local path or rename the dependency"
                ));
            }
            return self.package_import(&child, import, stack);
        }
        for part in parts {
            if matches!(part.text.as_str(), "super" | "self" | "package" | "mod") {
                return Err(format!("unexpected module segment '{}'", part.text));
            }
            here.push(&part.text);
        }
        let found = if stdlib::is_root(root) {
            stdlib::local_file(root, &here)
        } else {
            local_file(root, src, &here)?
        };
        let current = found.ok_or_else(|| {
            format!(
                "module '{}' not found under {}",
                here.display(),
                src.display()
            )
        })?;
        if self.defers_std(file, import) {
            return Ok(namespace(import, current, vec![]));
        }
        self.visit(root, &current, false, stack)?;
        self.select(import, current, vec![])
    }

    fn package_import(
        &mut self,
        root: &Path,
        import: &Import,
        stack: &mut Vec<PathBuf>,
    ) -> Result<SelectionResult, String> {
        let current = self.workspace.packages[root]
            .library
            .clone()
            .ok_or("missing dependency library")?;
        self.visit(root, &current, false, stack)?;
        if stdlib::is_root(root) && !self.whole_std {
            self.load_std(&current, import, stack)?;
        }
        self.select_from(&current, import)
    }

    /// `lib.tes` only names the modules of the standard library, so it can
    /// bind them without loading them. `load_std` loads what an import selects.
    fn defers_std(&self, file: &Path, import: &Import) -> bool {
        !self.whole_std
            && matches!(import.selection, Selection::Namespace(_))
            && stdlib::is_library(file)
    }

    /// Load the modules of the standard library that `import` passes through or
    /// brings into scope. Every binding outside `lib.tes` has a loaded target.
    fn load_std(
        &mut self,
        library: &Path,
        import: &Import,
        stack: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let bindings = &self.files[library].bindings;
        let selected: Vec<_> = match (import.path.get(1), &import.selection) {
            // A name that is absent fails in `select_from`.
            (Some(module), _) => bindings.get(&module.text).into_iter().collect(),
            (None, Selection::Names(names)) => names
                .iter()
                .filter_map(|item| bindings.get(&item.name.text))
                .collect(),
            (None, Selection::Namespace(_) | Selection::All) => bindings.values().collect(),
        };
        let modules: Vec<_> = selected.iter().map(|b| b.target.module.clone()).collect();
        let std = self.files[library].package_root.clone();
        for module in modules {
            self.visit(&std, &module, false, stack)?;
        }
        Ok(())
    }

    /// Load the rest of the standard library if any of it is in use, for a
    /// report that lists every module.
    pub fn load_whole_std(&mut self) -> Result<(), String> {
        for std in self.libraries() {
            for module in stdlib::modules(std) {
                self.visit(std, &module, false, &mut vec![])?;
            }
        }
        Ok(())
    }

    /// Modules of the standard library in use that are not loaded.
    pub(super) fn deferred_std(&self) -> impl Iterator<Item = PathBuf> {
        let modules = self.libraries().into_iter().flat_map(stdlib::modules);
        modules.filter(|file| !self.files.contains_key(file))
    }

    /// The standard libraries in use, one for each language in the program.
    fn libraries(&self) -> Vec<&'static Path> {
        let used = |root: &&Path| self.files.contains_key(&root.join("lib.tes"));
        stdlib::roots().filter(used).collect()
    }

    fn select_from(&self, entry: &Path, import: &Import) -> Result<SelectionResult, String> {
        // Crossing a package boundary exposes only explicitly re-exported namespaces.
        let mut current = entry.to_owned();
        let mut upstream = vec![];
        for part in &import.path[1..] {
            let source = &self.files[&current];
            let target = source.exported(&part.text)?;
            if target.definition.is_some() {
                return Err(format!("'{}' is not a namespace", part.text));
            }
            upstream.push(AliasHop {
                module: current.clone(),
                name: part.text.clone(),
            });
            upstream.extend_from_slice(&source.bindings[&part.text].upstream);
            current.clone_from(&target.module);
        }
        self.select(import, current, upstream)
    }

    fn select(
        &self,
        import: &Import,
        file: PathBuf,
        upstream: Vec<AliasHop>,
    ) -> Result<SelectionResult, String> {
        let last = import.path.last().unwrap();
        let source = &self.files[&file];
        let entries = match &import.selection {
            Selection::Namespace(_) => return Ok(namespace(import, file, upstream)),
            Selection::Names(names) => names
                .iter()
                .map(|item| {
                    source.exported(&item.name.text)?;
                    Ok((
                        item.alias.as_ref().unwrap_or(&item.name).clone(),
                        ImportedBinding::selected(
                            &file,
                            &item.name.text,
                            &source.bindings[&item.name.text],
                            &upstream,
                        ),
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?,
            Selection::All => source
                .bindings
                .iter()
                .filter(|(_, b)| b.public)
                .map(|(name, b)| {
                    let mut site = last.clone();
                    site.text.clone_from(name);
                    (site, ImportedBinding::selected(&file, name, b, &upstream))
                })
                .collect(),
        };
        Ok(SelectionResult {
            module: Some(file),
            entries,
        })
    }
}

fn namespace(import: &Import, module: PathBuf, upstream: Vec<AliasHop>) -> SelectionResult {
    let name = import.path.last().unwrap();
    let alias = match &import.selection {
        Selection::Namespace(alias) => alias.as_ref(),
        _ => None,
    };
    let target = Target {
        module: module.clone(),
        definition: None,
    };
    SelectionResult {
        module: Some(module),
        entries: vec![(
            alias.unwrap_or(name).clone(),
            ImportedBinding { target, upstream },
        )],
    }
}

/// Checking or editing the standard library itself loads all of it.
fn whole_std(workspace: &Workspace, overlays: &BTreeMap<PathBuf, String>) -> bool {
    let std = stdlib::root();
    workspace.root == std || overlays.keys().any(|file| file.starts_with(std))
}

fn logical_name(relative: &Path) -> Result<PathBuf, String> {
    let mut name = relative.with_extension("");
    if relative.ends_with("mod.tes") {
        name.pop();
    }
    if name.as_os_str().is_empty()
        || name
            .iter()
            .any(|part| part == "mod" || !part.to_str().is_some_and(super::identifier))
        || (name.starts_with("main") || name.starts_with("lib"))
            && !matches!(relative.to_str(), Some("lib.tes" | "main.tes"))
    {
        return Err(format!(
            "invalid logical module path {}",
            relative.display()
        ));
    }
    Ok(name)
}

fn inventory(
    root: &Path,
    src: &Path,
    dir: &Path,
    modules: &mut BTreeMap<PathBuf, PathBuf>,
    excluded: Option<&Path>,
) -> Result<(), String> {
    let error = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut entries = fs::read_dir(dir)
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if excluded == Some(path.as_path()) {
            continue;
        }
        if path.is_dir() {
            if entry.file_type().map_err(error)?.is_symlink() {
                return Err(format!(
                    "{}: symlink directories are unsupported in package inventory",
                    path.display()
                ));
            }
            if !path.join("tessera.toml").try_exists().map_err(error)? {
                inventory(root, src, &path, modules, excluded)?;
            }
        } else if path.extension().is_some_and(|s| s == "tes") {
            let key = logical_name(path.strip_prefix(src).unwrap())?;
            let file = source_file(root, src, &path)?
                .ok_or_else(|| format!("missing {}", path.display()))?;
            if let Some(other) = modules.insert(key, file) {
                return Err(format!(
                    "ambiguous module: both {} and {}",
                    other.display(),
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn local_file(root: &Path, src: &Path, relative: &Path) -> Result<Option<PathBuf>, String> {
    if relative.as_os_str().is_empty() {
        return source_file(root, src, &src.join("lib.tes"));
    }
    if relative.starts_with("std") {
        return Err("reserved root module 'std'".into());
    }
    if relative == Path::new("lib") || relative == Path::new("main") {
        return Err(format!("reserved root module '{}'", relative.display()));
    }
    let stem = src.join(relative);
    let leaf = source_file(root, src, &stem.with_extension("tes"))?;
    let directory = source_file(root, src, &stem.join("mod.tes"))?;
    if let (Some(a), Some(b)) = (&leaf, &directory) {
        return Err(format!(
            "ambiguous module: both {} and {}",
            a.display(),
            b.display()
        ));
    }
    Ok(leaf.or(directory))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(source: &str, whole_std: bool) -> Project {
        let entry = PathBuf::from("restricted.tes");
        let mut project = Project {
            overlays: BTreeMap::from([(entry.clone(), source.to_owned())]),
            loaded_sources: None,
            trial: false,
            whole_std,
            workspace: Workspace::standalone(entry.clone(), PathBuf::new()),
            files: BTreeMap::new(),
        };
        let root = project.workspace.root.clone();
        project.visit(&root, &entry, false, &mut vec![]).unwrap();
        project
    }

    fn std_modules(project: &Project) -> Vec<&str> {
        let files = project.files.keys();
        files
            .filter_map(|file| file.strip_prefix(stdlib::root()).ok()?.to_str())
            .collect()
    }

    #[test]
    fn the_module_table_matches_the_sources() {
        let project = load("use std as s\nmain(x: Int) → Int ← x\n", true);
        let mut on_disk = vec![];
        let mut folders = vec![PathBuf::from("stdlib/1")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    on_disk.push(stdlib::root().join(path.strip_prefix("stdlib/1").unwrap()));
                }
            }
        }
        on_disk.sort();
        let mut listed: Vec<_> = stdlib::modules(stdlib::root()).collect();
        listed.sort();
        assert_eq!(listed, on_disk);
        // `lib.tes` reaches every module, so an identity covers all of them.
        assert_eq!(std_modules(&project).len(), listed.len());
        let types = |file: &PathBuf| {
            let definitions = &project.files[file].module.definitions;
            definitions.iter().filter(|d| d.variant.is_some()).count()
        };
        let counted: Vec<_> = listed.iter().map(|file| (file, types(file))).collect();
        let table = listed
            .iter()
            .map(|file| (file, stdlib::nominal_types(file)));
        assert_eq!(table.collect::<Vec<_>>(), counted);
        // Each import of `lib.tes` can wait until a program selects it.
        let library = &project.files[&stdlib::root().join("lib.tes")].module;
        assert!(library.definitions.is_empty());
        for import in &library.imports {
            assert!(import.public && matches!(import.selection, Selection::Namespace(None)));
        }
    }

    #[test]
    fn a_program_loads_the_standard_modules_it_reaches() {
        let main = "\nmain(x: Int) → Int ← x\n";
        for (imports, expected) in [
            ("", &[][..]),
            ("use std.env", &["env.tes", "lib.tes"]),
            (
                "use std (env, time as t)",
                &["env.tes", "lib.tes", "task.tes", "time.tes"],
            ),
            (
                "use std.collections",
                &[
                    "collections.tes",
                    "lib.tes",
                    "seq.tes",
                    "seq/prefix.tes",
                    "valueOps.tes",
                ],
            ),
        ] {
            let project = load(&format!("{imports}{main}"), false);
            let mut found = std_modules(&project);
            found.sort_unstable();
            assert_eq!(found, expected, "{imports}");
        }
        for imports in ["use std as s", "use std (*)", "pub use std as s"] {
            let project = load(&format!("{imports}{main}"), false);
            let all = stdlib::modules(stdlib::root()).count();
            assert_eq!(std_modules(&project).len(), all, "{imports}");
        }
    }

    #[test]
    fn identities_do_not_depend_on_what_is_loaded() {
        for imports in [
            "",
            "use std.math as m",
            "use std.json as json\ntype Mine ← A | B",
            "use std.csv\nuse std.workflow",
            "use std.text (NumberCode)\ntype Mine ← A | B",
        ] {
            let source = format!("{imports}\nmain(x) : Int → Int ← x\n");
            let (some, mut all) = (load(&source, false), load(&source, true));
            assert_eq!(some.source_snapshot(), all.source_snapshot(), "{imports}");
            let names = all.nominal_names();
            for (target, name) in some.nominal_names() {
                assert_eq!(names[&target], name, "{imports}");
            }
            all.files.retain(|file, _| some.files.contains_key(file));
            let text = |project: &Project| serde_json::to_string(project).unwrap();
            assert_eq!(text(&some), text(&all), "{imports}");
        }
    }

    #[test]
    fn a_report_can_load_the_rest_of_std() {
        let mut project = load(
            "use std.math as m\nmain(x: Int) → Int ← m.max(x, 1)\n",
            false,
        );
        project.load_whole_std().unwrap();
        assert_eq!(
            std_modules(&project).len(),
            stdlib::modules(stdlib::root()).count()
        );
        let mut project = load("main(x: Int) → Int ← x\n", false);
        project.load_whole_std().unwrap();
        assert!(std_modules(&project).is_empty());
    }
}
