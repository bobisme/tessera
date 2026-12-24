use super::{Definition, Fragment, Project, Target};
use crate::source::{self, Kind};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// A label in a record is not a reference; a dotted path may cross namespaces.
pub(crate) fn type_paths(part: &Fragment) -> Vec<Vec<Fragment>> {
    let tokens = source::scan(&part.text).tokens;
    let word = |i: usize| &part.text[tokens[i].span.clone()];
    let mut paths = vec![];
    let mut i = 0;
    while i < tokens.len() {
        // These binders are local to the signature, not module references.
        if matches!(word(i), "Type" | "Nominal")
            && tokens
                .get(i + 1)
                .is_some_and(|token| token.kind == Kind::Name)
        {
            i += 2;
            continue;
        }
        // An extent has its own expression resolver. Its helper names are
        // values even when the extent appears in a constructor payload.
        if word(i) == "extent" && i + 1 < tokens.len() && word(i + 1) == "(" {
            let mut depth = 1;
            i += 2;
            while i < tokens.len() && depth > 0 {
                match word(i) {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        if tokens[i].kind != Kind::Name || (i + 1 < tokens.len() && word(i + 1) == ":") {
            i += 1;
            continue;
        }
        let mut path = vec![];
        loop {
            let span = tokens[i].span.clone();
            path.push(part.part(span));
            i += 1;
            if i + 1 >= tokens.len() || word(i) != "." || tokens[i + 1].kind != Kind::Name {
                break;
            }
            i += 1;
        }
        paths.push(path);
    }
    paths
}

impl Project {
    pub(super) fn uses_secret_types(&self, reachable: &BTreeSet<Target>) -> Result<bool, String> {
        for target in reachable {
            let def = self
                .definition(target)
                .ok_or("missing resolved definition")?;
            if self
                .with_expanded_signature(&target.module, def)?
                .has_secret_signature()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn validate_public_types(&self, file: &Path) -> Result<(), String> {
        let resolved = &self.files[file];
        for def in resolved.module.definitions.iter().filter(|def| def.public) {
            for part in def.signature.iter().chain(
                def.type_parts()
                    .filter(|_| !def.variant.as_ref().is_some_and(|v| v.opaque)),
            ) {
                for path in type_paths(part) {
                    let Some(binding) = resolved.bindings.get(&path[0].text) else {
                        continue;
                    };
                    if let Some(reference) = self.resolve_reference(resolved, &path)?
                        && !binding.public
                        && self
                            .definition(&reference.target)
                            .is_some_and(|d| d.type_alias.is_some())
                    {
                        return Err(format!(
                            "{}: public declaration '{}' exposes private type path '{}'",
                            super::resolve::location(file, &reference.site),
                            def.name.text,
                            reference.site.text
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn expand_part(
        &self,
        file: &Path,
        part: &Fragment,
        depth: usize,
        nominals: &BTreeMap<Target, String>,
    ) -> Result<String, String> {
        if depth >= 96 {
            return Err("structural type alias nesting is too deep".into());
        }
        let resolved = &self.files[file];
        let evaluated = self.expand_extents(file, part)?;
        let part = evaluated.as_ref().unwrap_or(part);
        let mut expanded = String::new();
        let mut cursor = 0;
        for path in type_paths(part) {
            if !resolved.bindings.contains_key(&path[0].text) {
                continue;
            }
            let Some(reference) = self.resolve_reference(resolved, &path)? else {
                continue;
            };
            let Some(def) = self
                .definition(&reference.target)
                .filter(|d| d.type_alias.is_some())
            else {
                continue;
            };
            if reference.site.end != path.last().unwrap().end {
                return Err(format!(
                    "'{}' is a type alias and has no members",
                    reference.site.text
                ));
            }
            let site = &reference.site;
            let start = part.offset(site.line, site.start);
            let end = start + (site.end - site.start);
            expanded.push_str(&part.text[cursor..start]);
            if def.variant.is_some() {
                expanded.push_str(
                    nominals
                        .get(&reference.target)
                        .unwrap_or(&reference.site.text),
                );
            } else {
                let body = self.expand_part(
                    &reference.target.module,
                    def.type_alias.as_ref().unwrap(),
                    depth + 1,
                    nominals,
                )?;
                // `Option Row` with `Row ← Seq Int` means `Option (Seq Int)`.
                let argument = part.text[..start]
                    .trim_end()
                    .ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | ')' | ']' | '⟩'));
                // `Test × Int` with `Test ← Int → Bool` means `(Int → Bool) × Int`.
                let grouped = crate::products::arrow(&body).is_some()
                    || argument
                        && crate::products::split_where(&body, char::is_whitespace).count() > 1;
                if grouped {
                    expanded.push_str(&format!("({body})"));
                } else {
                    expanded.push_str(&body);
                }
            }
            cursor = end;
            if expanded.len() > 65536 {
                return Err("expanded structural type exceeds 65536 bytes".into());
            }
        }
        expanded.push_str(&part.text[cursor..]);
        Ok(expanded.replace('\n', " "))
    }

    pub fn expanded_alias(&self, file: &Path, def: &Definition) -> Result<Option<String>, String> {
        match (&def.type_alias, &def.variant) {
            (Some(_), Some(_)) => Ok(Some(def.name.text.clone())),
            (Some(part), None) => self.expand_part(file, part, 0, &BTreeMap::new()).map(Some),
            _ => Ok(None),
        }
    }

    pub fn with_expanded_signature(
        &self,
        file: &Path,
        def: &Definition,
    ) -> Result<Definition, String> {
        self.with_linked_signature(file, def, &BTreeMap::new())
    }

    pub(super) fn with_linked_signature(
        &self,
        file: &Path,
        def: &Definition,
        nominals: &BTreeMap<Target, String>,
    ) -> Result<Definition, String> {
        let mut def = def.clone();
        for part in &mut def.signature {
            part.text = self.expand_part(file, part, 0, nominals)?;
        }
        if let Some(ty) = def.value_type() {
            def.signature.truncate(1);
            def.signature[0].text = format!(": () → {ty}");
            def.parameters = Some(vec![]);
        } else if def.constant {
            def.parameters = Some(vec![]);
        } else if def.gives > 0 {
            def.parameters = Some(def.given_parameters());
        }
        Ok(def)
    }
}

impl Definition {
    /// Parameters for a definition whose body gives a function. The parser
    /// knows them by these names, and passes them to that function.
    fn given_parameters(&self) -> Vec<super::Fragment> {
        let parameter = |i| super::Fragment {
            text: crate::parser::given_parameter(i),
            ..self.name.clone()
        };
        (0..self.gives).map(parameter).collect()
    }

    /// How many arguments it takes. `total ← sum` does not say, and is None.
    pub fn arguments(&self) -> Option<usize> {
        match &self.parameters {
            Some(parameters) => Some(parameters.len()),
            None if self.constant => Some(0),
            None => (self.gives > 0).then_some(self.gives),
        }
    }

    pub(super) fn has_secret_signature(&self) -> bool {
        self.signature
            .iter()
            .any(|part| crate::composite::scalars::mentions_secret(&part.text))
    }

    pub fn product_input(&self) -> Result<bool, String> {
        Ok(self
            .signature_parts()
            .is_some_and(|(input, _)| input != "()" && input.starts_with(['⟨', '('])))
    }

    pub(super) fn signature_parts(&self) -> Option<(String, String)> {
        if let Some(ty) = self.value_type() {
            return Some(("()".into(), ty));
        }
        let signature = self
            .signature
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let (input, result) = crate::products::arrow(signature.trim_start_matches(':'))?;
        Some((input.trim().into(), result.trim().into()))
    }

    /// Whether a parameter has a function type, once aliases are expanded.
    pub(super) fn takes_function(&self) -> bool {
        self.signature_parts().is_some_and(|(input, _)| {
            crate::products::split(&input, '×')
                .any(|ty| crate::products::function_type(ty).is_some())
        })
    }
}
