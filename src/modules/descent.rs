//! Experiment (bn-v1klh): does every recursive call go to a smaller part?
//!
//! Each parameter has a size: the number of values in it, counting a map as
//! its entries. For every call inside a recursive group, record which arguments
//! are no larger than which parameters, and which are strictly smaller. The
//! group finishes if no endless chain of calls can avoid shrinking something
//! endlessly (size-change termination, Lee, Jones and Ben-Amram, 2001). This
//! covers operands that change places and mutual recursion.
//!
//! The answer is one-sided. Whatever is not understood counts as no relation,
//! and a recursive function that is stored, returned or passed to an unknown
//! function is refused.
use super::{Project, Resolved, Target, stdlib};
use crate::{
    source,
    syntax_tree::{self, Node, NodeId, NodeKind},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
};

thread_local! {
    /// The verdicts of the last module with a recursive call cycle.
    pub(super) static LAST: RefCell<Vec<Verdict>> = const { RefCell::new(vec![]) };
}

/// Tests print the whole verdict.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(super) struct Verdict {
    pub group: Vec<String>,
    pub refused: Option<String>,
    pub calls: usize,
    pub steps: usize,
    pub time: std::time::Duration,
}

/// Expressions visited and composed calls, so that the check stays quick.
const MAX_STEPS: usize = 200_000;
const MAX_CALLS: usize = 2_000;

type Env = BTreeMap<String, V>;

#[derive(Clone, Debug)]
enum V {
    Unknown,
    /// No value reaches here, such as an item of an empty list.
    Never,
    /// Not larger than these parameters; `true` means strictly smaller.
    Part(BTreeMap<usize, bool>),
    Seq(Box<V>),
    /// A tuple, or the payload of any constructor.
    Tuple(Vec<V>),
    Record(Vec<(String, V)>),
    Primitive(String, Vec<V>),
    Definition(Target, Vec<V>),
    Lambda(Rc<Source>, NodeId, Rc<Env>, Vec<V>),
}

#[derive(Debug)]
struct Source {
    file: PathBuf,
    text: String,
    nodes: Vec<Node>,
    /// Start offset to end offset and target.
    sites: BTreeMap<usize, (usize, Target)>,
    /// Parameters and body of each function.
    functions: BTreeMap<String, (Vec<String>, NodeId)>,
}

impl Source {
    fn new(file: &Resolved, text: String) -> Self {
        let nodes = syntax_tree::parse(&text).nodes;
        let starts: Vec<_> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let sites = file.references.values().flatten().map(|r| {
            let at = starts[r.site.line];
            (at + r.site.start, (at + r.site.end, r.target.clone()))
        });
        let parameters: BTreeMap<_, _> = file
            .module
            .definitions
            .iter()
            .filter(|d| !d.is_type_declaration() && d.constructor_of.is_none())
            .map(|d| {
                let names = d.parameters.iter().flatten().map(|p| p.text.clone());
                (d.name.text.as_str(), names.collect::<Vec<_>>())
            })
            .collect();
        let functions = nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Definition)
            .filter_map(|n| {
                let child = |kind| n.children.iter().find(|&&c| nodes[c].kind == kind).copied();
                let name = &text[nodes[child(NodeKind::Name)?].span.clone()];
                let names = parameters.get(name)?.clone();
                Some((name.to_owned(), (names, child(NodeKind::Suite)?)))
            })
            .collect();
        Self {
            file: file.module.file.clone(),
            sites: sites.collect(),
            functions,
            nodes,
            text,
        }
    }

    fn text(&self, id: NodeId) -> &str {
        &self.text[self.nodes[id].span.clone()]
    }

    fn expressions(&self, id: NodeId) -> Vec<NodeId> {
        let children = self.nodes[id].children.iter().copied();
        children
            .filter(|&c| self.nodes[c].kind != NodeKind::Token)
            .collect()
    }
}

/// One recursive call: arcs from a parameter of the caller to an argument.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Call {
    from: String,
    to: String,
    arcs: BTreeMap<(usize, usize), bool>,
}

struct Check<'a> {
    project: &'a Project,
    file: &'a Resolved,
    sources: BTreeMap<PathBuf, Rc<Source>>,
    group: BTreeSet<String>,
    /// Recursive functions of other groups, which have their own verdicts.
    others: BTreeSet<String>,
    caller: String,
    calls: BTreeSet<Call>,
    /// Sites of recursive references that some path has explained.
    seen: BTreeSet<usize>,
    steps: usize,
    depth: usize,
}

type Eval = Result<V, String>;

fn join(a: V, b: V) -> V {
    match (a, b) {
        (V::Never, v) | (v, V::Never) => v,
        (V::Part(a), V::Part(b)) => V::Part(
            a.iter()
                .filter_map(|(i, &strict)| Some((*i, strict && *b.get(i)?)))
                .collect(),
        ),
        (V::Seq(a), V::Seq(b)) => V::Seq(join(*a, *b).into()),
        (V::Tuple(mut a), V::Tuple(mut b)) => {
            if a.len() < b.len() {
                std::mem::swap(&mut a, &mut b);
            }
            // The missing payloads belong to other constructors.
            b.resize(a.len(), V::Never);
            V::Tuple(a.into_iter().zip(b).map(|(a, b)| join(a, b)).collect())
        }
        _ => V::Unknown,
    }
}

/// Something inside `v`, so strictly smaller.
fn inside(v: &V) -> V {
    match v {
        V::Part(parts) => V::Part(parts.keys().map(|&i| (i, true)).collect()),
        V::Seq(item) => (**item).clone(),
        V::Never => V::Never,
        _ => V::Unknown,
    }
}

fn field(v: &V, key: &str) -> V {
    match v {
        V::Tuple(items) => match key.parse::<usize>() {
            Ok(i) => items.get(i).cloned().unwrap_or(V::Unknown),
            Err(_) => V::Unknown,
        },
        V::Record(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map_or(V::Unknown, |(_, v)| v.clone()),
        V::Part(_) | V::Never => inside(v),
        _ => V::Unknown,
    }
}

impl Check<'_> {
    fn source(&mut self, file: &Path) -> Option<Rc<Source>> {
        if !self.sources.contains_key(file) {
            // Only the standard library is followed across modules here.
            let text = stdlib::source(file)?;
            let source = Source::new(self.project.files.get(file)?, text.into());
            self.sources.insert(file.to_owned(), Rc::new(source));
        }
        self.sources.get(file).cloned()
    }

    fn recursive(&self, target: &Target) -> bool {
        target.module == self.file.module.file
            && target
                .definition
                .as_ref()
                .is_some_and(|name| self.group.contains(name))
    }

    /// Whether calling something inside `v` can call the group.
    fn reaches(&self, v: &V) -> bool {
        match v {
            V::Definition(target, captured) => {
                self.recursive(target) || captured.iter().any(|v| self.reaches(v))
            }
            V::Lambda(source, id, env, captured) => {
                let span = source.nodes[*id].span.clone();
                source.file == self.file.module.file
                    && source
                        .sites
                        .range(span.clone())
                        .any(|(_, (_, target))| self.recursive(target))
                    || captured.iter().any(|v| self.reaches(v))
                    || env.iter().any(|(name, v)| {
                        self.reaches(v)
                            && source::scan(&source.text[span.clone()])
                                .tokens
                                .iter()
                                .any(|t| source.text[span.clone()][t.span.clone()] == **name)
                    })
            }
            V::Primitive(_, items) | V::Tuple(items) => items.iter().any(|v| self.reaches(v)),
            V::Record(fields) => fields.iter().any(|(_, v)| self.reaches(v)),
            V::Seq(item) => self.reaches(item),
            V::Unknown | V::Never | V::Part(_) => false,
        }
    }

    fn forget(&self, values: &[V], place: &str) -> Eval {
        if values.iter().any(|v| self.reaches(v)) {
            return Err(format!("a recursive function is passed to {place}"));
        }
        Ok(V::Unknown)
    }

    fn apply(&mut self, callee: V, args: Vec<V>) -> Eval {
        match callee {
            V::Definition(target, mut captured) => {
                captured.extend(args);
                self.definition(target, captured)
            }
            V::Lambda(source, id, env, mut captured) => {
                captured.extend(args);
                let node = &source.nodes[id];
                let head = node.children[0];
                let parameters = if source.nodes[head].kind == NodeKind::Parameters {
                    source.expressions(head)
                } else {
                    vec![head]
                };
                if captured.len() < parameters.len() {
                    return Ok(V::Lambda(source, id, env, captured));
                }
                let mut env = (*env).clone();
                for (&p, v) in parameters.iter().zip(&captured) {
                    bind(&source, p, v, &mut env);
                }
                self.nested(|check| check.expression(&source, node.children[2], &mut env))
            }
            V::Primitive(name, mut captured) => {
                captured.extend(args);
                self.primitive(name, captured)
            }
            _ => self.forget(&args, "an unknown function"),
        }
    }

    fn nested(&mut self, run: impl FnOnce(&mut Self) -> Eval) -> Eval {
        if self.depth >= 100 {
            return Err("calls are nested too deeply to follow".into());
        }
        self.depth += 1;
        let result = run(self);
        self.depth -= 1;
        result
    }

    fn definition(&mut self, target: Target, args: Vec<V>) -> Eval {
        let Some(name) = target.definition.clone() else {
            return Ok(V::Unknown);
        };
        let recursive = self.recursive(&target);
        let known = self.source(&target.module);
        let Some((parameters, body)) = known.as_ref().and_then(|s| s.functions.get(&name)) else {
            let constructor = self
                .files(&target)
                .and_then(|f| f.module.definitions.iter().find(|d| d.name.text == name))
                .is_some_and(|d| d.constructor_of.is_some() || d.variant.is_some());
            return if constructor {
                Ok(V::Tuple(args))
            } else {
                self.forget(&args, &name)
            };
        };
        if args.len() < parameters.len() {
            return Ok(V::Definition(target, args));
        }
        if recursive {
            self.forget(&args, &format!("{name} itself"))?;
            let mut arcs = BTreeMap::new();
            for (to, arg) in args.iter().enumerate() {
                if let V::Part(parts) = arg {
                    arcs.extend(parts.iter().map(|(&from, &strict)| ((from, to), strict)));
                }
            }
            self.calls.insert(Call {
                from: self.caller.clone(),
                to: name,
                arcs,
            });
            return Ok(V::Unknown);
        }
        if target.module == self.file.module.file && self.others.contains(&name) {
            return self.forget(&args, &name);
        }
        // Outside the group, only what the arguments carry matters.
        if args.iter().all(|v| matches!(v, V::Unknown)) {
            return Ok(V::Unknown);
        }
        let source = known.clone().unwrap();
        let mut env = parameters.iter().cloned().zip(args).collect();
        let body = *body;
        self.nested(|check| check.expression(&source, body, &mut env))
    }

    fn files(&self, target: &Target) -> Option<&Resolved> {
        if target.module == self.file.module.file {
            Some(self.file)
        } else {
            self.project.files.get(&target.module)
        }
    }

    fn primitive(&mut self, name: String, args: Vec<V>) -> Eval {
        let arity = match name.as_str() {
            "Some" | "Ok" | "Err" | "Stop" | "Continue" | "None" => return Ok(V::Tuple(args)),
            "fold" | "scan" | "foldWhile" | "tryFold" | "iterate" | "loopFuel" | "slice" => 3,
            "map" | "parMap" | "filter" | "sortBy" | "getOr" | "mapGet" | "mapRemove"
            | "mapErr" => 2,
            _ => 1,
        };
        if args.len() < arity {
            return Ok(V::Primitive(name, args));
        }
        let last = args.last().cloned().unwrap_or(V::Unknown);
        Ok(match (name.as_str(), args.as_slice()) {
            ("map" | "parMap", [f, xs]) => V::Seq(self.apply(f.clone(), vec![inside(xs)])?.into()),
            ("filter", [f, xs]) => {
                if !matches!(f, V::Unknown | V::Seq(_) | V::Part(_)) {
                    self.apply(f.clone(), vec![inside(xs)])?;
                }
                last
            }
            ("fold" | "scan" | "foldWhile" | "tryFold", [f, seed, xs]) => {
                self.forget(std::slice::from_ref(seed), &name)?;
                let next = self.apply(f.clone(), vec![V::Unknown, inside(xs)])?;
                self.forget(&[next], &name)?
            }
            ("iterate" | "loopFuel", [f, _, seed]) => {
                self.forget(std::slice::from_ref(seed), &name)?;
                let next = self.apply(f.clone(), vec![V::Unknown])?;
                self.forget(&[next], &name)?
            }
            ("mapErr", [f, _]) => {
                self.apply(f.clone(), vec![V::Unknown])?;
                V::Unknown
            }
            // These keep or drop items, so the result is no larger.
            (
                "reverse" | "sort" | "distinct" | "mapEntries" | "mapFromEntries" | "setItems"
                | "setFromItems" | "slice" | "sortBy" | "mapRemove",
                _,
            ) => last,
            // Joining the parts of a value drops only the inner boundaries.
            ("concatSeq", [V::Part(_)]) => last,
            ("concatSeq", [V::Seq(parts)]) => V::Seq(inside(parts).into()),
            ("mapGet", [_, table]) => match inside(table) {
                V::Tuple(entry) => entry.get(1).cloned().unwrap_or(V::Unknown),
                value => value,
            },
            ("getOr", [option, fallback]) => join(payload(option, 0), fallback.clone()),
            _ => self.forget(&args, &name)?,
        })
    }

    fn expression(&mut self, source: &Rc<Source>, id: NodeId, env: &mut Env) -> Eval {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err("the functions are too large to follow".into());
        }
        let node = &source.nodes[id];
        let children = &node.children;
        Ok(match node.kind {
            NodeKind::Name | NodeKind::Access => {
                if let Some((end, target)) = source.sites.get(&node.span.start)
                    && *end == node.span.end
                {
                    if self.recursive(target) {
                        self.seen.insert(node.span.start);
                    }
                    let target = target.clone();
                    let nullary = self
                        .source(&target.module)
                        .and_then(|s| Some(s.functions.get(target.definition.as_ref()?)?.0.len()))
                        == Some(0);
                    return if nullary && !self.recursive(&target) {
                        Ok(V::Unknown)
                    } else {
                        Ok(V::Definition(target, vec![]))
                    };
                }
                if node.kind == NodeKind::Access {
                    let base = self.expression(source, children[0], env)?;
                    return Ok(field(&base, source.text(*children.last().unwrap())));
                }
                let name = source.text(id);
                env.get(name)
                    .cloned()
                    .unwrap_or_else(|| V::Primitive(name.into(), vec![]))
            }
            NodeKind::Number | NodeKind::Rune | NodeKind::Wildcard | NodeKind::Hole => V::Unknown,
            NodeKind::Call | NodeKind::Apply => {
                let (callee, args) = self.call(source, id, env)?;
                self.apply(callee, args)?
            }
            NodeKind::Pipeline => {
                let input = self.expression(source, children[0], env)?;
                let stage = source.nodes[children[2]].kind;
                let (callee, mut args) = if matches!(stage, NodeKind::Call | NodeKind::Apply) {
                    self.call(source, children[2], env)?
                } else {
                    (self.expression(source, children[2], env)?, vec![])
                };
                args.push(input);
                self.apply(callee, args)?
            }
            NodeKind::Lambda => V::Lambda(source.clone(), id, Rc::new(env.clone()), vec![]),
            NodeKind::Group => match source.expressions(id).first() {
                Some(&inner) => self.expression(source, inner, env)?,
                None => V::Unknown,
            },
            NodeKind::Tuple => V::Tuple(self.all(source, source.expressions(id), env)?),
            NodeKind::List => {
                let items = self.all(source, source.expressions(id), env)?;
                let same = |items: &[V]| items.len() < 2 || !items.iter().any(|v| self.reaches(v));
                if !same(&items) {
                    self.forget(&items, "a list")?;
                }
                V::Seq(items.into_iter().fold(V::Never, join).into())
            }
            NodeKind::Record => {
                let mut fields = vec![];
                for part in source.expressions(id) {
                    let inner = &source.nodes[part].children;
                    let value = self.expression(source, *inner.last().unwrap(), env)?;
                    fields.push((source.text(inner[0]).to_owned(), value));
                }
                V::Record(fields)
            }
            NodeKind::Index => {
                let base = self.expression(source, children[0], env)?;
                let index = self.all(source, source.expressions(children[1]), env)?;
                self.forget(&index, "an index")?;
                inside(&base)
            }
            NodeKind::Propagate => {
                let value = self.expression(source, children[0], env)?;
                payload(&value, 0)
            }
            NodeKind::If => {
                self.expression(source, children[1], env)?;
                let yes = self.expression(source, children[3], env)?;
                let no = self.expression(source, children[5], env)?;
                self.join(yes, no)?
            }
            NodeKind::Match => {
                let value = self.expression(source, children[1], env)?;
                let mut result = V::Never;
                for &arm in &children[2..] {
                    let arm = &source.nodes[arm];
                    if arm.kind != NodeKind::MatchArm {
                        return Err("a match arm could not be read".into());
                    }
                    let mut scope = env.clone();
                    let tokens = &source.nodes[arm.children[0]].children;
                    let words: Vec<_> = tokens.iter().map(|&t| source.text(t)).collect();
                    let mut pattern = Pattern {
                        words: &words,
                        at: 0,
                        env: &mut scope,
                    };
                    pattern.any(&value);
                    if pattern.at != words.len() {
                        return Err(format!("the pattern {} could not be read", words.join(" ")));
                    }
                    if arm.children.len() == 5 {
                        self.expression(source, arm.children[2], &mut scope)?;
                    }
                    let body =
                        self.expression(source, *arm.children.last().unwrap(), &mut scope)?;
                    result = self.join(result, body)?;
                }
                result
            }
            NodeKind::For => {
                let items = self.expression(source, children[3], env)?;
                let mut scope = env.clone();
                scope.insert(source.text(children[1]).into(), inside(&items));
                self.expression(source, children[4], &mut scope)?;
                V::Unknown
            }
            NodeKind::Suite => {
                let mut result = V::Unknown;
                for &child in children {
                    result = self.expression(source, child, env)?;
                }
                result
            }
            NodeKind::Binding => {
                let value = self.expression(source, children[2], env)?;
                bind(source, children[0], &value, env);
                V::Unknown
            }
            NodeKind::Error => return Err("the body could not be read".into()),
            _ => {
                let parts = self.all(source, source.expressions(id), env)?;
                self.forget(&parts, "an operator")?
            }
        })
    }

    fn join(&self, a: V, b: V) -> Eval {
        if matches!(a, V::Never) || matches!(b, V::Never) {
            return Ok(join(a, b));
        }
        self.forget(&[a.clone(), b.clone()], "a choice between values")?;
        Ok(join(a, b))
    }

    fn all(
        &mut self,
        source: &Rc<Source>,
        ids: Vec<NodeId>,
        env: &mut Env,
    ) -> Result<Vec<V>, String> {
        ids.into_iter()
            .map(|id| self.expression(source, id, env))
            .collect()
    }

    fn call(
        &mut self,
        source: &Rc<Source>,
        id: NodeId,
        env: &mut Env,
    ) -> Result<(V, Vec<V>), String> {
        let node = &source.nodes[id];
        let callee = self.expression(source, node.children[0], env)?;
        let args = if node.kind == NodeKind::Call {
            source.expressions(node.children[1])
        } else {
            vec![node.children[1]]
        };
        Ok((callee, self.all(source, args, env)?))
    }
}

/// One payload of a constructor.
fn payload(v: &V, index: usize) -> V {
    match v {
        V::Tuple(items) => items.get(index).cloned().unwrap_or(V::Never),
        V::Part(_) | V::Never => inside(v),
        _ => V::Unknown,
    }
}

/// Bind the names of a destructuring pattern or a lambda parameter.
fn bind(source: &Source, id: NodeId, v: &V, env: &mut Env) {
    let node = &source.nodes[id];
    match node.kind {
        NodeKind::Name => {
            env.insert(source.text(id).into(), v.clone());
        }
        NodeKind::Group => source
            .expressions(id)
            .into_iter()
            .for_each(|id| bind(source, id, v, env)),
        NodeKind::Tuple => {
            for (i, id) in source.expressions(id).into_iter().enumerate() {
                bind(source, id, &field(v, &i.to_string()), env);
            }
        }
        NodeKind::Record => {
            for id in source.expressions(id) {
                let inner = &source.nodes[id].children;
                let part = field(v, source.text(inner[0]));
                bind(source, *inner.last().unwrap(), &part, env);
            }
        }
        _ => {}
    }
}

/// Match patterns are plain tokens in the syntax tree.
struct Pattern<'a> {
    words: &'a [&'a str],
    at: usize,
    env: &'a mut Env,
}

impl Pattern<'_> {
    fn eat(&mut self, word: &str) -> bool {
        let found = self.words.get(self.at) == Some(&word);
        self.at += usize::from(found);
        found
    }

    fn any(&mut self, v: &V) {
        self.one(v);
        while self.eat("|") {
            self.one(v);
        }
    }

    fn one(&mut self, v: &V) {
        let Some(&word) = self.words.get(self.at) else {
            return;
        };
        self.at += 1;
        match word {
            "(" => self.items(")", |i| field(v, &i.to_string())),
            "[" => {
                while !self.eat("]") && self.at < self.words.len() {
                    if self.eat("..") {
                        // The rest is no larger than a list with an item.
                        let first = self.words[..self.at - 1].last() == Some(&"[");
                        let rest = match v {
                            V::Part(parts) if !first => {
                                V::Part(parts.keys().map(|&i| (i, true)).collect())
                            }
                            v => v.clone(),
                        };
                        self.one(&rest);
                    } else {
                        self.any(&inside(v));
                    }
                    self.eat(",");
                }
            }
            "⟨" => {
                while !self.eat("⟩") && self.at < self.words.len() {
                    let label = self.words[self.at];
                    self.at += 1;
                    if self.eat(":") {
                        self.any(&field(v, label));
                    }
                    self.eat("∥");
                }
            }
            "-" => self.at += 1,
            _ if source::identifier(word) => {
                let mut name = word;
                while self.eat(".") {
                    name = self.words.get(self.at).copied().unwrap_or("");
                    self.at += 1;
                }
                if name.starts_with(char::is_uppercase) {
                    if self.eat("(") {
                        self.items(")", |i| payload(v, i));
                    }
                } else if !matches!(name, "true" | "false") {
                    self.env.insert(name.into(), v.clone());
                }
            }
            _ => {}
        }
    }

    fn items(&mut self, close: &str, part: impl Fn(usize) -> V) {
        let mut index = 0;
        while !self.eat(close) && self.at < self.words.len() {
            self.any(&part(index));
            index += 1;
            self.eat(",");
        }
    }
}

/// Follow every chain of calls. Refuse if one can repeat without shrinking.
fn shrinks(calls: &BTreeSet<Call>) -> Result<(), String> {
    let mut all = calls.clone();
    let mut work: Vec<_> = calls.iter().cloned().collect();
    while let Some(first) = work.pop() {
        if first.from == first.to {
            let twice = compose(&first, &first);
            let repeats = twice.arcs == first.arcs;
            let shrinks = first.arcs.iter().any(|(&(a, b), &strict)| a == b && strict);
            if repeats && !shrinks {
                return Err(format!(
                    "{} can call itself again without a smaller argument",
                    first.from
                ));
            }
        }
        for second in calls.iter().filter(|c| c.from == first.to) {
            let both = compose(&first, second);
            if all.insert(both.clone()) {
                work.push(both);
            }
        }
        if all.len() > MAX_CALLS {
            return Err("there are too many chains of calls to follow".into());
        }
    }
    Ok(())
}

fn compose(first: &Call, second: &Call) -> Call {
    let mut arcs = BTreeMap::new();
    for (&(a, b), &x) in &first.arcs {
        for (&(c, d), &y) in &second.arcs {
            if b == c {
                *arcs.entry((a, d)).or_insert(false) |= x || y;
            }
        }
    }
    Call {
        from: first.from.clone(),
        to: second.to.clone(),
        arcs,
    }
}

/// Functions that can call themselves, grouped with those they call back.
fn groups(file: &Resolved) -> Vec<BTreeSet<String>> {
    let next = |name: &str| {
        let refs = file.references.get(name).into_iter().flatten();
        refs.filter(|r| r.target.module == file.module.file)
            .filter_map(|r| r.target.definition.clone())
            .collect::<Vec<_>>()
    };
    let reach = |name: &String| {
        let (mut found, mut work) = (BTreeSet::new(), next(name));
        while let Some(name) = work.pop() {
            if found.insert(name.clone()) {
                work.extend(next(&name));
            }
        }
        found
    };
    let types: BTreeSet<_> = file
        .module
        .definitions
        .iter()
        .filter(|d| d.is_type_declaration())
        .map(|d| &d.name.text)
        .collect();
    let all: BTreeMap<_, _> = file
        .references
        .keys()
        .filter(|name| !types.contains(name))
        .map(|name| (name, reach(name)))
        .collect();
    let mut out: Vec<BTreeSet<String>> = vec![];
    for (name, found) in &all {
        if found.contains(*name) && !out.iter().any(|g| g.contains(*name)) {
            let back = |other: &&String| all.get(other).is_some_and(|r| r.contains(*name));
            out.push(found.iter().filter(back).cloned().collect());
        }
    }
    out
}

pub(super) fn judge(project: &Project, file: &Resolved, text: &str) -> Vec<Verdict> {
    let source = Rc::new(Source::new(file, text.into()));
    let groups = groups(file);
    let all: BTreeSet<_> = groups.iter().flatten().cloned().collect();
    groups
        .into_iter()
        .map(|group| {
            let mut check = Check {
                project,
                file,
                sources: [(source.file.clone(), source.clone())].into(),
                others: all.difference(&group).cloned().collect(),
                group: group.clone(),
                caller: String::new(),
                calls: BTreeSet::new(),
                seen: BTreeSet::new(),
                steps: 0,
                depth: 0,
            };
            let started = std::time::Instant::now();
            let result = check.run(&source);
            Verdict {
                group: group.into_iter().collect(),
                refused: result.err(),
                calls: check.calls.len(),
                steps: check.steps,
                time: started.elapsed(),
            }
        })
        .collect()
}

impl Check<'_> {
    fn run(&mut self, source: &Rc<Source>) -> Result<(), String> {
        for name in self.group.clone() {
            let (parameters, body) = source.functions.get(&name).ok_or("missing body")?;
            let mut env = parameters
                .iter()
                .enumerate()
                .map(|(i, p)| (p.clone(), V::Part([(i, false)].into())))
                .collect();
            self.caller = name.clone();
            let result = self.expression(source, *body, &mut env)?;
            self.forget(&[result], "its caller as a result")?;
            let span = source.nodes[*body].span.clone();
            for (at, (_, target)) in source.sites.range(span) {
                if self.recursive(target) && !self.seen.contains(at) {
                    return Err(format!("a recursive call in {name} was not reached"));
                }
            }
        }
        shrinks(&self.calls)
    }
}

mod tests;
