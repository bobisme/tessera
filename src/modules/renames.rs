//! Public names that were replaced (bn-3w3gm, bn-3jfeo). Nothing here is an alias: an old
//! name is refused with its replacement, and `tessera migrate` rewrites it.
pub(super) mod inputs;

use super::{Fragment, Selection};
use crate::language::Language;
use crate::source::{self, Kind};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

/// The module of the standard library, or "" for a built-in name.
const RENAMED: [(&str, &str, &str); 9] = [
    ("", "toReal", "toF64"),
    ("", "toByte", "toU8"),
    ("bytes", "toByte", "toU8"),
    ("json", "decimalReal", "decimalF64"),
    ("math", "moduloReal", "moduloF64"),
    ("math", "remainderReal", "remainderF64"),
    ("random", "uniformReal", "uniformF64"),
    ("random", "uniformRealAt", "uniformF64At"),
    ("text", "parseReal", "parseF64"),
];

/// Built-in names that went without another name in their place (bn-8kkh6, bn-ym6f9).
const REMOVED: [(&str, &str); 4] = [
    (
        "grad",
        "this version has no gradients; the last one that had them has the tag archive/training",
    ),
    (
        "embedding",
        "it is no longer built in; for a table of type Seq (Seq F32) and IDs of type Seq Int, write 'map(i ↦ table[i], ids)'",
    ),
    (
        "crossEntropy",
        "it is no longer built in; the last version that had it has the tag archive/training",
    ),
    (
        "where",
        "it is no longer built in; write 'if test then a else b', which evaluates only one of the two",
    ),
];

/// Modules and exports of the standard library that went (bn-33fgt).
const GONE: [(&str, &str); 4] = [
    (
        "origin",
        "this version has no std.origin; std.table, map and filter take ordinary rows, and the last version that had it has the tag archive/std-origin",
    ),
    (
        "withRows",
        "std.table takes ordinary rows now, so no scope is needed",
    ),
    ("filterRows", "write 'filter(predicate, rows)'"),
    (
        "zipAligned",
        "write 'map(row ↦ (f(row), g(row)), rows)' or use std.seq.zip",
    ),
];

fn successor(module: &str, name: &str) -> Option<&'static str> {
    RENAMED
        .iter()
        .find(|(owner, old, _)| *owner == module && *old == name)
        .map(|(.., new)| *new)
}

/// What to add to the refusal of a name that is not known, or that a module of
/// the standard library does not export.
pub(crate) fn hint(name: &str) -> Option<String> {
    if let Some((_, why)) = REMOVED.iter().find(|(old, _)| *old == name) {
        return Some(format!("; {why}"));
    }
    let (module, _, new) = RENAMED.iter().find(|(_, old, _)| *old == name)?;
    Some(if module.is_empty() {
        format!("; it is now called '{new}'")
    } else {
        format!("; std.{module} now calls it '{new}'")
    })
}

/// What to add when a module of the standard library does not export a name.
pub(super) fn export_hint(name: &str) -> Option<String> {
    let gone = GONE.iter().find(|(old, _)| *old == name);
    gone.map(|(_, why)| format!("; {why}"))
        .or_else(|| hint(name))
}

/// Replace `Real`, `Byte`, `UInt8` and the old names in one source file. A name that the file
/// declares itself is left alone.
pub(super) fn rewrite(file: &Path, text: &str) -> String {
    // A type or constructor of the file itself has to be renamed by hand: F64
    // would change its meaning, or the tag that a codec writes.
    if crate::names::symbols(text, Language::Today)
        .iter()
        .any(|symbol| source::replaced(&symbol.name).is_some())
    {
        return text.to_owned();
    }
    let edits = source::scan(text)
        .problems
        .into_iter()
        .filter(|problem| {
            let name = &text[problem.at..problem.end];
            source::replaced(name).is_some() || name == source::NOMINAL
        })
        .filter_map(|problem| Some((problem.at..problem.end, problem.replacement?)))
        .collect();
    let text = inputs::rewrite(&apply(text, edits));
    if !RENAMED.iter().any(|(_, old, _)| text.contains(old)) {
        return text;
    }
    // A file that does not parse is refused later, with its position.
    match super::syntax::parse_production(file, &text) {
        Ok(module) => {
            let edits = names(&text, &module.imports);
            apply(&text, edits)
        }
        Err(_) => text,
    }
}

fn apply(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(span, _)| span.start);
    edits.dedup();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (span, new) in edits {
        out.push_str(&text[last..span.start]);
        out.push_str(&new);
        last = span.end;
    }
    out.push_str(&text[last..]);
    out
}

fn names(text: &str, imports: &[super::Import]) -> Vec<(Range<usize>, String)> {
    let lines: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let span = |at: &Fragment| lines[at.line] + at.start..lines[at.line] + at.end;
    let symbols = crate::names::symbols(text, Language::Today);
    let declared: BTreeSet<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
    let mut edits = vec![];
    // Local names of modules of the standard library, and the names that can
    // stand alone.
    let mut modules: BTreeMap<&str, &str> = BTreeMap::new();
    let mut bare: BTreeMap<&str, &str> = BTreeMap::new();
    for (module, old, new) in RENAMED {
        if module.is_empty() && !declared.contains(old) && !declared.contains(new) {
            bare.insert(old, new);
        }
    }
    for import in imports.iter().filter(|i| i.path[0].text == "std") {
        match (import.path.get(1), &import.selection) {
            (None, Selection::Names(names)) => {
                for item in names {
                    let local = item.alias.as_ref().unwrap_or(&item.name);
                    modules.insert(&local.text, &item.name.text);
                }
            }
            (None, _) => {
                modules.extend(RENAMED.iter().map(|(module, ..)| (*module, *module)));
            }
            (Some(module), Selection::Namespace(alias)) => {
                modules.insert(&alias.as_ref().unwrap_or(module).text, &module.text);
            }
            (Some(module), Selection::All) => {
                for (owner, old, new) in RENAMED {
                    if owner == module.text && !declared.contains(old) && !declared.contains(new) {
                        bare.insert(old, new);
                    }
                }
            }
            (Some(module), Selection::Names(names)) => {
                for item in names {
                    let old = item.name.text.as_str();
                    let Some(new) = successor(&module.text, old) else {
                        continue;
                    };
                    // Keep the old name where others import it from here, or
                    // where the new one is taken.
                    let keep = item.alias.is_none() && (import.public || declared.contains(new));
                    let text = if keep {
                        format!("{new} as {old}")
                    } else {
                        new.to_owned()
                    };
                    edits.push((span(&item.name), text));
                    if item.alias.is_none() && !keep {
                        let uses = symbols
                            .iter()
                            .filter(|s| s.kind == crate::names::Kind::Import && s.name == old)
                            .flat_map(|s| &s.references)
                            .map(|at| lines[at.line] + at.start..lines[at.line] + at.end);
                        edits.extend(uses.map(|at| (at, new.to_owned())));
                    }
                }
            }
        }
    }
    let mut words = vec![];
    collect(text, 0..text.len(), &mut words);
    for (i, word) in words.iter().enumerate() {
        let before = |n: usize| i.checked_sub(n).map_or("", |at| &text[words[at].clone()]);
        let name = &text[word.clone()];
        let new = if before(1) == "." {
            modules
                .get(before(2))
                .and_then(|module| successor(module, name))
        } else {
            bare.get(name).copied()
        };
        if let Some(new) = new {
            edits.push((word.clone(), new.to_owned()));
        }
    }
    edits
}

/// The tokens of the code, with those inside f-strings.
fn collect(text: &str, part: Range<usize>, words: &mut Vec<Range<usize>>) {
    for token in source::scan(&text[part.clone()]).tokens {
        let span = part.start + token.span.start..part.start + token.span.end;
        match token.kind {
            Kind::Comment | Kind::Doc => {}
            Kind::Text => {
                for inner in source::interpolations(&text[span.clone()]) {
                    collect(
                        text,
                        span.start + inner.start..span.start + inner.end,
                        words,
                    );
                }
            }
            _ => words.push(span),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rewrite;
    use std::path::Path;

    // rewrite:keep, this is about the text itself.
    #[test]
    fn rewrites_only_the_names_of_the_library() {
        for (before, after) in [
            (
                "use std.text as t\n# Real parseReal\nf(s) : String → Real ← toReal(1) # Real\ng(s) ← (t.parseReal(s), f\"{toReal(2)} Real\")\n",
                "use std.text as t\n# Real parseReal\nf(s) : String → F64 ← toF64(1) # Real\ng(s) ← (t.parseF64(s), f\"{toF64(2)} Real\")\n",
            ),
            (
                "use std.text (parseReal)\nf(s) ← parseReal(s)\n",
                "use std.text (parseF64)\nf(s) ← parseF64(s)\n",
            ),
            (
                "pub use std.math (moduloReal)\nf(a) ← moduloReal(a, a)\n",
                "pub use std.math (moduloF64 as moduloReal)\nf(a) ← moduloReal(a, a)\n",
            ),
            (
                "use std.math (moduloReal as m)\nf(a) ← m(a, a)\n",
                "use std.math (moduloF64 as m)\nf(a) ← m(a, a)\n",
            ),
            (
                "use std (json as j)\nf(a) ← j.decimalReal(a)\n",
                "use std (json as j)\nf(a) ← j.decimalF64(a)\n",
            ),
            // Names of this file or of another package, a label and a constructor.
            (
                "use other as text\ntoReal(x) ← x\ntype N ← Real(Int) | B\nf(x) ← (toReal(x), text.parseReal(x), ⟨Real: 1⟩)\n",
                "use other as text\ntoReal(x) ← x\ntype N ← Real(Int) | B\nf(x) ← (toReal(x), text.parseReal(x), ⟨Real: 1⟩)\n",
            ),
            (
                "f(x, y) : Nominal o × Nominal o → Nominal o ← x\n",
                "f(x, y) : Type o × Type o → Type o ← x\n",
            ),
            (
                "type Nominal ← Nominal(Int)\nf(x) : Nominal → Nominal ← x\n",
                "type Nominal ← Nominal(Int)\nf(x) : Nominal → Nominal ← x\n",
            ),
            // Types and constructors called Real are for their author to rename.
            (
                "type Real ← ⟨x: F64⟩\nf(a) : Real → F64 ← a.x\n",
                "type Real ← ⟨x: F64⟩\nf(a) : Real → F64 ← a.x\n",
            ),
            (
                "type N ← Real | Whole\nf(a) : Int → N ← Real\n",
                "type N ← Real | Whole\nf(a) : Int → N ← Real\n",
            ),
        ] {
            let result = rewrite(Path::new("a.tes"), before);
            assert_eq!(result, after);
            assert_eq!(rewrite(Path::new("a.tes"), &result), after);
        }
    }
}
