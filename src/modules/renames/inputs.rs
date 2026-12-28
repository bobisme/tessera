//! Definitions that combined functions without naming their input, such as
//! `mean ← sum ÷ length`, and `where(test, a, b)` (bn-ym6f9). Both are refused.
//! This writes them as they are written now, from the syntax alone.
use crate::language::Language;
use crate::syntax_tree::{self, NodeId, NodeKind, Tree};
use std::{collections::BTreeSet, ops::Range, path::Path};

type Edits = Vec<(Range<usize>, String)>;

/// The text with an input for each such definition, as `mean(xs) ← sum(xs) ÷
/// length(xs)`, and with an `if` for each `where`.
pub(super) fn rewrite(text: &str) -> String {
    let named = named_inputs(text, None).map_or_else(|| text.to_owned(), |(text, _)| text);
    // From the inside out: an edit can stand in the arguments of another.
    let mut text = named;
    while let Some(edits) = conditional(&syntax_tree::parse(&text, Language::Today)) {
        text = super::apply(&text, edits);
    }
    text
}

/// The first line of the definition `name` as it is written now.
pub(crate) fn suggestion(text: &str, name: &str) -> Option<String> {
    let (after, at) = named_inputs(text, Some(name))?;
    Some(after[at..].lines().next()?.trim_end().to_owned())
}

struct Definition {
    name: NodeId,
    parameters: bool,
    body: NodeId,
}

fn definitions(tree: &Tree<'_>) -> Vec<Definition> {
    let nodes = tree.nodes.iter().filter(|n| n.kind == NodeKind::Definition);
    nodes
        .filter_map(|node| {
            let child = |kind| {
                let mut children = node.children.iter().copied();
                children.find(|&id| tree.nodes[id].kind == kind)
            };
            Some(Definition {
                name: child(NodeKind::Name)?,
                parameters: child(NodeKind::Parameters).is_some(),
                body: child(NodeKind::Suite)?,
            })
        })
        .collect()
}

/// Names that the file imports from the standard library and that are functions
/// there.
fn library_functions(text: &str) -> BTreeSet<String> {
    use super::super::{Selection, stdlib, syntax};
    let mut found = BTreeSet::new();
    let imports = syntax::parse_production(Path::new(""), text).map(|module| module.imports);
    for import in imports.unwrap_or_default() {
        let [library, module] = &import.path[..] else {
            continue;
        };
        let file = stdlib::root().join(format!("{}.tes", module.text));
        if let Selection::Names(names) = &import.selection
            && library.text == "std"
            && let Some(source) = stdlib::source(&file)
        {
            for item in names {
                let start = format!("pub {}(", item.name.text);
                if source.lines().any(|line| line.starts_with(&start)) {
                    let local = item.alias.as_ref().unwrap_or(&item.name);
                    found.insert(local.text.clone());
                }
            }
        }
    }
    found
}

/// Name the inputs, of all definitions or of one. This also gives the place of
/// the last one that changed.
fn named_inputs(text: &str, only: Option<&str>) -> Option<(String, usize)> {
    let tree = syntax_tree::parse(text, Language::Today);
    if !tree.problems.is_empty() {
        return None;
    }
    let definitions = definitions(&tree);
    if definitions.iter().all(|d| d.parameters) {
        return None;
    }
    let library = library_functions(text);
    let own: BTreeSet<&str> = definitions.iter().map(|d| tree.text(d.name)).collect();
    let mut functions: BTreeSet<&str> = definitions
        .iter()
        .filter(|d| d.parameters)
        .map(|d| tree.text(d.name))
        .chain(library.iter().map(String::as_str))
        .collect();
    let uses = |definition: &Definition, functions: &BTreeSet<&str>| {
        let [body] = tree.nodes[definition.body].children[..] else {
            return (false, vec![]);
        };
        let function = |id: NodeId| {
            let word = tree.text(id);
            functions.contains(word)
                || !own.contains(word) && crate::catalogue::unary(word).is_some()
        };
        // `total ← sum` is another name for the same function.
        if tree.nodes[body].kind == NodeKind::Name {
            return (function(body), vec![]);
        }
        let mut uses = vec![];
        collect(&tree, body, &function, &mut uses);
        (!uses.is_empty(), uses)
    };
    let unnamed = || definitions.iter().filter(|d| !d.parameters);
    // One such definition can use another that stands below it.
    loop {
        let more: Vec<&str> = unnamed()
            .filter(|d| !functions.contains(tree.text(d.name)) && uses(d, &functions).0)
            .map(|d| tree.text(d.name))
            .collect();
        if more.is_empty() {
            break;
        }
        functions.extend(more);
    }
    let mut found: Vec<_> = unnamed()
        .map(|definition| (definition, uses(definition, &functions).1))
        .filter(|(_, uses)| !uses.is_empty())
        .collect();
    found.retain(|(definition, _)| only.is_none_or(|only| tree.text(definition.name) == only));
    let last = tree.nodes[found.last()?.0.name].span.start;
    let mut edits: Edits = vec![];
    for (definition, uses) in found {
        let body = &tree.nodes[definition.body].span;
        let mut taken: BTreeSet<&str> = own.clone();
        let inside = tree.nodes.iter().filter(|n| n.kind == NodeKind::Name);
        let inside = inside.filter(|n| body.start <= n.span.start && n.span.end <= body.end);
        taken.extend(inside.map(|n| &tree.source[n.span.clone()]));
        let mut names = ["xs", "input", "values"].into_iter();
        let input = names.find(|name| !taken.contains(name))?;
        let end = tree.nodes[definition.name].span.end;
        edits.push((end..end, format!("({input})")));
        for id in uses {
            let span = &tree.nodes[id].span;
            let first = tree
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Pipeline && node.children.first() == Some(&id));
            if first {
                edits.push((span.start..span.start, format!("{input} → ")));
            } else {
                edits.push((span.end..span.end, format!("({input})")));
            }
        }
    }
    Some((super::apply(text, edits), last))
}

/// Names of functions that stand where a value belongs. In the arguments of a
/// call they are values, and could not take the input there.
fn collect(
    tree: &Tree<'_>,
    id: NodeId,
    function: &impl Fn(NodeId) -> bool,
    uses: &mut Vec<NodeId>,
) {
    use NodeKind::*;
    let node = &tree.nodes[id];
    match node.kind {
        Name if function(id) => uses.push(id),
        Pipeline => collect(tree, node.children[0], function, uses),
        Field => collect(tree, *node.children.last().unwrap(), function, uses),
        Group | Tuple | List | Record | Square | Negate | Multiply | Add | Compare | And | Or
        | If => {
            for &child in &node.children {
                collect(tree, child, function, uses);
            }
        }
        _ => {}
    }
}

/// An `if` for each `where(a, b, c)` with no other one inside it.
fn conditional(tree: &Tree<'_>) -> Option<Edits> {
    if definitions(tree)
        .iter()
        .any(|d| tree.text(d.name) == "where")
    {
        return None;
    }
    let calls = |id: NodeId| {
        let node = &tree.nodes[id];
        let [name, list] = node.children[..] else {
            return None;
        };
        let is_where = node.kind == NodeKind::Call && tree.text(name) == "where";
        let parts = tree.nodes[list].children.iter().copied();
        let arguments: Vec<_> = parts
            .filter(|&id| tree.nodes[id].kind != NodeKind::Token)
            .collect();
        is_where.then_some(arguments)?.try_into().ok()
    };
    let all: Vec<(NodeId, [NodeId; 3])> = (0..tree.nodes.len())
        .filter_map(|id| Some((id, calls(id)?)))
        .collect();
    let inner = |id: NodeId| {
        let span = &tree.nodes[id].span;
        !all.iter().any(|&(other, _)| {
            let inside = &tree.nodes[other].span;
            other != id && span.start <= inside.start && inside.end <= span.end
        })
    };
    let edits: Edits = all
        .iter()
        .filter(|(id, _)| inner(*id))
        .map(|&(id, parts)| {
            let [test, yes, no] = parts.map(|part| tree.text(part));
            let whole = tree.nodes.iter().any(|node| {
                matches!(node.kind, NodeKind::Suite | NodeKind::Group)
                    && node.children.contains(&id)
            });
            let text = format!("if {test} then {yes} else {no}");
            let text = if whole { text } else { format!("({text})") };
            (tree.nodes[id].span.clone(), text)
        })
        .collect();
    (!edits.is_empty()).then_some(edits)
}

#[cfg(test)]
mod tests {
    use super::{rewrite, suggestion};

    #[test]
    fn inputs_get_a_name_and_where_becomes_if() {
        for (before, after) in [
            (
                "mean ← sum ÷ length # a ratio\n",
                "mean(xs) ← sum(xs) ÷ length(xs) # a ratio\n",
            ),
            (
                "pub stats ← ⟨mean: mean ∥ top: sort → take(2)⟩\nmean ← total ÷ length\ntotal ← sum\n",
                "pub stats(xs) ← ⟨mean: mean(xs) ∥ top: xs → sort → take(2)⟩\nmean(xs) ← total(xs) ÷ length(xs)\ntotal ← sum\n",
            ),
            (
                "xs ← 2\nboth ← (sum, length)\n",
                "xs ← 2\nboth(input) ← (sum(input), length(input))\n",
            ),
            (
                "use std.stats (mean as average)\nf ← average ÷ length\n",
                "use std.stats (mean as average)\nf(xs) ← average(xs) ÷ length(xs)\n",
            ),
            // A value, functions, and a name of this file are left alone.
            ("a ← 2\nb ← a + 3\n", "a ← 2\nb ← a + 3\n"),
            (
                "twice ← map(double)\nsame ← sum\n",
                "twice ← map(double)\nsame ← sum\n",
            ),
            ("sum ← 3\nmore ← sum + 1\n", "sum ← 3\nmore ← sum + 1\n"),
            (
                "f(x) ← where(x > 0, x, 0 - x)\n",
                "f(x) ← if x > 0 then x else 0 - x\n",
            ),
            (
                "f(x) ← 1 + where(x, where(y, 1, 2), 3)\n",
                "f(x) ← 1 + (if x then (if y then 1 else 2) else 3)\n",
            ),
            (
                "where(a, b, c) ← a\nf(x) ← where(x, 1, 2)\n",
                "where(a, b, c) ← a\nf(x) ← where(x, 1, 2)\n",
            ),
            // Without all arguments it is a function, for its author to write.
            ("f(x) ← x → where(true, 1)\n", "f(x) ← x → where(true, 1)\n"),
        ] {
            assert_eq!(rewrite(before), after);
            assert_eq!(rewrite(after), after);
        }
        let text = "f(x) ← x\nmean ← sum ÷ length\n";
        assert_eq!(
            suggestion(text, "mean").unwrap(),
            "mean(xs) ← sum(xs) ÷ length(xs)"
        );
        assert_eq!(suggestion(text, "f"), None);
    }
}
