//! The `use` lines that `tessera fmt` adds for names of the standard library.
//! Running, checking and testing a file never import a name themselves.
use super::{
    Fragment, Module, Selection, TestDeclarationId, forms, native, stdlib, syntax::parse_code,
};
use crate::{language::Language, names, source};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::OnceLock,
};

/// Each public name of the standard library with the modules that export it.
fn exports() -> &'static BTreeMap<String, Vec<String>> {
    static EXPORTS: OnceLock<BTreeMap<String, Vec<String>>> = OnceLock::new();
    EXPORTS.get_or_init(|| {
        let parse = |file: &str| {
            let path = stdlib::root().join(file);
            let text = stdlib::source(&path)?;
            parse_code(&path, &super::production_source(text), super::EDITION).ok()
        };
        let mut exports = BTreeMap::<_, Vec<_>>::new();
        let library = parse("lib.tes").map_or(vec![], |module| module.imports);
        for import in library {
            let name = &import.path[import.path.len() - 1].text;
            let Some(module) = parse(&format!("{name}.tes")) else {
                continue;
            };
            let definitions = module.definitions.iter().filter(|d| d.public);
            let mut public: BTreeSet<_> = definitions.map(|d| d.name.text.clone()).collect();
            for import in module.imports.iter().filter(|import| import.public) {
                public.extend(bound(&import.selection, &import.path).map(|n| n.text.clone()));
            }
            for item in public {
                let modules = exports.entry(item).or_default();
                modules.push(format!("std.{name}"));
            }
        }
        exports
    })
}

/// The names that an import declares, except those of `(*)`.
pub(super) fn bound<'a>(
    selection: &'a Selection,
    path: &'a [Fragment],
) -> Box<dyn Iterator<Item = &'a Fragment> + 'a> {
    match selection {
        Selection::Namespace(alias) => Box::new(alias.as_ref().or(path.last()).into_iter()),
        Selection::All => Box::new(std::iter::empty()),
        Selection::Names(names) => {
            Box::new(names.iter().map(|n| n.alias.as_ref().unwrap_or(&n.name)))
        }
    }
}

fn dotted(path: &[Fragment]) -> String {
    let parts: Vec<_> = path.iter().map(|part| part.text.as_str()).collect();
    parts.join(".")
}

/// What a file uses from the standard library without an import.
#[derive(Default)]
struct Missing {
    /// Names that the resolver would refuse as unknown and that exactly one
    /// module exports, by module.
    names: BTreeMap<&'static str, BTreeSet<String>>,
    /// Modules in uses such as `option.mapSome`.
    modules: BTreeSet<String>,
}

/// Whether the file gives `name` a meaning anywhere, also as a record field.
fn binds(text: &str, language: Language, name: &str) -> bool {
    let tokens = source::scan(text).tokens;
    let word = |token: &source::Token| &text[token.span.clone()];
    let mut pairs = tokens.windows(2);
    pairs.any(|pair| word(&pair[0]) == name && matches!(word(&pair[1]), ":" | "←" | "↦"))
        || names::symbols(text, language).iter().any(|symbol| {
            // In `x: json.Json` the module looks like a shape.
            symbol.name == name && symbol.kind != names::Kind::Shape
        })
}

fn missing(text: &str, language: Language) -> Option<(Module, Missing)> {
    let file = Path::new("<source>");
    let (production, tests) = native::declarations(file, text).ok()?;
    let module = parse_code(file, &production, super::EDITION).ok()?;
    let mut known: BTreeSet<_> = module
        .definitions
        .iter()
        .map(|d| d.name.text.as_str())
        .collect();
    let mut opened = BTreeSet::new();
    for import in &module.imports {
        known.extend(bound(&import.selection, &import.path).map(|name| name.text.as_str()));
        if matches!(import.selection, Selection::All) {
            opened.insert(dotted(&import.path));
        }
    }
    // What another module exports with `(*)` is not known here.
    if opened.iter().any(|path| !path.starts_with("std.")) {
        return None;
    }
    let erased = super::local_types::erase(&production).text;
    let (scopes, _) = names::with_confusables(&erased, language);
    let mut used = vec![];
    for def in module.definitions.iter().filter(|d| !d.body.is_empty()) {
        used.extend(names::body_references(def, &scopes.lambdas));
    }
    for test in &tests {
        used.extend(names::test_references(&test.body));
        if matches!(test.id, TestDeclarationId::Table(_)) {
            used.extend(names::test_references(std::slice::from_ref(&test.header)));
        }
        for part in test.rows.iter().flat_map(|r| [&r.arguments, &r.expected]) {
            used.extend(names::test_references(std::slice::from_ref(part)));
        }
    }
    let definitions = module.definitions.iter().flat_map(|d| &d.local_types);
    let local = definitions.chain(tests.iter().flat_map(|test| &test.local_types));
    used.extend(local.flat_map(|local| super::type_paths(&local.ty)));
    let definitions = module.definitions.iter();
    let types = definitions.flat_map(|d| d.signature.iter().chain(d.type_parts()));
    let types = types.flat_map(super::type_paths);
    used.extend(types.filter(|path| path.len() > 1));
    let mut missing = Missing::default();
    for path in used {
        let name = &path[0].text;
        if known.contains(name.as_str()) || names::builtin(name) {
            continue;
        }
        if path.len() > 1 {
            // Another unknown x in `x.y` can be a value.
            if stdlib::is_module(name)
                && !opened.contains("std")
                && !missing.modules.contains(name)
                && !binds(text, language, name)
            {
                missing.modules.insert(name.clone());
            }
            continue;
        }
        if let Some([only]) = exports().get(name).map(Vec::as_slice)
            && !opened.contains(only)
        {
            missing
                .names
                .entry(only.as_str())
                .or_default()
                .insert(name.clone());
        }
    }
    Some((module, missing))
}

/// Add the imports that a module needs from the standard library. A name that
/// several of its modules export is left for the author.
pub(crate) fn add_missing(text: &str, language: Language) -> Option<String> {
    // The older frontends have a vocabulary of their own and no imports.
    if !super::has_interface(text, language) && !super::has_main(text) && standalone(text, language)
    {
        return None;
    }
    let (module, missing) = missing(text, language)?;
    if missing.names.is_empty() && missing.modules.is_empty() {
        return None;
    }
    let starts: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let start = |line: usize| starts.get(line).copied().unwrap_or(text.len());
    let mut insertions = vec![];
    let mut lines = String::new();
    for name in &missing.modules {
        lines.push_str(&format!("use std.{name} as {name}\n"));
    }
    for (path, names) in &missing.names {
        let names = names.iter().map(String::as_str).collect::<Vec<_>>();
        let names = names.join(", ");
        let same = module.imports.iter().find_map(|import| {
            let Selection::Names(items) = &import.selection else {
                return None;
            };
            let last = items.last()?;
            let last = last.alias.as_ref().unwrap_or(&last.name);
            (!import.public && dotted(&import.path) == *path).then_some(last)
        });
        match same {
            Some(last) => insertions.push((start(last.line) + last.end, format!(", {names}"))),
            None => lines.push_str(&format!("use {path} ({names})\n")),
        }
    }
    if !lines.is_empty() {
        let last = module.imports.iter().map(|import| import.path[0].line);
        if let Some(line) = last.max() {
            let at = start(line + 1);
            if !text[..at].ends_with('\n') {
                lines.insert(0, '\n');
            }
            insertions.push((at, lines));
        } else {
            lines.push('\n');
            insertions.push((start(first_declaration(text)), lines));
        }
    }
    insertions.sort_by_key(|(at, _)| *at);
    let mut out = String::with_capacity(text.len() + 64);
    let mut copied = 0;
    for (at, new) in insertions {
        out.push_str(&text[copied..at]);
        out.push_str(&new);
        copied = at;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// The names whose imports [`add_missing`] adds.
pub(super) fn added(text: &str, language: Language) -> BTreeSet<String> {
    let names = add_missing(text, language).and_then(|_| missing(text, language));
    let Some((_, missing)) = names else {
        return BTreeSet::new();
    };
    let names = missing.names.into_values().flatten();
    names.chain(missing.modules).collect()
}

/// The line of the first declaration, or of the comments directly above it.
fn first_declaration(text: &str) -> usize {
    let tokens = source::scan(text).tokens;
    let comment = |t: &source::Token| matches!(t.kind, source::Kind::Comment | source::Kind::Doc);
    let Some(first) = tokens.iter().position(|t| !comment(t)) else {
        return 0;
    };
    let mut line = tokens[first].line;
    for token in tokens[..first].iter().rev() {
        let interpreter = token.line == 0 && text.starts_with("#!");
        if token.line + 1 != line || interpreter {
            break;
        }
        line = token.line;
    }
    line
}

/// Whether a file without module syntax already compiles on its own.
fn standalone(text: &str, language: Language) -> bool {
    !forms::used(text, language)
        && (crate::parse(text).is_ok()
            || crate::composite::Program::parse(text).is_ok()
            || crate::types::describe(text).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_agree_with_the_resolver() {
        let source = "use std.seq\nmain(x: Int) → Int ← x\n";
        let mut project = super::super::Project::from_restricted_source(source.into()).unwrap();
        project.load_whole_std().unwrap();
        let mut resolved = BTreeMap::<_, Vec<_>>::new();
        let library = &project.files[&stdlib::root().join("lib.tes")];
        for (module, binding) in &library.bindings {
            let bindings = &project.files[&binding.target.module].bindings;
            for (name, _) in bindings.iter().filter(|(_, b)| b.public) {
                let modules = resolved.entry(name.clone()).or_default();
                modules.push(format!("std.{module}"));
            }
        }
        assert_eq!(*exports(), resolved);
    }

    #[test]
    fn the_standard_library_needs_no_import() {
        for path in stdlib::modules(stdlib::root()) {
            let text = stdlib::source(&path).unwrap();
            assert_eq!(
                add_missing(text, Language::Today),
                None,
                "{}",
                path.display()
            );
        }
    }
}
