//! Bridge resolved helpers and scoped vector contracts to the graph frontend.
//! Replace only resolved references, never parameters, fields or comments.
use super::{Definition, Project, Target};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub struct Linked {
    helpers: BTreeMap<String, String>,
    pub source: String,
    origins: Vec<(PathBuf, usize)>,
    standalone: Option<PathBuf>,
}

impl Linked {
    pub fn standalone(file: &std::path::Path, source: String) -> Self {
        Self {
            helpers: BTreeMap::new(),
            source,
            origins: vec![],
            standalone: Some(file.into()),
        }
    }
    fn push(&mut self, file: &std::path::Path, line: usize, text: &str) {
        self.origins.push((file.to_owned(), line + 1));
        self.source.push_str(text);
        self.source.push('\n');
    }

    pub fn diagnostic(&self, message: String) -> String {
        if let Some((name, why)) = message
            .strip_prefix("helper ")
            .and_then(|s| s.split_once(':'))
            && let Some(origin) = self.helpers.get(name)
        {
            return format!("{origin}: helper contracts:{why}");
        }
        if let Some(file) = &self.standalone {
            return format!("{}: {message}", file.display());
        }
        if let Some((n, why)) = message
            .strip_prefix("line ")
            .and_then(|s| s.split_once(':'))
            && let Ok(line) = n.parse::<usize>()
            && let Some((file, original)) = line.checked_sub(1).and_then(|i| self.origins.get(i))
        {
            return format!("{}:line {original}:{why}", file.display());
        }
        message
    }
}

impl Project {
    pub fn specification_implementation(
        &self,
        name: &str,
        domain: &crate::Claim,
    ) -> crate::ImplementationClaims {
        use crate::{
            ClaimStatus::*,
            ImplementationClaims,
            inference::spec::{declared, implementation_claims},
        };
        let entry = &self.workspace.entry;
        let start = Target {
            module: entry.clone(),
            definition: Some(name.into()),
        };
        let Some(main) = self.definition(&start) else {
            return ImplementationClaims::unavailable(
                Inconclusive,
                "Selected definition was not resolved.",
            );
        };
        if main.is_hole() {
            return ImplementationClaims::unavailable(
                Missing,
                "The selected definition has no body.",
            );
        }
        let dependencies = self
            .reachable(&start)
            .into_iter()
            .filter(|target| self.definition(target).is_some_and(Definition::is_hole))
            .collect::<Vec<_>>();
        if !dependencies.is_empty() {
            let mut claims = ImplementationClaims::unavailable(
                Blocked,
                "Execution requires the named dependencies.",
            );
            let refs = &self.files[entry].references[name];
            if domain.status == Witnessed
                && let ([reference], [body], [dependency]) = (
                    refs.as_slice(),
                    main.body.as_slice(),
                    dependencies.as_slice(),
                )
                && reference.target == *dependency
                && forwards_input(main, &body.text, &reference.site.text)
                && let (Ok(caller), Ok(callee)) = (
                    main.claims_header(),
                    self.definition(dependency).unwrap().claims_header(),
                )
            {
                claims.assume_forwarded_contract(&caller, &callee);
            }
            claims.dependencies = dependencies;
            return claims;
        }
        // Do not test a body on inputs from an unsupported declaration.
        if matches!(domain.scope, crate::EvidenceScope::NoEvidence) {
            return ImplementationClaims::unavailable(
                Inconclusive,
                "The declaration is outside the supported input model.",
            );
        }
        if domain.status == Empty {
            return ImplementationClaims::unavailable(Blocked, "The input domain is empty.");
        }
        let graph = main.claims_header().and_then(|header| {
            let declaration = declared(&header)?;
            let linked = self.link_definition(entry, main)?;
            let graph = crate::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
            Ok((graph, declaration))
        });
        match graph {
            Ok((graph, declaration)) => implementation_claims(&graph, &declaration, domain),
            Err(reason) => ImplementationClaims::unavailable(Inconclusive, reason),
        }
    }

    /// Identify the resolved declarations used by a check. The statement
    /// proved by Lean has its own key, independent of source locations.
    pub fn verification_id(&self, start: &Target) -> Result<blake3::Hash, String> {
        let mut hash = blake3::Hasher::new_derive_key("tessera resolved check v1");
        let mut add = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        add(start.module.as_os_str().as_encoded_bytes());
        add(start.definition.as_deref().unwrap_or_default().as_bytes());
        for target in self.reachable(start) {
            let def = self
                .definition(&target)
                .ok_or("missing resolved definition")?;
            let file = &self.files[&target.module];
            add(target.module.as_os_str().as_encoded_bytes());
            let package = &self.workspace.packages[&file.package_root];
            add(file.module.edition.as_bytes());
            add(package.name.as_bytes());
            add(package.version.as_deref().unwrap_or_default().as_bytes());
            add(&serde_json::to_vec(def).map_err(|e| e.to_string())?);
            for r in &file.references[&def.name.text] {
                add(r.target.module.as_os_str().as_encoded_bytes());
                add(r
                    .target
                    .definition
                    .as_deref()
                    .unwrap_or_default()
                    .as_bytes());
            }
        }
        Ok(hash.finalize())
    }
    /// Re-exports keep their defining module and declaration identity.
    pub fn public_definitions(&self) -> BTreeSet<Target> {
        self.files[&self.workspace.entry]
            .bindings
            .values()
            .filter(|b| b.public && b.target.definition.is_some())
            .map(|b| b.target.clone())
            .collect()
    }

    pub fn learning_graph(&self, target: &Target) -> Result<crate::Graph, String> {
        let def = self
            .definition(target)
            .ok_or("missing learning definition")?;
        let linked = self.link_definition(&target.module, def)?;
        let graph = crate::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
        graph
            .validate_promises(false)
            .map_err(|e| format!("{}:{}: {e}", target.module.display(), def.name.text))?;
        Ok(graph)
    }

    pub fn definition(&self, target: &Target) -> Option<&Definition> {
        let name = target.definition.as_ref()?;
        self.files
            .get(&target.module)?
            .module
            .definitions
            .iter()
            .find(|d| d.name.text == *name)
    }

    pub fn link(&self) -> Result<Linked, String> {
        self.link_entry(None, true)
    }

    pub fn link_entry(&self, only: Option<&str>, package_path: bool) -> Result<Linked, String> {
        let entry = &self.workspace.entry;
        let root = &self.workspace.packages[&self.workspace.root];
        if package_path
            && root.version.is_some()
            && (root.main.as_ref() != Some(entry) || only.is_some())
        {
            return Err(format!(
                "{}: package execution requires src/main.tes",
                entry.display()
            ));
        }
        let defs = &self.files[entry].module.definitions;
        let main = if let Some(name) = only {
            defs.iter()
                .find(|d| d.name.text == name)
                .ok_or_else(|| format!("{}: no local definition '{name}'", entry.display()))?
        } else {
            defs.iter()
                .find(|d| d.name.text == "main")
                .or_else(|| root.version.is_none().then(|| defs.last()).flatten())
                .ok_or_else(|| format!("{}: missing main definition", entry.display()))?
        };
        self.link_definition(entry, main)
    }

    pub fn link_definition(
        &self,
        entry: &std::path::Path,
        main: &Definition,
    ) -> Result<Linked, String> {
        let start = Target {
            module: entry.to_owned(),
            definition: Some(main.name.text.clone()),
        };
        let reachable = self.reachable(&start);
        for target in &reachable {
            let def = self
                .definition(target)
                .ok_or("missing resolved definition")?;
            if def.is_hole() {
                return Err(format!(
                    "{}:{}: {} has no implementation (← ?)",
                    target.module.display(),
                    def.name.line + 1,
                    def.name.text
                ));
            }
        }
        self.lower(start, main, reachable, true)
    }

    pub fn reachable(&self, start: &Target) -> BTreeSet<Target> {
        let mut work = vec![start.clone()];
        let mut reachable = BTreeSet::new();
        while let Some(target) = work.pop() {
            if !reachable.insert(target.clone()) {
                continue;
            }
            if let Some(def) = self.definition(&target) {
                work.extend(
                    self.files[&target.module].references[&def.name.text]
                        .iter()
                        .map(|r| r.target.clone()),
                );
            }
        }
        reachable
    }

    fn lower(
        &self,
        start: Target,
        main: &Definition,
        mut reachable: BTreeSet<Target>,
        check_helpers: bool,
    ) -> Result<Linked, String> {
        let entry = start.module.clone();
        let vector = main.vector_signature()?.is_some();
        let array_signature = !main.signature.is_empty() && !vector;
        for target in reachable.iter() {
            let def = self
                .definition(target)
                .ok_or("missing resolved definition")?;
            let loc = || {
                format!(
                    "{}:{}: {}",
                    target.module.display(),
                    def.name.line + 1,
                    def.name.text
                )
            };
            if !def.signature.is_empty()
                && def.vector_signature()?.is_none()
                && ((target != &start && def.integer_vector()?.is_none()) || def.spec.is_some())
            {
                return Err(format!(
                    "{}: execution of module signatures and contracts is not supported yet",
                    loc()
                ));
            }
            if def.parameters.as_ref().is_some_and(Vec::is_empty) {
                return Err(format!(
                    "{}: nullary execution is unsupported; main() takes no implicit input",
                    loc()
                ));
            }
            if def.parameters.as_ref().is_some_and(|p| p.len() != 1)
                && !(array_signature && target == &start)
            {
                return Err(format!(
                    "{}: module execution currently requires unary definitions",
                    loc()
                ));
            }
        }
        // Use a fresh prefix so even unresolved source tokens cannot capture
        // generated helper names. Keep one name per origin through re-exports.
        let mut prefix = "tesMod".to_string();
        while self
            .files
            .values()
            .flat_map(|m| &m.module.definitions)
            .any(|d| {
                d.parameters
                    .iter()
                    .flatten()
                    .chain(&d.body)
                    .any(|p| p.text.contains(&prefix))
            })
        {
            prefix.push('_');
        }
        reachable.remove(&start);
        let order: Vec<_> = reachable.into_iter().chain([start]).collect();
        let ids: BTreeMap<_, _> = order
            .iter()
            .enumerate()
            .map(|(i, t)| (t, format!("{prefix}{i}")))
            .collect();
        let mut out = Linked {
            helpers: ids
                .iter()
                .map(|(t, id)| {
                    let def = self.definition(t).unwrap();
                    (
                        id.clone(),
                        format!(
                            "{}:{}: {}",
                            t.module.display(),
                            def.name.line + 1,
                            def.name.text
                        ),
                    )
                })
                .collect(),
            standalone: None,
            source: String::new(),
            origins: vec![],
        };
        if array_signature {
            let signature = if let Some(sig) = main.integer_vector()? {
                let input = sig.input.replace(" _", " n");
                format!(": {input} → {}", sig.result)
            } else {
                main.signature
                    .iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            out.push(
                &entry,
                main.signature[0].line,
                &format!("{} {signature}", ids[order.last().unwrap()]),
            );
        }
        for target in &order {
            let def = self.definition(target).unwrap();
            let helper = (Some(target) != order.last()).then(|| ids[target].as_str());
            let clauses = def
                .predicates(helper)
                .map_err(|e| format!("{}: {e}", target.module.display()))?;
            if !clauses.is_empty() && array_signature {
                return Err("typed entry with helper contracts is unsupported".into());
            }
            for (c, text) in def.clauses.iter().zip(clauses) {
                out.push(&target.module, c.line, &text);
            }
        }
        for target in &order {
            let file = &target.module;
            let def = self.definition(target).unwrap();
            let params = def
                .parameters
                .as_ref()
                .map(|p| {
                    format!(
                        "({})",
                        p.iter()
                            .map(|v| v.text.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
                .unwrap_or_default();
            out.push(file, def.name.line, &format!("{}{} ←", ids[target], params));
            let refs = &self.files[file].references[&def.name.text];
            for part in &def.body {
                let mut text = part.text.clone();
                for r in refs.iter().rev().filter(|r| r.site.line == part.line) {
                    text.replace_range(
                        r.site.start - part.start..r.site.end - part.start,
                        &ids[&r.target],
                    );
                }
                out.push(file, part.line, &format!("  {text}"));
            }
        }
        let typed_helpers: Vec<_> = order
            .iter()
            .take(order.len() - 1)
            .filter(|t| !self.definition(t).unwrap().signature.is_empty())
            .collect();
        if vector || !typed_helpers.is_empty() {
            if crate::composite::arrays::recognized(&out.source) {
                return Err(format!(
                    "{}:{}: vector signature cannot cross into an array-only operation",
                    entry.display(),
                    main.name.line + 1
                ));
            }
            let mut calls = vec![];
            let capture = (!typed_helpers.is_empty()).then_some(&mut calls);
            let (graph, input) = if !crate::report_header(&out.source)
                && crate::composite::Program::uses_extensions(&out.source)
            {
                crate::types::parse_calls(&out.source, capture).map_err(|e| out.diagnostic(e))?
            } else {
                (
                    crate::parse_calls(&out.source, capture).map_err(|e| out.diagnostic(e))?,
                    crate::types::Input::default(),
                )
            };
            main.validate_candidate(&graph)
                .map_err(|e| format!("{}:{}: {e}", entry.display(), main.name.line + 1))?;
            let mut inputs = BTreeMap::new();
            for t in typed_helpers {
                let def = self.definition(t).unwrap();
                // Check each declaration on an arbitrary vector, not just its
                // specialization at this call site.
                if check_helpers {
                    self.lower(t.clone(), def, self.reachable(t), false)?;
                }
                let sig = def.integer_vector()?.ok_or("missing vector signature")?;
                inputs.insert(
                    ids[t].as_str(),
                    (
                        format!(
                            "{}:{}: {}",
                            t.module.display(),
                            def.name.line + 1,
                            def.name.text
                        ),
                        sig.input,
                    ),
                );
            }
            if !inputs.is_empty() {
                crate::types::check_module_inputs(&graph, input, &calls, &inputs)
                    .map_err(|e| out.diagnostic(e))?;
            }
        }
        Ok(out)
    }
}

fn forwards_input(main: &Definition, body: &str, callee: &str) -> bool {
    let Some([param]) = main.parameters.as_deref() else {
        return main.parameters.is_none() && body == callee;
    };
    if body
        .strip_prefix(callee)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace) && rest.trim() == param.text)
    {
        return true;
    }
    let compact = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let body = compact(body);
    let callee = compact(callee);
    body == format!("{callee}({})", param.text) || body == format!("{}→{callee}", param.text)
}
