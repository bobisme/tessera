use super::{Dictionary, digest};
use crate::{
    SourceSpan,
    modules::{Linked, Project},
    source::{Kind, Token, scan},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sources {
    pub root: usize,
    pub packages: Vec<Package>,
    pub snapshots: Vec<Snapshot>,
    pub definitions: Vec<Definition>,
    pub sites: Vec<Site>,
    pub resolution: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub id: usize,
    pub origin: String,
    pub revision: String,
    pub dependencies: Vec<Dependency>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub alias: String,
    pub package: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: usize,
    pub package: usize,
    pub module: String,
    pub exact_bytes: String,
    pub encoding: String,
    pub newlines: Newlines,
    pub line_starts: Vec<usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Newlines {
    None,
    Lf,
    Crlf,
    Mixed,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Definition {
    pub id: usize,
    pub snapshot: usize,
    pub key: String,
    pub syntax: String,
    pub bindings: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Operation,
    Call,
    Contract,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub id: usize,
    pub snapshot: usize,
    pub definition: Option<usize>,
    pub role: Role,
    pub location: Location,
    pub tokens: Option<Range<usize>>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "precision", rename_all = "snake_case")]
pub enum Location {
    Line { line: usize },
    Token { line: usize, bytes: Range<usize> },
    Expression { line: usize, bytes: Range<usize> },
}

impl Snapshot {
    fn new(id: usize, package: usize, module: String, source: &str) -> Self {
        let mut line_starts = vec![0];
        let mut lf = false;
        let mut crlf = false;
        for (i, _) in source.match_indices('\n') {
            line_starts.push(i + 1);
            if source.as_bytes().get(i.wrapping_sub(1)) == Some(&b'\r') {
                crlf = true;
            } else {
                lf = true;
            }
        }
        Self {
            id,
            package,
            module,
            exact_bytes: Self::exact_id(source),
            encoding: "utf-8".into(),
            newlines: match (lf, crlf) {
                (false, false) => Newlines::None,
                (true, false) => Newlines::Lf,
                (false, true) => Newlines::Crlf,
                (true, true) => Newlines::Mixed,
            },
            line_starts,
        }
    }

    /// Check the exact snapshot before navigating to any of its byte ranges.
    pub fn matches_text(&self, text: &str) -> bool {
        self.exact_bytes == Self::exact_id(text)
    }

    pub(crate) fn exact_id(text: &str) -> String {
        digest("snapshot bytes", &text)
    }
}

struct File {
    snapshot: usize,
    tokens: Vec<Token>,
    // Containing declaration and trivia-free token ordinal within it.
    owners: BTreeMap<usize, (usize, usize)>,
}

type SiteKey = (usize, Role, usize, Option<(usize, usize)>);

pub(super) struct Builder {
    dictionary: Sources,
    files: BTreeMap<PathBuf, File>,
    site_ids: BTreeMap<SiteKey, usize>,
    entry: Option<usize>,
}

fn tokens(text: &str) -> Vec<Token> {
    scan(text)
        .tokens
        .into_iter()
        .filter(|token| !matches!(token.kind, Kind::Comment | Kind::Doc))
        .collect()
}

fn lexical_rows<'a>(tokens: &'a [Token], text: &'a str) -> impl Iterator<Item = (bool, &'a str)> {
    let mut previous = None;
    tokens.iter().map(move |token| {
        let continues = previous == Some(token.line);
        previous = Some(token.line);
        (continues, &text[token.span.clone()])
    })
}

impl Builder {
    pub(super) fn standalone(path: &Path, text: &str, edition: &str) -> Self {
        let origin = digest("standalone root", &edition);
        let module = digest(
            "module",
            &(&origin, path.file_name().map(|s| s.as_encoded_bytes())),
        );
        let snapshot = Snapshot::new(0, 0, module, text);
        let package = Package {
            id: 0,
            origin,
            revision: digest("resolved source closure", &snapshot.exact_bytes),
            dependencies: vec![],
        };
        let tokens = tokens(text);
        let syntax = digest(
            "flat syntax",
            &lexical_rows(&tokens, text).collect::<Vec<_>>(),
        );
        let definition = Definition {
            id: 0,
            snapshot: 0,
            key: digest("source unit", &snapshot.module),
            bindings: syntax.clone(),
            syntax,
        };
        Self {
            dictionary: Sources {
                root: 0,
                packages: vec![package],
                snapshots: vec![snapshot],
                resolution: digest("standalone resolution", &()),
                definitions: vec![definition],
                sites: vec![],
            },
            files: BTreeMap::from([(
                path.to_owned(),
                File {
                    snapshot: 0,
                    owners: (0..tokens.len()).map(|i| (i, (0, i))).collect(),
                    tokens,
                },
            )]),
            site_ids: BTreeMap::new(),
            entry: Some(0),
        }
    }

    pub(super) fn project(project: &Project, linked: &Linked) -> Self {
        let workspace = &project.workspace;
        let loaded = project
            .loaded_sources
            .as_ref()
            .expect("authorized loaded snapshots");
        // Traverse sorted dependency labels, interning shared package instances
        // once even when they are reached through several aliases.
        let mut routes = BTreeMap::new();
        let mut queue = VecDeque::from([(workspace.root.clone(), Vec::new())]);
        let mut package_order = Vec::new();
        while let Some((root, route)) = queue.pop_front() {
            if routes.contains_key(&root) {
                continue;
            }
            for (alias, child) in &workspace.packages[&root].dependencies {
                let mut edge = route.clone();
                edge.push(alias.clone());
                queue.push_back((child.clone(), edge));
            }
            routes.insert(root.clone(), (package_order.len(), route));
            package_order.push(root);
        }
        // Toolchain modules may be present without a manifest dependency edge.
        for root in workspace
            .packages
            .keys()
            .filter(|r| !routes.contains_key(*r))
            .cloned()
            .collect::<Vec<_>>()
        {
            routes.insert(
                root.clone(),
                (package_order.len(), vec!["<toolchain>".into()]),
            );
            package_order.push(root);
        }
        let mut packages = package_order
            .iter()
            .enumerate()
            .map(|(id, root)| {
                let package = &workspace.packages[root];
                let git = workspace.observation_git.get(root);
                Package {
                    id,
                    origin: digest(
                        "package origin",
                        &(
                            &routes[root].1,
                            &package.name,
                            &package.edition,
                            git.map(|g| (&g.origin, g.subtree.as_os_str().as_encoded_bytes())),
                        ),
                    ),
                    revision: String::new(),
                    dependencies: package
                        .dependencies
                        .iter()
                        .map(|(alias, child)| Dependency {
                            alias: digest("dependency alias", alias),
                            package: routes[child].0,
                        })
                        .collect(),
                }
            })
            .collect::<Vec<_>>();
        let mut ordered = project
            .files
            .iter()
            .map(|(file, resolved)| {
                let root = &resolved.package_root;
                let relative = file
                    .strip_prefix(&workspace.packages[root].source)
                    .ok()
                    .or_else(|| file.file_name().map(Path::new))
                    .unwrap_or(Path::new(""));
                (routes[root].0, relative, file, resolved)
            })
            .collect::<Vec<_>>();
        ordered.sort_by_key(|&(package, relative, _, _)| (package, relative));
        let mut files = BTreeMap::new();
        let mut snapshots = Vec::new();
        let mut keys = BTreeMap::new();
        for (id, &(package, relative, file, resolved)) in ordered.iter().enumerate() {
            let module = digest(
                "module",
                &(
                    &packages[package].origin,
                    relative.as_os_str().as_encoded_bytes(),
                ),
            );
            for def in &resolved.module.definitions {
                keys.insert(
                    (file.as_path(), def.name.text.as_str()),
                    digest(
                        "definition key",
                        &(&module, def.type_alias.is_some(), &def.name.text),
                    ),
                );
            }
            let text = &loaded[file];
            snapshots.push(Snapshot::new(id, package, module, text));
            files.insert(
                file.clone(),
                File {
                    snapshot: id,
                    tokens: tokens(text),
                    owners: BTreeMap::new(),
                },
            );
        }
        for (package, root) in packages.iter_mut().zip(package_order) {
            let resolved = workspace.packages.get(&root).unwrap();
            package.revision = digest(
                "resolved source closure",
                &(
                    &resolved.version,
                    workspace.observation_git.get(&root).map(|git| &git.commit),
                    snapshots
                        .iter()
                        .filter(|s| s.package == package.id)
                        .map(|s| (&s.module, &s.exact_bytes))
                        .collect::<Vec<_>>(),
                    &package.dependencies,
                ),
            );
        }
        let mut definitions = Vec::new();
        let mut entry = None;
        for (_, _, path, resolved) in ordered {
            let file = files.get_mut(path).unwrap();
            let text = &loaded[path];
            for def in &resolved.module.definitions {
                let id = definitions.len();
                let name = def.name.text.as_str();
                if path == &workspace.entry && linked.entry_name.as_deref() == Some(name) {
                    entry = Some(id);
                }
                let end = def
                    .body
                    .last()
                    .or(def.type_alias.as_ref())
                    .unwrap_or(&def.arrow);
                let first = file
                    .tokens
                    .partition_point(|t| (t.line, t.column) <= (def.name.line, def.name.start));
                let last = file
                    .tokens
                    .partition_point(|t| (t.line, t.column) < end.position(end.text.len()));
                let syntax = if first <= last {
                    lexical_rows(&file.tokens[first..last], text)
                        .enumerate()
                        .map(|(ordinal, token)| {
                            file.owners.insert(first + ordinal, (id, ordinal));
                            token
                        })
                        .collect::<Vec<_>>()
                } else {
                    vec![]
                };
                let bindings = resolved
                    .references
                    .get(name)
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        keys.get(&(
                            r.target.module.as_path(),
                            r.target.definition.as_deref().unwrap_or(""),
                        ))
                    })
                    .collect::<Vec<_>>();
                definitions.push(Definition {
                    id,
                    snapshot: file.snapshot,
                    key: keys[&(path.as_path(), name)].clone(),
                    syntax: digest("definition syntax", &(def.public, syntax)),
                    bindings: digest("resolved bindings", &bindings),
                });
            }
        }
        let mut resolution = definitions
            .iter()
            .filter(|d| Some(d.id) != entry)
            .map(|d| (&d.key, &d.syntax, &d.bindings))
            .collect::<Vec<_>>();
        resolution.sort_unstable();
        let resolution = digest(
            "resolution",
            &(
                resolution,
                entry.map(|id| &definitions[id].bindings),
                &packages[0].dependencies,
                &packages[1..],
                snapshots
                    .iter()
                    .filter(|snapshot| snapshot.id != files[&workspace.entry].snapshot)
                    .map(|snapshot| (&snapshot.module, &snapshot.exact_bytes))
                    .collect::<Vec<_>>(),
            ),
        );
        Self {
            dictionary: Sources {
                root: 0,
                packages,
                snapshots,
                definitions,
                sites: vec![],
                resolution,
            },
            files,
            site_ids: BTreeMap::new(),
            entry,
        }
    }

    pub(super) fn entry(&self) -> Option<usize> {
        self.entry
    }

    pub(super) fn paths(&self) -> Vec<PathBuf> {
        let mut paths = vec![PathBuf::new(); self.dictionary.snapshots.len()];
        for (path, file) in &self.files {
            paths[file.snapshot] = path.clone();
        }
        paths
    }

    pub(super) fn finish(self) -> Sources {
        self.dictionary
    }

    pub(super) fn site(
        &mut self,
        linked: &Linked,
        role: Role,
        line: usize,
        span: Option<&SourceSpan>,
    ) -> Option<usize> {
        let fragment = linked.observation_fragment(line);
        let (path, line) = linked.origin(line)?;
        let file = self.files.get(path)?;
        let snapshot = &self.dictionary.snapshots[file.snapshot];
        let line = line.checked_sub(1)?;
        let line_start = *snapshot.line_starts.get(line)?;
        let first = file.tokens.partition_point(|t| t.line < line);
        let located_span = span
            .and_then(|span| linked.observation_span(span))
            .or_else(|| {
                if role != Role::Contract {
                    return None;
                }
                if let Some(fragment) = fragment {
                    return Some(fragment.clone());
                }
                let start = file.tokens.get(first)?;
                let last = file.tokens[first..]
                    .iter()
                    .take_while(|t| t.line == line)
                    .last()?;
                Some(SourceSpan {
                    file: None,
                    line: line + 1,
                    start: start.column,
                    end: last.span.end - line_start,
                })
            });
        let located = located_span.and_then(|span| {
            let index = first
                + file.tokens[first..].partition_point(|t| (t.line, t.column) < (line, span.start));
            let start = file.tokens.get(index)?;
            let end_offset =
                file.tokens[index..].partition_point(|t| (t.line, t.column) < (line, span.end));
            let last = index + end_offset.checked_sub(1)?;
            let end = &file.tokens[last];
            (start.line == line
                && start.column == span.start
                && end.span.end == line_start + span.end)
                .then_some((index, last, span.start, span.end))
        });
        let key = (
            file.snapshot,
            role,
            line,
            located.map(|(_, _, start, end)| (start, end)),
        );
        if let Some(id) = self.site_ids.get(&key) {
            return Some(*id);
        }
        let owner = file
            .owners
            .get(&located.map_or(first, |(index, _, _, _)| index));
        let id = self.dictionary.sites.len();
        self.dictionary.sites.push(Site {
            id,
            snapshot: file.snapshot,
            definition: owner.map(|&(definition, _)| definition),
            role,
            location: match located {
                Some((index, _, start, end)) => {
                    let bytes = line_start + start..line_start + end;
                    if file.tokens[index].span == bytes {
                        Location::Token { line, bytes }
                    } else {
                        Location::Expression { line, bytes }
                    }
                }
                None => Location::Line { line },
            },
            tokens: located
                .zip(owner)
                .map(|((index, last, _, _), &(_, ordinal))| ordinal..ordinal + last - index + 1),
        });
        self.site_ids.insert(key, id);
        Some(id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Exact,
    Structural,
    Candidate,
    Unmatched,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Match {
    pub old: usize,
    pub new: Option<usize>,
    pub kind: MatchKind,
    pub dependency_drift: bool,
}

/// An explicit navigation hint from an external refactoring, scoped to the
/// two supplied dictionaries. Never authorizes event substitution.
#[derive(Clone, Copy, Debug)]
pub struct Rename {
    pub old_definition: usize,
    pub new_definition: usize,
}

impl Dictionary {
    /// Compare authored sites for navigation, independently of runtime or
    /// proof results. No structural matching from line-only locations.
    pub fn match_sites(&self, new: &Self, renames: &[Rename]) -> Vec<Match> {
        let (Some(old), Some(next)) = (&self.sources, &new.sources) else {
            return vec![];
        };
        if self.version != new.version {
            return vec![];
        }
        let dependency_drift = old.resolution != next.resolution;
        let mut proposed = Vec::new();
        for site in &old.sites {
            let found = if self.id == new.id && next.sites.get(site.id) == Some(site) {
                Some((site.id, MatchKind::Exact))
            } else {
                site.definition
                    .zip(site.tokens.as_ref())
                    .and_then(|(def_id, ordinal)| {
                        let def = old.definitions.get(def_id)?;
                        let mut matches = next.sites.iter().filter_map(|other| {
                            if other.role != site.role || other.tokens.as_ref() != Some(ordinal) {
                                return None;
                            }
                            let other_def = next.definitions.get(other.definition?)?;
                            if def.syntax != other_def.syntax || def.bindings != other_def.bindings
                            {
                                return None;
                            }
                            if def.key == other_def.key {
                                return Some((other.id, MatchKind::Structural));
                            }
                            renames
                                .iter()
                                .any(|r| {
                                    r.old_definition == def_id && r.new_definition == other_def.id
                                })
                                .then_some((other.id, MatchKind::Candidate))
                        });
                        let matched = matches.next()?;
                        matches.next().is_none().then_some(matched)
                    })
            };
            proposed.push((site.id, found));
        }
        // A many-to-one proposal is ambiguous for all proposed endpoints.
        let mut taken = BTreeSet::new();
        let duplicates: BTreeSet<_> = proposed
            .iter()
            .filter_map(|(_, found)| {
                let (id, _) = (*found)?;
                (!taken.insert(id)).then_some(id)
            })
            .collect();
        proposed
            .into_iter()
            .map(|(old, found)| {
                let found = found.filter(|(id, _)| !duplicates.contains(id));
                Match {
                    old,
                    new: found.map(|(id, _)| id),
                    kind: found.map_or(MatchKind::Unmatched, |(_, kind)| kind),
                    dependency_drift,
                }
            })
            .collect()
    }
}
