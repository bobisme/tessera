//! Fingerprint the resolved declarations that a local proof application uses.
use super::{Definition, Fragment, Linked, Project, Target};
use crate::{
    Graph,
    source::{Kind, scan},
    verification::{Application, proof_digest},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn fragments(parts: &[Fragment]) -> Vec<Vec<&str>> {
    parts
        .iter()
        .map(|part| {
            scan(&part.text)
                .tokens
                .into_iter()
                .filter(|token| !matches!(token.kind, Kind::Comment | Kind::Doc))
                .map(|token| &part.text[token.span])
                .collect()
        })
        .collect()
}

fn header(def: &Definition) -> Value {
    json!([
        def.parameters.as_deref().map(fragments),
        fragments(&def.signature),
        def.effects.as_deref().map(fragments),
        def.no_suspend.is_some(),
        def.spec.is_some(),
    ])
}

impl Project {
    /// Lower once, rediscover current proof sites, and attach a dependency key
    /// to each application. The complete native suite snapshot is separate.
    pub fn proof_applications(
        &self,
        start: &Target,
        linked: &Linked,
    ) -> Result<(Graph, Vec<Application>), String> {
        let mut calls = vec![];
        let graph = crate::parse_calls(&linked.source, Some(&mut calls))
            .map_err(|error| linked.diagnostic(error.into()))?;
        let entry = self.definition(start).ok_or("missing proof entry")?;
        let mut names = BTreeMap::new();
        let mut declarations = BTreeMap::new();
        for call in &calls {
            if names.contains_key(call.name.as_str()) {
                continue;
            }
            let target = linked
                .definition_target(&call.name)
                .ok_or("missing resolved proof dependency")?;
            names.insert(
                call.name.as_str(),
                self.proof_closure(target, &mut declarations)?,
            );
        }

        // Headers can depend on type aliases even when no operation is
        // emitted for them. Bind those dependencies at the entry boundary.
        let types = self.files[&start.module].references[&entry.name.text]
            .iter()
            .filter(|reference| {
                self.definition(&reference.target)
                    .is_some_and(Definition::is_type_declaration)
            })
            .map(|reference| self.proof_closure(&reference.target, &mut declarations))
            .collect::<Result<Vec<_>, _>>()?;
        let context = proof_digest(&json!([self.proof_owner(start), header(entry), types]));
        let applications = graph.proof_applications(&context, &calls, &names);
        Ok((graph, applications))
    }

    fn proof_owner(&self, target: &Target) -> Value {
        let root = &self.files[&target.module].package_root;
        let package = &self.workspace.packages[root];
        let local_path = |path: &std::path::Path| {
            path.strip_prefix(&self.workspace.root)
                .unwrap_or(path)
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        };
        json!([
            local_path(root),
            local_path(&target.module),
            &target.definition,
            package.name,
            package.version,
            package.edition,
            self.workspace.observation_git.get(root).map(|git| (
                &git.origin,
                &git.commit,
                git.subtree.as_os_str().as_encoded_bytes(),
            )),
        ])
    }

    fn proof_closure(
        &self,
        target: &Target,
        declarations: &mut BTreeMap<Target, String>,
    ) -> Result<String, String> {
        let mut closure = Vec::new();
        for dependency in self.reachable(target) {
            let digest = match declarations.entry(dependency.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let def = self
                        .definition(&dependency)
                        .ok_or("missing resolved proof dependency")?;
                    let edges = self.files[&dependency.module].references[&def.name.text]
                        .iter()
                        .map(|reference| self.proof_owner(&reference.target))
                        .collect::<Vec<_>>();
                    entry.insert(proof_digest(&json!([
                        self.proof_owner(&dependency),
                        header(def),
                        fragments(&def.clauses),
                        fragments(&def.body),
                        def.type_alias
                            .as_ref()
                            .map(|part| fragments(std::slice::from_ref(part))),
                        edges,
                    ])))
                }
            };
            closure.push(digest.clone());
        }
        closure.sort_unstable();
        Ok(proof_digest(&json!([self.proof_owner(target), closure])))
    }
}
