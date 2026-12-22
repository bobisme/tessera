//! User-facing declarations, projected from the resolver without publishing
//! implementation bodies or treating an unchecked contract as evidence.
use super::{AliasHop, EffectSummary, Fragment, Project, Target, stdlib};
use crate::types;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

/// A locator is valid only against the exact bytes that were resolved.
#[derive(Debug, Serialize)]
pub struct InterfaceSource<'a> {
    pub module: &'a Path,
    pub declaration: &'a Fragment,
    pub snapshot: String,
}

impl InterfaceSource<'_> {
    pub fn matches(&self, source: &str) -> bool {
        blake3::hash(source.as_bytes()).to_hex().as_str() == self.snapshot
    }
}

#[derive(Serialize)]
pub struct InterfaceItem<'a> {
    pub name: String,
    pub origin: &'a Target,
    pub edition: &'static str,
    pub alias_chain: Vec<AliasHop>,
    pub docs: &'a [Fragment],
    #[serde(skip)]
    pub(super) doc_module: &'a Path,
    pub source: Option<InterfaceSource<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<&'a super::codec::Schema>,
    #[serde(skip)]
    public: bool,
    #[serde(flatten)]
    pub declaration: Declaration<'a>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Declaration<'a> {
    Namespace,
    Variant {
        declaration: &'a Fragment,
        opaque: bool,
        #[serde(skip_serializing_if = "<[_]>::is_empty")]
        parameters: &'a [String],
        #[serde(skip_serializing_if = "Option::is_none")]
        cases: Option<&'a [super::variants::Case]>,
    },
    Constructor {
        variant: &'a str,
        payload: &'a [Fragment],
    },
    TypeAlias {
        declaration: &'a Fragment,
        body: &'a Fragment,
        #[serde(skip_serializing_if = "Option::is_none")]
        expanded: Option<String>,
    },
    Definition {
        declaration: &'a Fragment,
        parameters: &'a Option<Vec<Fragment>>,
        signature: &'a [Fragment],
        #[serde(skip_serializing_if = "Option::is_none")]
        expanded: Option<String>,
        inferred_signature: Option<String>,
        clauses: &'a [Fragment],
        inferred_requirements: BTreeSet<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        inferred_shape_bindings: Vec<String>,
        hole: bool,
        effects: &'a EffectSummary,
        evidence: Evidence,
        target_support: BTreeMap<&'static str, TargetSupport>,
    },
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Evidence {
    Unresolved,
    Missing,
    Conditional {
        dependencies: Vec<String>,
        hidden_dependencies: usize,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetSupport {
    Eligible,
    Unsupported,
    Unknown,
    Blocked,
}

impl TargetSupport {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::Unsupported => "unsupported",
            Self::Unknown => "unknown",
            Self::Blocked => "blocked",
        }
    }
}

fn fragments(parts: &[Fragment], separator: &str) -> String {
    parts
        .iter()
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join(separator)
}

impl Project {
    pub fn interface_source(&self, target: &Target) -> Option<InterfaceSource<'_>> {
        let resolved = self.files.get(&target.module)?;
        let def = self.definition(target)?;
        Some(InterfaceSource {
            module: &resolved.module.file,
            declaration: &def.name,
            snapshot: resolved.snapshot.to_hex().to_string(),
        })
    }

    pub fn public_interface(
        &self,
        module: &Path,
        expanded: bool,
    ) -> Result<Vec<InterfaceItem<'_>>, String> {
        self.files
            .get(module)
            .ok_or("unknown interface module")?
            .bindings
            .iter()
            .filter(|(_, binding)| binding.public)
            .map(|(name, _)| self.interface_item(module, name, false, expanded))
            .collect()
    }

    /// `internal` allows the editor to describe a locally visible name,
    /// including a private import. Namespace members still have to be public.
    pub fn interface_item(
        &self,
        module: &Path,
        name: &str,
        internal: bool,
        expanded: bool,
    ) -> Result<InterfaceItem<'_>, String> {
        let mut file = module;
        let mut chain = Vec::new();
        let mut current = None;
        let mut parts = name.split('.').map(str::trim).enumerate().peekable();
        while let Some((index, part)) = parts.next() {
            let resolved = self.files.get(file).ok_or("unknown interface module")?;
            let binding = resolved
                .bindings
                .get(part)
                .filter(|binding| binding.public || (index == 0 && internal))
                .ok_or_else(|| format!("no visible interface name '{part}'"))?;
            if binding.target.definition.is_some() && parts.peek().is_some() {
                return Err(format!("'{part}' is not a namespace"));
            }
            chain.push(AliasHop {
                module: file.to_owned(),
                name: part.into(),
            });
            chain.extend_from_slice(&binding.upstream);
            current = Some((file, binding));
            file = &binding.target.module;
        }
        let (scope, binding) = current.ok_or("empty interface name")?;
        let origin = &binding.target;
        let resolved = &self.files[&origin.module];
        let mut item = InterfaceItem {
            name: name.to_owned(),
            origin,
            edition: resolved.module.edition,
            alias_chain: chain,
            docs: &[],
            doc_module: &origin.module,
            source: None,
            codec: resolved
                .codecs
                .get(origin.definition.as_deref().unwrap_or("")),
            public: binding.public,
            declaration: Declaration::Namespace,
        };
        let Some(def) = self.definition(origin) else {
            for hop in &item.alias_chain {
                let owner = &self.files[&hop.module];
                let site = &owner.bindings[&hop.name].site;
                if let Some(import) = owner
                    .module
                    .imports
                    .iter()
                    .find(|import| import.path[0].line == site.line && !import.docs.is_empty())
                {
                    item.docs = &import.docs;
                    item.doc_module = &owner.module.file;
                    break;
                }
            }
            return Ok(item);
        };
        item.docs = &def.docs;
        item.source = self.interface_source(origin);
        if let Some(variant) = &def.variant {
            item.declaration = Declaration::Variant {
                declaration: &def.name,
                opaque: variant.opaque,
                parameters: &variant.parameters,
                cases: (!variant.opaque).then_some(&variant.cases),
            };
            return Ok(item);
        }
        if let Some((owner, case)) = self.constructor(resolved, origin) {
            item.declaration = Declaration::Constructor {
                variant: &owner.name.text,
                payload: &case.payload,
            };
            return Ok(item);
        }
        if let Some(body) = &def.type_alias {
            item.declaration = Declaration::TypeAlias {
                declaration: &def.name,
                body,
                expanded: if expanded {
                    self.expanded_alias(&origin.module, def)?
                } else {
                    None
                },
            };
            return Ok(item);
        }
        let hole = def.is_hole();
        let evidence = if hole {
            Evidence::Missing
        } else {
            self.interface_evidence(module, scope, name, origin)?
        };
        let blocked = !matches!(evidence, Evidence::Unresolved);
        let linked = (!blocked && stdlib::source(&origin.module).is_none())
            .then(|| self.link_definition(&origin.module, def).ok())
            .flatten();
        let program = linked
            .as_ref()
            .and_then(|link| link.composite_program().ok());
        let ordered = linked.as_ref().is_some_and(|link| link.has_host_calls());
        let arrays = expanded
            .then(|| program.as_ref()?.array_interface())
            .flatten();
        let (inferred_signature, inferred_requirements) = arrays
            .map(|(signature, requirements)| (Some(signature), requirements))
            .or_else(|| {
                linked
                    .as_ref()
                    .and_then(|link| types::interface_type(&link.source).ok())
                    .map(|(signature, requirements)| {
                        (def.signature.is_empty().then_some(signature), requirements)
                    })
            })
            .unwrap_or_default();
        let target_support = ["cpu", "cuda", "cuda-tree", "cublas"]
            .into_iter()
            .map(|target| {
                let support = if blocked {
                    TargetSupport::Blocked
                } else if ordered {
                    TargetSupport::Unsupported
                } else if let Some(program) = &program {
                    let eligible = if target == "cpu" {
                        program.rust().is_ok()
                    } else {
                        program.gpu_rust(target).is_ok()
                    };
                    if eligible {
                        TargetSupport::Eligible
                    } else {
                        TargetSupport::Unsupported
                    }
                } else {
                    TargetSupport::Unknown
                };
                (target, support)
            })
            .collect();
        let effects = self.effects(origin).ok_or("missing interface effects")?;
        item.declaration = Declaration::Definition {
            declaration: &def.name,
            parameters: &def.parameters,
            signature: &def.signature,
            expanded: if expanded && !def.signature.is_empty() {
                Some(fragments(
                    &self.with_expanded_signature(&origin.module, def)?.signature,
                    " ",
                ))
            } else {
                None
            },
            inferred_signature,
            clauses: &def.clauses,
            inferred_requirements,
            inferred_shape_bindings: if expanded {
                program
                    .as_ref()
                    .map_or_else(Vec::new, |program| program.array_call_bindings())
            } else {
                vec![]
            },
            hole,
            effects,
            evidence,
            target_support,
        };
        Ok(item)
    }

    fn interface_evidence(
        &self,
        module: &Path,
        scope: &Path,
        spelling: &str,
        origin: &Target,
    ) -> Result<Evidence, String> {
        // Contract predicates have their own references. Their missing bodies
        // make evidence conditional even when the executable body is complete.
        let mut missing = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut pending = vec![origin.clone()];
        while let Some(target) = pending.pop() {
            if !visited.insert(target.clone()) {
                continue;
            }
            let Some(def) = self.definition(&target) else {
                continue;
            };
            if def.is_hole() && !self.has_host_provider(&target) {
                missing.insert(target);
                continue;
            }
            let resolved = &self.files[&target.module];
            pending.extend(
                resolved.references[&def.name.text]
                    .iter()
                    .map(|r| r.target.clone()),
            );
            pending.extend(
                self.predicate_calls(resolved, def)?
                    .into_iter()
                    .map(|r| r.target),
            );
        }
        if missing.is_empty() {
            return Ok(Evidence::Unresolved);
        }
        let mut hidden_dependencies = 0;
        let mut dependencies = Vec::new();
        let visible_name = |file: &Path, target: &Target| {
            self.files[file]
                .bindings
                .iter()
                .find_map(|(name, b)| (b.public && &b.target == target).then_some(name))
        };
        for target in missing {
            if let Some(name) = visible_name(module, &target) {
                dependencies.push(name.clone());
            } else if let Some((prefix, _)) = spelling.rsplit_once('.')
                && let Some(name) = visible_name(scope, &target)
            {
                dependencies.push(format!("{prefix}.{name}"));
            } else {
                hidden_dependencies += 1;
            }
        }
        dependencies.sort();
        Ok(Evidence::Conditional {
            dependencies,
            hidden_dependencies,
        })
    }
}

pub(super) fn prose_line(doc: &Fragment) -> &str {
    doc.text
        .strip_prefix("## ")
        .or_else(|| doc.text.strip_prefix("##"))
        .unwrap_or(&doc.text)
}

/// Parameters with their types, as in `(x: Int) → Int`. Types that do not
/// split into one per parameter stay together after a colon.
fn header(parameters: Option<&[Fragment]>, signature: &str) -> String {
    let Some(parameters) = parameters else {
        return if signature.is_empty() {
            String::new()
        } else {
            format!(" {signature}")
        };
    };
    let mut halves = crate::products::split(signature.trim_start_matches(':'), '→');
    let input = halves.next().unwrap_or_default();
    let output = halves.collect::<Vec<_>>().join(" → ");
    let types: Vec<_> = crate::products::split(input, '×').collect();
    if !output.is_empty() && parameters.is_empty() && input == "()" {
        format!("() → {output}")
    } else if !output.is_empty() && types.len() == parameters.len() {
        let typed: Vec<_> = parameters
            .iter()
            .zip(types)
            .map(|(name, ty)| format!("{}: {ty}", name.text))
            .collect();
        format!("({}) → {output}", typed.join(", "))
    } else if signature.is_empty() {
        format!("({})", fragments(parameters, ", "))
    } else {
        format!("({}) {signature}", fragments(parameters, ", "))
    }
}

impl InterfaceItem<'_> {
    fn prose(&self) -> String {
        self.docs
            .iter()
            .map(prose_line)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn text(&self) -> String {
        self.render(false)
    }

    pub fn text_with_witnesses(&self) -> String {
        self.render(true)
    }

    fn render(&self, witnesses: bool) -> String {
        let prose = self.prose();
        let details = self.details(&self.name, |path| path.display().to_string(), witnesses);
        if prose.is_empty() {
            details
        } else {
            format!("{prose}\n\n{details}")
        }
    }

    pub(super) fn details(
        &self,
        name: &str,
        display: impl Fn(&Path) -> String,
        witnesses: bool,
    ) -> String {
        let mut out = String::new();
        let visibility = if self.public { "pub " } else { "" };
        match &self.declaration {
            Declaration::Namespace => writeln!(
                out,
                "{visibility}use {} as {name}",
                display(&self.origin.module)
            )
            .unwrap(),
            Declaration::TypeAlias { body, expanded, .. } => {
                writeln!(
                    out,
                    "{visibility}type {name} ← {}",
                    expanded.as_deref().unwrap_or(&body.text)
                )
                .unwrap();
                if let Some(codec) = self.codec {
                    writeln!(
                        out,
                        "  codec {} ({}) {}",
                        codec.version(),
                        codec.format(),
                        codec.layout()
                    )
                    .unwrap();
                }
            }
            Declaration::Variant {
                opaque,
                parameters,
                cases,
                ..
            } => {
                let modifier = if *opaque { "opaque " } else { "" };
                write!(out, "{visibility}{modifier}type {name}").unwrap();
                if !parameters.is_empty() {
                    write!(out, "[{}]", parameters.join(", ")).unwrap();
                }
                if let Some(cases) = cases {
                    let cases = cases
                        .iter()
                        .map(|case| {
                            format!("{}({})", case.name.text, fragments(&case.payload, ", "))
                        })
                        .collect::<Vec<_>>()
                        .join(" | ");
                    write!(out, " ← {cases}").unwrap();
                }
                out.push('\n');
            }
            Declaration::Constructor { variant, payload } => {
                writeln!(
                    out,
                    "{visibility}{name}({}) : {variant}",
                    fragments(payload, ", ")
                )
                .unwrap();
            }
            Declaration::Definition {
                parameters,
                signature,
                expanded,
                inferred_signature,
                clauses,
                inferred_requirements,
                inferred_shape_bindings,
                effects,
                evidence,
                target_support,
                ..
            } => {
                let signature = expanded
                    .clone()
                    .unwrap_or_else(|| fragments(signature, " "));
                let header = header(parameters.as_deref(), &signature);
                writeln!(out, "{visibility}{name}{header}").unwrap();
                if let Some(signature) = inferred_signature {
                    writeln!(out, "Inferred signature: {signature}").unwrap();
                }
                if !clauses.is_empty() {
                    writeln!(out, "  spec").unwrap();
                }
                for clause in *clauses {
                    writeln!(out, "    {}", clause.text).unwrap();
                }
                for condition in inferred_requirements {
                    writeln!(out, "Inferred runtime condition: {condition}").unwrap();
                }
                for binding in inferred_shape_bindings {
                    writeln!(out, "Inferred shape binding: {binding}").unwrap();
                }
                if witnesses {
                    writeln!(out, "{}", effects.with_witnesses()).unwrap();
                } else {
                    writeln!(out, "{effects}").unwrap();
                }
                match evidence {
                    Evidence::Unresolved => writeln!(out, "Evidence: unresolved").unwrap(),
                    Evidence::Missing => {
                        writeln!(out, "Evidence: implementation missing (← ?)").unwrap()
                    }
                    Evidence::Conditional {
                        dependencies,
                        hidden_dependencies,
                    } => {
                        writeln!(out, "Evidence: conditional on missing implementations").unwrap();
                        for dependency in dependencies {
                            writeln!(out, "  assumes the declared interface of {dependency}")
                                .unwrap();
                        }
                        if *hidden_dependencies != 0 {
                            writeln!(out, "  {hidden_dependencies} inaccessible dependencies")
                                .unwrap();
                        }
                    }
                }
                write!(out, "Targets (code generation):").unwrap();
                for (target, support) in target_support {
                    write!(out, " {target}={}", support.label()).unwrap();
                }
                out.push('\n');
            }
        }
        if self.alias_chain.len() > 1 || self.origin.definition.is_none() {
            let hops = self
                .alias_chain
                .iter()
                .map(|hop| format!("{}@{}", hop.name, display(&hop.module)));
            writeln!(out, "Alias chain: {}", hops.collect::<Vec<_>>().join(" → ")).unwrap();
        }
        if let Some(source) = &self.source {
            writeln!(
                out,
                "Source: {}:{}:{} (snapshot {})",
                display(source.module),
                source.declaration.line + 1,
                source.declaration.start + 1,
                source.snapshot
            )
            .unwrap();
        }
        out.trim_end().to_owned()
    }
}
