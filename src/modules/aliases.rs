use super::{Definition, Fragment, Project};
use crate::source::{self, Kind};
use std::path::Path;

/// A label in a record is not a reference; a dotted path may cross namespaces.
pub(super) fn type_paths(part: &Fragment) -> Vec<Vec<Fragment>> {
    let tokens = source::scan(&part.text).tokens;
    let word = |i: usize| &part.text[tokens[i].span.clone()];
    let mut paths = vec![];
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].kind != Kind::Name || (i + 1 < tokens.len() && word(i + 1) == ":") {
            i += 1;
            continue;
        }
        let mut path = vec![];
        loop {
            let span = tokens[i].span.clone();
            path.push(Fragment {
                text: word(i).into(),
                line: part.line,
                start: part.start + span.start,
                end: part.start + span.end,
            });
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
    pub(super) fn validate_public_types(&self, file: &Path) -> Result<(), String> {
        let resolved = &self.files[file];
        for def in resolved.module.definitions.iter().filter(|def| def.public) {
            for part in def.signature.iter().chain(def.type_alias.iter()) {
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

    fn expand_part(&self, file: &Path, part: &Fragment, depth: usize) -> Result<String, String> {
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
            let Some(alias) = self
                .definition(&reference.target)
                .and_then(|d| d.type_alias.as_ref())
            else {
                continue;
            };
            if reference.site.end != path.last().unwrap().end {
                return Err(format!(
                    "'{}' is a type alias and has no members",
                    reference.site.text
                ));
            }
            let start = reference.site.start - part.start;
            let end = reference.site.end - part.start;
            expanded.push_str(&part.text[cursor..start]);
            expanded.push_str(&self.expand_part(&reference.target.module, alias, depth + 1)?);
            cursor = end;
            if expanded.len() > 65536 {
                return Err("expanded structural type exceeds 65536 bytes".into());
            }
        }
        expanded.push_str(&part.text[cursor..]);
        Ok(expanded)
    }

    pub fn expanded_alias(&self, file: &Path, def: &Definition) -> Result<Option<String>, String> {
        def.type_alias
            .as_ref()
            .map(|part| self.expand_part(file, part, 0))
            .transpose()
    }

    pub fn with_expanded_signature(
        &self,
        file: &Path,
        def: &Definition,
    ) -> Result<Definition, String> {
        let mut def = def.clone();
        for part in &mut def.signature {
            part.text = self.expand_part(file, part, 0)?;
        }
        Ok(def)
    }
}

impl Definition {
    pub fn product_input(&self) -> Result<bool, String> {
        Ok(self
            .signature_parts()
            .is_some_and(|(input, _)| input.starts_with(['⟨', '('])))
    }

    pub(super) fn signature_parts(&self) -> Option<(String, String)> {
        let signature = self
            .signature
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let (input, result) = signature.trim_start_matches(':').split_once('→')?;
        Some((input.trim().into(), result.trim().into()))
    }
}
