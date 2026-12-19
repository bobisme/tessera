//! Bridge resolved, unannotated helpers to the existing single-file frontend.
//! Replace only resolved references, never parameters, fields or comments.
use super::{Definition, Project, Target};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub struct Linked {
    pub source: String,
    origins: Vec<(PathBuf, usize)>,
    standalone: Option<PathBuf>,
}

impl Linked {
    pub fn standalone(file: &std::path::Path, source: String) -> Self {
        Self {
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
        let entry = &self.workspace.entry;
        let root = &self.workspace.packages[&self.workspace.root];
        if root.version.is_some() && root.main.as_ref() != Some(entry) {
            return Err(format!(
                "{}: package execution requires src/main.tes",
                entry.display()
            ));
        }
        let defs = &self.files[entry].module.definitions;
        let main = defs
            .iter()
            .find(|d| d.name.text == "main")
            .or_else(|| root.version.is_none().then(|| defs.last()).flatten())
            .ok_or_else(|| format!("{}: missing main definition", entry.display()))?;
        let start = Target {
            module: entry.clone(),
            definition: Some(main.name.text.clone()),
        };
        let mut work = vec![start.clone()];
        let mut reachable = BTreeSet::new();
        while let Some(target) = work.pop() {
            if !reachable.insert(target.clone()) {
                continue;
            }
            let def = self
                .definition(&target)
                .ok_or("missing resolved definition")?;
            let loc = || {
                format!(
                    "{}:{}: {}",
                    target.module.display(),
                    def.name.line + 1,
                    def.name.text
                )
            };
            if def.is_hole() {
                return Err(format!("{} has no implementation (← ?)", loc()));
            }
            if def.spec.is_some() || !def.signature.is_empty() {
                return Err(format!(
                    "{}: execution of module signatures and contracts is not supported yet",
                    loc()
                ));
            }
            if def.parameters.as_ref().is_some_and(|p| p.len() != 1) {
                return Err(format!(
                    "{}: module execution currently requires unary definitions",
                    loc()
                ));
            }
            work.extend(
                self.files[&target.module].references[&def.name.text]
                    .iter()
                    .map(|r| r.target.clone()),
            );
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
            standalone: None,
            source: String::new(),
            origins: vec![],
        };
        for target in &order {
            let file = &target.module;
            let def = self.definition(target).unwrap();
            let params = def
                .parameters
                .as_ref()
                .map(|p| format!("({})", p[0].text))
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
        Ok(out)
    }
}
