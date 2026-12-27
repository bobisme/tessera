//! The one rewrite of all programs (bn-3lzjl): [`rewrite`] gives a program its new
//! forms. It reads the syntax tree, replaces ranges of the text and copies all else,
//! so comments and layout stay. A place that a rule cannot decide stays as it is and
//! is named. [`places`] finds the programs in pages, comments and Rust strings.
//!
//! The rules of today are the early ones: what they write, the compiler of today
//! reads too, with the same meaning.
use crate::{
    modules::PRELUDE,
    source,
    syntax_tree::{self, NodeId, NodeKind, Tree},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub mod places;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// `f(x) : A → B` becomes `f(x: A) → B`.
    Signature,
    /// `sum xs` becomes `sum(xs)`.
    Brackets,
    /// `use std.fs as fs` becomes `use std.fs`.
    Import,
    /// `x → f(a)` becomes `x → f(a, _)` if `f` is not of the library, where the
    /// value of a pipeline is going to be the first argument.
    Gap,
}

/// A place that a rule left alone, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    /// Counted from one.
    pub line: usize,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rewritten {
    pub text: String,
    pub sites: BTreeMap<Rule, usize>,
    pub left: Vec<Left>,
    /// Strings of a Rust file that have the notation of a program and were not read.
    pub skipped: Vec<Left>,
}

/// Stages of a pipeline that the array evaluator reads only without brackets. Slices
/// 1 and 1b of bn-1xn3u end that, and then this list goes.
const BARE_STAGES: [&str; 11] = [
    "sumAxis",
    "softmax",
    "layerNorm",
    "rowSum",
    "windowSum",
    "lagDiff",
    "reshape",
    "swapAxes",
    "sliceAxis",
    "selectRank",
    "take",
];

/// Give a whole program its new forms. Fails with the first problem if the text is no
/// program.
pub fn rewrite(text: &str) -> Result<Rewritten, Left> {
    rewrite_with(text, &|_| false)
}

/// As [`rewrite`], for a text in which some names stand for text that is filled in
/// later, as `{body}` in a `format!`. Such a name can be half of a call or several
/// lines, so no rule takes it for a function or an argument.
fn rewrite_with(text: &str, hole: &dyn Fn(&str) -> bool) -> Result<Rewritten, Left> {
    let tree = syntax_tree::parse(text);
    if let Some(problem) = tree.problems.first() {
        return Err(Left {
            line: problem.line + 1,
            why: problem.message.clone(),
        });
    }
    let mut writer = Writer {
        tree: &tree,
        names: Names::new(&tree),
        hole,
        sites: BTreeMap::new(),
        left: vec![],
    };
    let text = writer.write(tree.root);
    Ok(Rewritten {
        text,
        sites: writer.sites,
        left: writer.left,
        skipped: vec![],
    })
}

/// Which names of a file are of the library.
struct Names<'a> {
    /// Defined or bound anywhere in the file, or imported from another module.
    own: BTreeSet<&'a str>,
    /// What a name before a dot stands for, if it is a module of the library.
    modules: BTreeSet<&'a str>,
    /// Whether all names of another module are imported, which the text does not tell.
    all: bool,
}

impl<'a> Names<'a> {
    fn new(tree: &'a Tree<'_>) -> Self {
        let mut own = BTreeSet::new();
        let mut modules = BTreeSet::new();
        let mut all = false;
        for node in &tree.nodes {
            let child = |at: usize| tree.text(node.children[at]);
            match node.kind {
                NodeKind::Definition => {
                    own.insert(child(usize::from(child(0) == "pub")));
                }
                NodeKind::Parameters => {
                    let names = node.children.iter();
                    own.extend(
                        names
                            .flat_map(|&id| tree.parameter_names(id))
                            .map(|id| tree.text(id)),
                    );
                }
                NodeKind::MatchPattern => {
                    let words = node.children.iter().map(|&id| tree.text(id));
                    own.extend(words.filter(|word| word.starts_with(char::is_lowercase)));
                }
                NodeKind::For => {
                    own.insert(child(1));
                }
                NodeKind::Lambda => {
                    own.extend(
                        tree.parameter_names(node.children[0])
                            .into_iter()
                            .map(|id| tree.text(id)),
                    );
                }
                NodeKind::Declaration => {
                    let words: Vec<_> = node.children.iter().map(|&id| tree.text(id)).collect();
                    let words = words.strip_prefix(&["pub"]).unwrap_or(&words);
                    let ["use", path @ ..] = words else { continue };
                    let library = path.first() == Some(&"std");
                    let names = path.iter().position(|&word| word == "(");
                    let list = names.map_or(&[][..], |at| &path[at + 1..path.len() - 1]);
                    for item in list.split(|&word| word == ",") {
                        let Some(name) = item.last() else { continue };
                        // `use std (json as j)` names modules.
                        if library && names == Some(1) {
                            modules.insert(*name);
                        } else if !library {
                            all |= *name == "*";
                            own.insert(name);
                        }
                    }
                    if names.is_none()
                        && library
                        && let Some(name) = path.last()
                    {
                        modules.insert(*name);
                    }
                }
                _ => {}
            }
        }
        for (_, names, _) in tree.bindings() {
            own.extend(names.into_iter().map(|id| tree.text(id)));
        }
        Self { own, modules, all }
    }

    /// Whether `callee` is a function of the library, if that is certain.
    fn library(&self, tree: &Tree<'_>, callee: NodeId) -> Option<bool> {
        let text = tree.text(callee);
        match tree.nodes[callee].kind {
            NodeKind::Name if self.own.contains(text) => Some(false),
            NodeKind::Name if self.all && !PRELUDE.contains(&text) => None,
            // Built in, or of a library module, all of whose names are imported.
            NodeKind::Name => Some(true),
            NodeKind::Access => {
                let module = text.split('.').next().unwrap_or_default();
                Some(self.modules.contains(module) && !self.own.contains(module))
            }
            _ => None,
        }
    }
}

struct Writer<'t, 'a> {
    tree: &'t Tree<'a>,
    names: Names<'t>,
    hole: &'t dyn Fn(&str) -> bool,
    sites: BTreeMap<Rule, usize>,
    left: Vec<Left>,
}

impl Writer<'_, '_> {
    fn kind(&self, id: NodeId) -> NodeKind {
        self.tree.nodes[id].kind
    }

    fn span(&self, id: NodeId) -> Range<usize> {
        self.tree.nodes[id].span.clone()
    }

    fn children(&self, id: NodeId) -> Vec<NodeId> {
        self.tree.nodes[id].children.clone()
    }

    fn site(&mut self, rule: Rule) {
        *self.sites.entry(rule).or_default() += 1;
    }

    fn leave(&mut self, id: NodeId, why: &str) {
        let line = self.tree.source[..self.span(id).start]
            .matches('\n')
            .count()
            + 1;
        self.left.push(Left {
            line,
            why: why.to_owned(),
        });
    }

    /// The new text of a node.
    fn write(&mut self, id: NodeId) -> String {
        let new = match self.kind(id) {
            NodeKind::Definition => self.definition(id),
            // The evaluator of integer lists reads `length xs` in a contract and not
            // `length(xs)`. bn-sc7ef makes ordinary expressions of its words.
            NodeKind::Clause => return self.tree.text(id).to_owned(),
            NodeKind::Declaration => self.import(id),
            NodeKind::Apply => self.application(id),
            NodeKind::Call => self.call(id),
            NodeKind::Pipeline => self.pipeline(id),
            _ => None,
        };
        new.unwrap_or_else(|| self.with(id, &[]))
    }

    /// The text of a node with these texts for some of its children.
    fn with(&mut self, id: NodeId, new: &[(NodeId, String)]) -> String {
        let span = self.span(id);
        let mut out = String::with_capacity(span.len());
        let mut at = span.start;
        for child in self.children(id) {
            let part = self.span(child);
            out.push_str(&self.tree.source[at..part.start]);
            match new.iter().find(|(id, _)| *id == child) {
                Some((_, text)) => out.push_str(text),
                None => out.push_str(&self.write(child)),
            }
            at = part.end;
        }
        out.push_str(&self.tree.source[at..span.end]);
        out
    }

    fn definition(&mut self, id: NodeId) -> Option<String> {
        let tree = self.tree;
        let children = self.children(id);
        let find = |kind| {
            let mut children = children.iter().copied();
            children.find(|&id| tree.nodes[id].kind == kind)
        };
        let signature = find(NodeKind::Signature)?;
        let [colon, ty] = self.children(signature)[..] else {
            return None;
        };
        if tree.text(colon) != ":" {
            return None;
        }
        // `f : A → B` alone is for the evaluators, which read what the linker writes.
        let parameters = find(NodeKind::Parameters)?;
        let list = self.children(parameters);
        let names: Vec<_> = list
            .into_iter()
            .filter(|&id| tree.nodes[id].kind != NodeKind::Token)
            .collect();
        if names
            .iter()
            .any(|&id| self.kind(id) == NodeKind::TypedParameter)
        {
            self.leave(signature, "types beside the parameters and behind them");
            return None;
        }
        let span = self.span(signature);
        let comment = |token: &source::Token| {
            self.span(parameters).end <= token.span.start && token.span.end <= span.end
        };
        if tree.trivia.iter().any(comment) {
            self.leave(signature, "a comment inside of the signature");
            return None;
        }
        let NodeKind::TypeFunction = self.kind(ty) else {
            self.leave(signature, "the signature is no function type");
            return None;
        };
        let [input, _, result] = self.children(ty)[..] else {
            return None;
        };
        let mut types = vec![];
        let mut rest = input;
        // `A × B × C` is `(A × B) × C`. The first type takes what is left over.
        while types.len() + 1 < names.len()
            && self.kind(rest) == NodeKind::TypeProduct
            && let [first, times, last] = self.children(rest)[..]
            && tree.text(times) == "×"
        {
            types.push(last);
            rest = first;
        }
        // `f(a, b) : (A, B) → C` has a tuple for all of them.
        let parts = self.children(rest);
        if types.is_empty()
            && names.len() > 1
            && self.kind(rest) == NodeKind::Tuple
            && parts.len() == 2 * names.len() + 1
        {
            types.extend(parts.into_iter().skip(1).step_by(2).rev());
        } else {
            types.push(rest);
        }
        types.reverse();
        let empty = names.is_empty() && matches!(tree.text(input), "()" | "Unit");
        let product = self.kind(rest) == NodeKind::TypeProduct
            && self.children(rest).iter().any(|&id| tree.text(id) == "×");
        if !empty && (types.len() != names.len() || product) {
            let why = format!("{} parameters and other types", names.len());
            self.leave(signature, &why);
            return None;
        }
        let mut typed = vec![];
        for (&name, &ty) in names.iter().zip(&types) {
            let text = self.write(ty);
            let text = match self.kind(ty) {
                NodeKind::TypeFunction => format!("({text})"),
                _ => text,
            };
            typed.push((name, format!("{}: {text}", tree.text(name))));
        }
        let parameters_text = self.with(parameters, &typed);
        let result = format!("→ {}", self.write(result));
        self.site(Rule::Signature);
        let out = self.with(id, &[(parameters, parameters_text), (signature, result)]);
        if !empty {
            return Some(out);
        }
        // The module parser wants the arrow on the line of an empty list.
        let head = self.span(parameters).end - self.span(id).start;
        let (head, rest) = out.split_at(head);
        Some(format!("{head} {}", rest.trim_start()))
    }

    fn import(&mut self, id: NodeId) -> Option<String> {
        let children = self.children(id);
        let words: Vec<_> = children.iter().map(|&id| self.tree.text(id)).collect();
        let at = words.iter().position(|&word| word == "as")?;
        let public = usize::from(words[0] == "pub");
        if words[public] != "use" || at + 2 != words.len() || words[at - 1] != words[at + 1] {
            return None;
        }
        self.site(Rule::Import);
        let start = self.span(id).start;
        Some(self.tree.source[start..self.span(children[at - 1]).end].to_owned())
    }

    /// Whether a rule may take a node for a function or for an argument.
    fn certain(&self, id: NodeId) -> bool {
        let node = &self.tree.nodes[id];
        if node.children.is_empty() {
            return !(self.hole)(self.tree.text(id));
        }
        // What stands at its edges can go on in the text that is filled in.
        let last = *node.children.last().unwrap();
        node.kind == NodeKind::List || self.certain(node.children[0]) && self.certain(last)
    }

    /// `f x`. `not x` is an operator and stays.
    fn application(&mut self, id: NodeId) -> Option<String> {
        let [function, argument] = self.children(id)[..] else {
            return None;
        };
        if self.tree.text(function) == "not" || !self.certain(function) || !self.certain(argument) {
            return None;
        }
        self.site(Rule::Brackets);
        let (function, argument) = (self.write(function), self.write(argument));
        Some(format!("{function}({argument})"))
    }

    /// `f (x)`, which is a call already.
    fn call(&mut self, id: NodeId) -> Option<String> {
        let [function, list] = self.children(id)[..] else {
            return None;
        };
        let gap = self.span(function).end..self.span(list).start;
        let gap = &self.tree.source[gap];
        if gap.is_empty()
            || gap.contains('\n')
            || self.tree.text(function) == "not"
            || !self.certain(function)
        {
            return None;
        }
        self.site(Rule::Brackets);
        Some(self.write(function) + &self.write(list))
    }

    fn pipeline(&mut self, id: NodeId) -> Option<String> {
        let [_, _, stage] = self.children(id)[..] else {
            return None;
        };
        let children = self.children(stage);
        match self.kind(stage) {
            NodeKind::Apply if BARE_STAGES.contains(&self.tree.text(children[0])) => {
                let stage_text = self.with(stage, &[]);
                Some(self.with(id, &[(stage, stage_text)]))
            }
            NodeKind::Call => {
                let (function, list) = (children[0], children[1]);
                let arguments = self.children(list);
                let gap = |&id: &NodeId| self.kind(id) == NodeKind::Wildcard;
                if arguments.iter().any(gap) || !self.certain(function) {
                    return None;
                }
                match self.names.library(self.tree, function) {
                    Some(false) => {}
                    Some(true) => return None,
                    None => {
                        self.leave(function, "it is not certain where this function is from");
                        return None;
                    }
                }
                self.site(Rule::Gap);
                let written = self.with(list, &[]);
                let inside = written[..written.len() - 1].trim_end();
                let comma = if inside.ends_with(['(', ',']) {
                    ""
                } else {
                    ","
                };
                let space = if inside.ends_with('(') { "" } else { " " };
                let call = format!("{}{inside}{comma}{space}_)", self.write(function));
                Some(self.with(id, &[(stage, call)]))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
