//! Source-level possible effects. This pass runs after lexical and module
//! resolution, before linking or selecting an execution backend.
use super::{
    Definition, Fragment, Project, Reference, Resolved, Target, resolve::location, stdlib,
};
use crate::{
    catalogue,
    source::{self, Kind},
    syntax_tree::{self, Node, NodeId, NodeKind},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
    sync::Arc,
};

#[derive(Debug, Default, Serialize)]
pub struct EffectSummary {
    pub inferred: BTreeSet<&'static str>,
    pub declared: Option<BTreeSet<String>>,
    pub checked_failures: BTreeSet<&'static str>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub latent_stream_effects: BTreeSet<&'static str>,
    pub callback_variables: BTreeSet<String>,
    #[serde(skip_serializing_if = "EffectParameters::is_empty")]
    pub effect_parameters: EffectParameters,
    #[serde(skip_serializing_if = "EffectParameters::is_empty")]
    pub latent_stream_parameters: EffectParameters,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub latent_stream_checked_failures: BTreeSet<&'static str>,
    pub unresolved_callback: bool,
    #[serde(skip)]
    behavior: Behavior,
    #[serde(skip)]
    arity: Option<usize>,
    #[serde(skip)]
    result: Value,
}

/// Uses of a definition's parameters that a concrete call must instantiate.
#[derive(Debug, Default, Serialize)]
pub struct EffectParameters {
    pub invoke: BTreeMap<String, BTreeSet<usize>>,
    pub pull: BTreeSet<String>,
    pub unresolved: bool,
}

impl EffectParameters {
    fn is_empty(&self) -> bool {
        self.invoke.is_empty() && self.pull.is_empty() && !self.unresolved
    }
}

impl fmt::Display for EffectParameters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, arities) in &self.invoke {
            for arity in arities {
                write!(f, "\n  invoke {name}/{arity}")?;
            }
        }
        for name in &self.pull {
            write!(f, "\n  pull {name}")?;
        }
        if self.unresolved {
            write!(f, "\n  unresolved")?;
        }
        Ok(())
    }
}

impl fmt::Display for EffectSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn set<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
            format!("{{{}}}", values.into_iter().collect::<Vec<_>>().join(", "))
        }
        writeln!(
            f,
            "Inferred effects: {}",
            set(self.inferred.iter().copied())
        )?;
        writeln!(
            f,
            "Declared effects: {}",
            self.declared.as_ref().map_or_else(
                || "none".into(),
                |names| set(names.iter().map(String::as_str))
            )
        )?;
        write!(
            f,
            "Checked failures: {}",
            set(self.checked_failures.iter().copied())
        )?;
        if !self.callback_variables.is_empty() {
            write!(
                f,
                "\nCallback effects: {}",
                set(self.callback_variables.iter().map(String::as_str))
            )?;
        }
        if self.unresolved_callback {
            write!(f, "\nUnresolved callback effects")?;
        }
        if !self.effect_parameters.is_empty() {
            write!(f, "\nEffect parameters:{}", self.effect_parameters)?;
        }
        if !self.latent_stream_effects.is_empty() {
            write!(
                f,
                "\nLatent stream effects: {}",
                set(self.latent_stream_effects.iter().copied())
            )?;
        }
        if !self.latent_stream_checked_failures.is_empty() {
            write!(
                f,
                "\nLatent stream checked failures: {}",
                set(self.latent_stream_checked_failures.iter().copied())
            )?;
        }
        if !self.latent_stream_parameters.is_empty() {
            write!(
                f,
                "\nLatent stream effect parameters:{}",
                self.latent_stream_parameters
            )?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Cause {
    site: String,
    next: Option<Arc<Self>>,
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.site)?;
        let mut next = self.next.as_deref();
        while let Some(cause) = next {
            write!(f, " → {}", cause.site)?;
            next = cause.next.as_deref();
        }
        Ok(())
    }
}

impl Drop for Cause {
    fn drop(&mut self) {
        let mut next = self.next.take();
        while let Some(cause) = next.and_then(Arc::into_inner) {
            let mut cause = cause;
            next = cause.next.take();
        }
    }
}

impl Cause {
    fn followed_by(&self, tail: Arc<Self>) -> Arc<Self> {
        let mut sites = vec![&self.site];
        let mut next = self.next.as_deref();
        while let Some(cause) = next {
            sites.push(&cause.site);
            next = cause.next.as_deref();
        }
        sites.into_iter().rev().fold(tail, |next, site| {
            Arc::new(Self {
                site: site.clone(),
                next: Some(next),
            })
        })
    }
}

#[derive(Debug, Default)]
struct Behavior {
    effects: BTreeMap<&'static str, Arc<Cause>>,
    failures: BTreeSet<&'static str>,
    deferred: Vec<Deferred>,
    unknown: Option<Arc<Cause>>,
}

#[derive(Clone, Debug)]
enum Deferred {
    Invoke {
        callee: Value,
        args: Vec<Value>,
        cause: Arc<Cause>,
    },
    Pull {
        producer: Value,
        cause: Arc<Cause>,
    },
}

impl Deferred {
    fn cause(&self) -> &Arc<Cause> {
        match self {
            Self::Invoke { cause, .. } | Self::Pull { cause, .. } => cause,
        }
    }
}

fn effect_parameters(
    operations: &[Deferred],
    unknown: bool,
    definition: &Definition,
) -> EffectParameters {
    let mut parameters = EffectParameters {
        unresolved: unknown,
        ..EffectParameters::default()
    };
    for operation in operations {
        let (value, arity) = match operation {
            Deferred::Invoke { callee, args, .. } => (callee, Some(args.len())),
            Deferred::Pull { producer, .. } => (producer, None),
        };
        let index = match value {
            Value::Parameter(index)
            | Value::Returned {
                parameter: index, ..
            } => *index,
            _ => unreachable!("only symbolic values can defer an effect"),
        };
        let name = &definition.parameters.as_ref().unwrap()[index].text;
        if let Some(arity) = arity {
            parameters
                .invoke
                .entry(name.clone())
                .or_default()
                .insert(arity);
        } else {
            parameters.pull.insert(name.clone());
        }
    }
    parameters
}

#[derive(Clone, Debug, Default)]
enum Value {
    #[default]
    Data,
    Definition(Target, Vec<Value>),
    Primitive(String, Vec<Value>),
    Parameter(usize),
    // Index into the owning summary's deferred operations. Specialization
    // supplies the result of that operation (which may itself be symbolic).
    Returned {
        operation: usize,
        parameter: usize,
    },
    Lambda(
        Arc<EffectSource>,
        NodeId,
        BTreeMap<String, Value>,
        Vec<Value>,
    ),
    Stream(Arc<StreamEffects>),
    FileStream,
    Alternatives(Vec<Value>),
}

#[derive(Debug)]
struct StreamEffects {
    upstream: Option<Value>,
    callback: Option<Value>,
}

impl Value {
    fn stream(upstream: Option<Self>, callback: Option<Self>) -> Self {
        Self::Stream(Arc::new(StreamEffects { upstream, callback }))
    }

    fn may_be_stream(&self) -> bool {
        matches!(
            self,
            Self::Stream(_) | Self::FileStream | Self::Parameter(_) | Self::Returned { .. }
        ) || matches!(self, Self::Alternatives(values) if values.iter().all(Self::may_be_stream))
    }
}

impl Value {
    fn specialize(self, args: &[Value], results: &[Value]) -> Self {
        let substitute = |values: Vec<Self>| {
            values
                .into_iter()
                .map(|value| value.specialize(args, results))
                .collect()
        };
        match self {
            Self::Parameter(index) => args.get(index).cloned().unwrap_or_default(),
            Self::Returned { operation, .. } => results[operation].clone(),
            Self::Definition(target, captured) => Self::Definition(target, substitute(captured)),
            Self::Primitive(name, captured) => Self::Primitive(name, substitute(captured)),
            Self::Lambda(source, node, locals, captured) => Self::Lambda(
                source,
                node,
                locals
                    .into_iter()
                    .map(|(name, value)| (name, value.specialize(args, results)))
                    .collect(),
                substitute(captured),
            ),
            Self::Data => Self::Data,
            Self::FileStream => Self::FileStream,
            Self::Stream(producer) => Self::stream(
                producer
                    .upstream
                    .clone()
                    .map(|value| value.specialize(args, results)),
                producer
                    .callback
                    .clone()
                    .map(|value| value.specialize(args, results)),
            ),
            Self::Alternatives(values) => Self::Alternatives(substitute(values)),
        }
    }
}

// Returned closures retain the syntax and resolved references of their
// definition, even when instantiated from a different module.
#[derive(Debug)]
struct EffectSource {
    module: PathBuf,
    text: Box<str>,
    nodes: Vec<Node>,
    starts: Vec<usize>,
    sites: BTreeMap<usize, (Target, Fragment)>,
}

impl EffectSource {
    fn text(&self, id: NodeId) -> &str {
        &self.text[self.nodes[id].span.clone()]
    }
}

struct Analysis<'a> {
    file: &'a Resolved,
    project: &'a Project,
    local: &'a BTreeMap<String, EffectSummary>,
    syntax: Arc<EffectSource>,
    behavior: Behavior,
    active_lambdas: BTreeSet<(PathBuf, NodeId)>,
    specialization_depth: usize,
}

impl Analysis<'_> {
    fn fragment(&self, id: NodeId) -> Fragment {
        let span = &self.syntax.nodes[id].span;
        let line = self.syntax.starts.partition_point(|p| *p <= span.start) - 1;
        Fragment {
            line,
            start: span.start - self.syntax.starts[line],
            end: span.end - self.syntax.starts[line],
            text: self.syntax.text(id).into(),
        }
    }

    fn cause(&self, at: &Fragment, next: Option<Arc<Cause>>) -> Arc<Cause> {
        Arc::new(Cause {
            site: format!("{} at {}", at.text, location(&self.syntax.module, at)),
            next,
        })
    }

    fn summary(&self, target: &Target) -> &EffectSummary {
        let name = target.definition.as_ref().unwrap();
        if target.module == self.file.module.file {
            &self.local[name]
        } else {
            &self.project.files[&target.module].effects[name]
        }
    }

    fn primitive(&mut self, name: &str, at: &Fragment, through: Option<Arc<Cause>>) {
        for entry in catalogue::find(name) {
            self.behavior.failures.extend(entry.failures);
            for &effect in entry.effects {
                if !self.behavior.effects.contains_key(effect) {
                    let cause = self.cause(at, through.clone());
                    self.behavior.effects.insert(effect, cause);
                }
            }
        }
    }

    fn include(
        &mut self,
        target: &Target,
        args: &[Value],
        at: &Fragment,
        through: Option<Arc<Cause>>,
    ) -> Value {
        // Instantiation can invoke a concrete callback that calls back into
        // this same summary. Bound the analysis and fail closed in a bound.
        if self.specialization_depth >= 64 {
            let cause = self.cause(at, through);
            self.behavior.unknown.get_or_insert(cause);
            return Value::Data;
        }
        let summary = self.summary(target);
        let effects = summary.behavior.effects.clone();
        let failures = summary.behavior.failures.clone();
        let deferred = summary.behavior.deferred.clone();
        let unknown = summary.behavior.unknown.clone();
        let result = summary.result.clone();
        let witness = |cause: Arc<Cause>| match &through {
            Some(prefix) => Some(prefix.followed_by(cause)),
            None => Some(cause),
        };
        for (effect, cause) in effects {
            if !self.behavior.effects.contains_key(effect) {
                let cause = self.cause(at, witness(cause));
                self.behavior.effects.insert(effect, cause);
            }
        }
        self.behavior.failures.extend(failures);
        self.specialization_depth += 1;
        let mut results = Vec::with_capacity(deferred.len());
        for operation in deferred {
            results.push(match operation {
                Deferred::Invoke {
                    callee,
                    args: input,
                    cause,
                } => self.apply(
                    callee.specialize(args, &results),
                    input
                        .into_iter()
                        .map(|value| value.specialize(args, &results))
                        .collect(),
                    at,
                    witness(cause),
                ),
                Deferred::Pull { producer, cause } => {
                    self.pull(producer.specialize(args, &results), at, witness(cause));
                    Value::Data
                }
            });
        }
        self.specialization_depth -= 1;
        if self.behavior.unknown.is_none() {
            self.behavior.unknown = unknown.map(|cause| self.cause(at, witness(cause)));
        }
        result.specialize(args, &results)
    }

    fn defer(&mut self, operation: Deferred) -> Option<usize> {
        let index = self.behavior.deferred.len();
        // A chain of helpers can double its deferred calls at each level.
        if index >= 256 {
            self.behavior
                .unknown
                .get_or_insert_with(|| operation.cause().clone());
            return None;
        }
        self.behavior.deferred.push(operation);
        Some(index)
    }

    fn join(mut values: Vec<Value>) -> Value {
        match values.len() {
            0 => Value::Data,
            1 => values.pop().unwrap(),
            _ if values.iter().all(|value| matches!(value, Value::Data)) => Value::Data,
            _ => Value::Alternatives(values),
        }
    }

    fn pull(&mut self, producer: Value, at: &Fragment, through: Option<Arc<Cause>>) {
        match producer {
            Value::FileStream => {
                let cause = self.cause(at, through);
                self.behavior.effects.entry("fs.read").or_insert(cause);
            }
            Value::Stream(producer) => {
                if let Some(upstream) = producer.upstream.clone() {
                    self.pull(upstream, at, through.clone());
                }
                if let Some(callback) = producer.callback.clone() {
                    self.apply(callback, vec![Value::Data], at, through);
                }
            }
            Value::Alternatives(values) => {
                for value in values {
                    self.pull(value, at, through.clone());
                }
            }
            Value::Parameter(_) | Value::Returned { .. } => {
                let cause = self.cause(at, through);
                self.defer(Deferred::Pull { producer, cause });
            }
            _ => {
                let cause = self.cause(at, through);
                self.behavior.unknown.get_or_insert(cause);
            }
        }
    }

    fn apply(
        &mut self,
        value: Value,
        args: Vec<Value>,
        at: &Fragment,
        through: Option<Arc<Cause>>,
    ) -> Value {
        match value {
            Value::Definition(target, mut captured) => {
                captured.extend(args);
                if self
                    .summary(&target)
                    .arity
                    .is_some_and(|arity| captured.len() < arity)
                {
                    Value::Definition(target, captured)
                } else {
                    self.include(&target, &captured, at, through)
                }
            }
            Value::Primitive(name, mut captured) => {
                captured.extend(args);
                if let Some(arity) = catalogue::find(&name).map(|p| p.arity).min()
                    && captured.len() < arity
                {
                    return Value::Primitive(name, captured);
                }
                self.primitive(&name, at, through.clone());
                match (name.as_str(), captured.as_slice()) {
                    ("streamFrom", [_]) => return Value::stream(None, None),
                    ("unfoldStream", [callback, _]) => {
                        return Value::stream(None, Some(callback.clone()));
                    }
                    ("mapStream", [callback, upstream]) => {
                        return Value::stream(Some(upstream.clone()), Some(callback.clone()));
                    }
                    ("takeUpTo" | "unicodeWordFrequencies", [_, producer]) => {
                        self.pull(producer.clone(), at, through.clone())
                    }
                    _ => {}
                }
                let callback_arity = match name.as_str() {
                    "map" | "mapRows" | "parMap" | "iterate" | "mapErr" => 1,
                    "fold" | "scan" | "foldWhile" | "tryFold" => 2,
                    _ => 0,
                };
                if callback_arity != 0 {
                    self.apply(
                        captured.remove(0),
                        vec![Value::Data; callback_arity],
                        at,
                        through,
                    );
                }
                Value::Data
            }
            Value::Parameter(parameter) | Value::Returned { parameter, .. } => {
                let cause = self.cause(at, through);
                self.defer(Deferred::Invoke {
                    callee: value,
                    args,
                    cause,
                })
                .map_or(Value::Data, |operation| Value::Returned {
                    operation,
                    parameter,
                })
            }
            Value::Lambda(source, id, mut locals, mut captured) => {
                let previous = std::mem::replace(&mut self.syntax, source.clone());
                let children = &source.nodes[id].children;
                let parameters = if source.nodes[children[0]].kind == NodeKind::Name {
                    vec![children[0]]
                } else {
                    self.expressions(children[0]).collect()
                };
                captured.extend(args);
                if captured.len() < parameters.len() {
                    self.syntax = previous;
                    return Value::Lambda(source, id, locals, captured);
                }
                let key = (source.module.clone(), id);
                if self.active_lambdas.len() >= 64 || !self.active_lambdas.insert(key.clone()) {
                    self.syntax = previous;
                    return self.apply(Value::Data, captured, at, through);
                }
                for (p, value) in parameters.into_iter().zip(captured) {
                    locals.insert(source.text(p).into(), value);
                }
                let result = self.expression(children[2], &mut locals, None);
                self.active_lambdas.remove(&key);
                self.syntax = previous;
                result
            }
            Value::Alternatives(values) => {
                let results = values
                    .into_iter()
                    .map(|value| self.apply(value, args.clone(), at, through.clone()))
                    .collect();
                Self::join(results)
            }
            Value::Data | Value::Stream(_) | Value::FileStream => {
                if self.behavior.unknown.is_none() {
                    self.behavior.unknown = Some(self.cause(at, through));
                }
                Value::Data
            }
        }
    }

    fn expressions(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.syntax.nodes[id]
            .children
            .iter()
            .copied()
            .filter(|&child| self.syntax.nodes[child].kind != NodeKind::Token)
    }

    fn expression(
        &mut self,
        id: NodeId,
        locals: &mut BTreeMap<String, Value>,
        piped: Option<Value>,
    ) -> Value {
        use NodeKind::*;
        let syntax = self.syntax.clone();
        let node = &syntax.nodes[id];
        let children = &node.children;
        let at = self.fragment(id);
        match node.kind {
            Name | Access => {
                let value = if let Some((target, site)) = syntax.sites.get(&node.span.start)
                    && site.end == at.end
                {
                    if self.summary(target).arity.is_none() {
                        self.include(target, &[], &at, None)
                    } else {
                        Value::Definition(target.clone(), vec![])
                    }
                } else if node.kind == Name {
                    locals.get(&at.text).cloned().unwrap_or_else(|| {
                        if crate::names::builtin(&at.text)
                            || stdlib::private_primitive(&syntax.module, &at.text)
                        {
                            Value::Primitive(at.text.clone(), vec![])
                        } else {
                            Value::Data
                        }
                    })
                } else {
                    self.expression(children[0], locals, None);
                    Value::Data
                };
                if let Some(input) = piped {
                    self.apply(value, vec![input], &at, None)
                } else {
                    value
                }
            }
            Call | Apply => {
                let value = self.expression(children[0], locals, None);
                let arguments = if node.kind == Call {
                    self.expressions(children[1]).collect::<Vec<_>>()
                } else {
                    vec![children[1]]
                };
                let mut args = arguments
                    .into_iter()
                    .map(|arg| self.expression(arg, locals, None))
                    .collect::<Vec<_>>();
                args.extend(piped);
                self.apply(value, args, &self.fragment(children[0]), None)
            }
            Pipeline => {
                let left = self.expression(children[0], locals, None);
                self.expression(children[2], locals, Some(left))
            }
            If => {
                self.expression(children[1], locals, None);
                let yes = self.expression(children[3], locals, piped.clone());
                let no = self.expression(children[5], locals, piped);
                Self::join(vec![yes, no])
            }
            For => {
                self.expression(children[3], locals, None);
                let mut body_locals = locals.clone();
                body_locals.insert(syntax.text(children[1]).into(), Value::Data);
                self.expression(children[4], &mut body_locals, None);
                Value::Data
            }
            Match => {
                self.expression(children[1], locals, None);
                let mut values = vec![];
                for &arm in &children[2..] {
                    let arm = &syntax.nodes[arm];
                    if arm.kind != MatchArm {
                        self.conservative(arm.span.clone(), locals);
                        continue;
                    }
                    let mut scope = locals.clone();
                    let pattern = &syntax.nodes[arm.children[0]];
                    for (i, &token) in pattern.children.iter().enumerate() {
                        let name = syntax.text(token);
                        let prev = i.checked_sub(1).map(|i| syntax.text(pattern.children[i]));
                        let next = pattern.children.get(i + 1).map(|&token| syntax.text(token));
                        if crate::source::identifier(name)
                            && !name.starts_with(char::is_uppercase)
                            && !crate::names::keywords().any(|word| word == name)
                            && prev != Some(".")
                            && !matches!(next, Some("." | ":" | "("))
                        {
                            scope.insert(name.into(), Value::Data);
                        }
                    }
                    if arm.children.len() == 5 {
                        self.expression(arm.children[2], &mut scope, None);
                    }
                    values.push(self.expression(
                        *arm.children.last().unwrap(),
                        &mut scope,
                        piped.clone(),
                    ));
                }
                Self::join(values)
            }
            Lambda => {
                let value = Value::Lambda(syntax, id, locals.clone(), vec![]);
                if let Some(input) = piped {
                    self.apply(value, vec![input], &at, None)
                } else {
                    value
                }
            }
            Binding => {
                let value = self.expression(children[2], locals, None);
                locals.insert(syntax.text(children[0]).into(), value);
                Value::Data
            }
            Group => {
                let expression = self.expressions(id).next();
                expression.map_or(Value::Data, |expr| self.expression(expr, locals, piped))
            }
            Index => {
                let base = children[0];
                let name = syntax.text(base);
                if matches!(name, "einsum" | "reshape")
                    && !locals.contains_key(name)
                    && !syntax.sites.contains_key(&syntax.nodes[base].span.start)
                {
                    let captured = if name == "reshape" {
                        vec![Value::Data]
                    } else {
                        vec![]
                    };
                    let callable = Value::Primitive(name.into(), captured);
                    if let Some(input) = piped {
                        self.apply(callable, vec![input], &at, None)
                    } else {
                        callable
                    }
                } else {
                    self.behavior.failures.insert("bounds");
                    self.expression(base, locals, None);
                    self.expression(children[1], locals, None);
                    Value::Data
                }
            }
            Error => {
                self.conservative(node.span.clone(), locals);
                Value::Data
            }
            Suite => {
                let mut result = Value::Data;
                for &child in children {
                    result = self.expression(child, locals, None);
                }
                result
            }
            _ => {
                if node.kind == Negate {
                    self.primitive("negate", &at, None);
                }
                for &child in children {
                    if syntax.nodes[child].kind == Token {
                        self.primitive(syntax.text(child), &self.fragment(child), None);
                    } else {
                        self.expression(child, locals, None);
                    }
                }
                Value::Data
            }
        }
    }

    /// Include all resolved dependencies of recovered syntax; never silently
    /// drop effects because a region could not be parsed.
    fn conservative(&mut self, span: std::ops::Range<usize>, locals: &BTreeMap<String, Value>) {
        let syntax = self.syntax.clone();
        for (_, (target, site)) in syntax.sites.range(span.clone()) {
            self.include(target, &[], site, None);
        }
        let text = &syntax.text[span.clone()];
        let tokens = source::scan(text).tokens;
        for (i, token) in tokens.iter().enumerate() {
            let word = &text[token.span.clone()];
            if syntax.sites.contains_key(&(span.start + token.span.start)) {
                continue;
            }
            let absolute = span.start + token.span.start;
            let line = syntax.starts.partition_point(|p| *p <= absolute) - 1;
            let at = Fragment {
                text: word.into(),
                line,
                start: absolute - syntax.starts[line],
                end: span.start + token.span.end - syntax.starts[line],
            };
            if let Some(local) = locals.get(word) {
                let previous = i.checked_sub(1).map(|i| &text[tokens[i].span.clone()]);
                let next = tokens.get(i + 1).map(|t| &text[t.span.clone()]);
                if previous != Some(".") && (previous == Some("→") || next == Some("(")) {
                    match local {
                        Value::Definition(target, captured) => {
                            self.include(target, captured, &at, None);
                        }
                        Value::Lambda(..) => {
                            let cause = self.cause(&at, None);
                            self.behavior.unknown.get_or_insert(cause);
                        }
                        other => {
                            self.apply(other.clone(), vec![Value::Data], &at, None);
                        }
                    }
                }
            } else {
                self.primitive(word, &at, None);
            }
        }
    }
}

impl Project {
    pub fn effects(&self, target: &Target) -> Option<&EffectSummary> {
        self.files
            .get(&target.module)?
            .effects
            .get(target.definition.as_ref()?)
    }

    pub(super) fn infer_effects(
        &self,
        file: &Resolved,
        source: &str,
        order: Vec<&str>,
    ) -> Result<BTreeMap<String, EffectSummary>, String> {
        let tree = syntax_tree::parse(source);
        let starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(at, _)| at + 1))
            .collect::<Vec<_>>();
        let suites = tree.nodes[tree.root]
            .children
            .iter()
            .filter_map(|&id| {
                let node = &tree.nodes[id];
                (node.kind == NodeKind::Definition).then_some(node)?;
                let name = node
                    .children
                    .iter()
                    .find(|&&child| tree.nodes[child].kind == NodeKind::Name)?;
                let suite = node
                    .children
                    .iter()
                    .find(|&&child| tree.nodes[child].kind == NodeKind::Suite)?;
                Some((&source[tree.nodes[*name].span.clone()], *suite))
            })
            .collect::<BTreeMap<_, _>>();
        let definitions = file
            .module
            .definitions
            .iter()
            .map(|def| (def.name.text.as_str(), def))
            .collect::<BTreeMap<_, _>>();
        let syntax = Arc::new(EffectSource {
            module: file.module.file.clone(),
            text: source.into(),
            nodes: tree.nodes,
            sites: file
                .references
                .values()
                .flatten()
                .map(|reference| {
                    let site = &reference.site;
                    (
                        starts[site.line] + site.start,
                        (reference.target.clone(), site.clone()),
                    )
                })
                .collect(),
            starts,
        });
        let starts = &syntax.starts;
        let mut summaries = BTreeMap::new();
        for name in order {
            let definition = definitions[name];
            let mut analysis = Analysis {
                file,
                project: self,
                local: &summaries,
                syntax: syntax.clone(),
                behavior: Behavior::default(),
                active_lambdas: BTreeSet::new(),
                specialization_depth: 0,
            };
            if let Some(op) = stdlib::host_op(&file.module.file, name) {
                analysis.primitive(op.catalogue_name(), &definition.name, None);
                for effect in op.effects() {
                    let cause = analysis.cause(&definition.name, None);
                    analysis.behavior.effects.insert(effect, cause);
                }
                if matches!(
                    op,
                    super::HostOp::Task(super::TaskOp::Scope | super::TaskOp::Spawn)
                ) {
                    let cause = analysis.cause(&definition.name, None);
                    analysis.defer(Deferred::Invoke {
                        callee: Value::Parameter(0),
                        args: vec![Value::Data],
                        cause,
                    });
                }
                if matches!(op, super::HostOp::WithFile) {
                    let cause = analysis.cause(&definition.name, None);
                    analysis.defer(Deferred::Invoke {
                        callee: Value::Parameter(2),
                        args: vec![Value::Data],
                        cause,
                    });
                }
            }
            let mut locals = definition
                .parameters
                .iter()
                .flatten()
                .enumerate()
                .map(|(index, p)| (p.text.clone(), Value::Parameter(index)))
                .collect();
            let result = if matches!(
                stdlib::host_op(&file.module.file, name),
                Some(super::HostOp::StreamFile)
            ) {
                Value::FileStream
            } else if let Some(&suite) = suites.get(name) {
                analysis.expression(suite, &mut locals, None)
            } else {
                if let (Some(first), Some(last)) = (definition.body.first(), definition.body.last())
                {
                    analysis.conservative(
                        starts[first.line] + first.start..starts[last.line] + last.end,
                        &locals,
                    );
                }
                Value::Data
            };
            let behavior = std::mem::take(&mut analysis.behavior);
            let latent_start = if result.may_be_stream() {
                // A returned producer may refer to the result of an immediate
                // symbolic invocation. Preserve its slots during inspection.
                analysis.behavior.deferred = behavior.deferred.clone();
                analysis.pull(result.clone(), &definition.name, None);
                behavior.deferred.len()
            } else {
                0
            };
            let latent = analysis.behavior;
            let latent_stream_parameters = effect_parameters(
                &latent.deferred[latent_start..],
                latent.unknown.is_some(),
                definition,
            );
            let effect_parameters =
                effect_parameters(&behavior.deferred, behavior.unknown.is_some(), definition);
            let declared = definition.effects.as_ref().map(|names| {
                names
                    .iter()
                    .map(|name| name.text.clone())
                    .collect::<BTreeSet<_>>()
            });
            if let Some(bound) = &declared {
                let at = location(&file.module.file, &definition.name);
                if let Some((effect, cause)) = behavior
                    .effects
                    .iter()
                    .find(|(effect, _)| !bound.contains(**effect))
                {
                    return Err(format!(
                        "{at}: effects bound for '{name}' does not include '{effect}': {cause}"
                    ));
                }
                if let Some(cause) = behavior
                    .unknown
                    .as_ref()
                    .or_else(|| behavior.deferred.first().map(Deferred::cause))
                {
                    return Err(format!(
                        "{at}: cannot verify effects bound for '{name}' with unresolved callback effects: {cause}"
                    ));
                }
            }
            summaries.insert(
                name.into(),
                EffectSummary {
                    inferred: behavior.effects.keys().copied().collect(),
                    declared,
                    checked_failures: behavior.failures.clone(),
                    latent_stream_effects: latent.effects.keys().copied().collect(),
                    latent_stream_checked_failures: latent.failures,
                    callback_variables: effect_parameters
                        .invoke
                        .keys()
                        .chain(&effect_parameters.pull)
                        .cloned()
                        .collect(),
                    effect_parameters,
                    latent_stream_parameters,
                    unresolved_callback: behavior.unknown.is_some(),
                    behavior,
                    result,
                    arity: self
                        .constructor(
                            file,
                            &Target {
                                module: file.module.file.clone(),
                                definition: Some(name.into()),
                            },
                        )
                        .map(|(_, case)| case.payload.len())
                        .or_else(|| definition.parameters.as_ref().map(Vec::len))
                        .or_else(|| {
                            definition
                                .signature
                                .iter()
                                .any(|part| part.text.contains('→'))
                                .then_some(1)
                        }),
                },
            );
        }
        for definition in &file.module.definitions {
            for reference in file
                .contracts
                .get(&definition.name.text)
                .into_iter()
                .flatten()
            {
                if !matches!(reference.binding, super::ContractBinding::Parameter(_)) {
                    continue;
                }
                let site = &reference.site;
                let suffix = &source[starts[site.line] + site.end..];
                if suffix
                    .lines()
                    .next()
                    .is_some_and(|line| line.trim_start().starts_with('('))
                {
                    let at = location(&file.module.file, site);
                    return Err(format!(
                        "{at}: contract predicate must be pure: callback '{}' has unresolved effects",
                        site.text
                    ));
                }
            }
            for call in self.predicate_calls(file, definition)? {
                let name = call.target.definition.as_ref().unwrap();
                let summary = if call.target.module == file.module.file {
                    &summaries[name]
                } else {
                    &self.files[&call.target.module].effects[name]
                };
                let at = location(&file.module.file, &call.site);
                if let Some((effect, cause)) = summary.behavior.effects.first_key_value() {
                    return Err(format!(
                        "{at}: contract predicate must be pure: '{}' calls {cause}; possible effect '{effect}'",
                        call.site.text
                    ));
                }
                if let Some(cause) = summary
                    .behavior
                    .unknown
                    .as_ref()
                    .or_else(|| summary.behavior.deferred.first().map(Deferred::cause))
                {
                    return Err(format!(
                        "{at}: contract predicate must be pure: '{}' has unresolved callback effects: {cause}",
                        call.site.text
                    ));
                }
            }
        }
        Ok(summaries)
    }

    pub(super) fn predicate_calls(
        &self,
        file: &Resolved,
        def: &Definition,
    ) -> Result<Vec<Reference>, String> {
        let mut calls = Vec::new();
        for clause in &def.clauses {
            let tokens = source::scan(&clause.text).tokens;
            let word = |i: usize| tokens.get(i).map(|t| &clause.text[t.span.clone()]);
            for i in 1..tokens.len() {
                if tokens[i].kind != Kind::Name || word(i - 1) == Some(".") {
                    continue;
                }
                let base = word(i).unwrap();
                if base == "result"
                    || def.parameters.iter().flatten().any(|p| p.text == base)
                    || !file.bindings.contains_key(base)
                {
                    continue;
                }
                let mut end = i + 1;
                while word(end) == Some(".")
                    && tokens.get(end + 1).is_some_and(|t| t.kind == Kind::Name)
                {
                    end += 2;
                }
                if word(end) != Some("(") {
                    continue;
                }
                let path = (i..end)
                    .step_by(2)
                    .map(|j| Fragment {
                        text: word(j).unwrap().into(),
                        line: clause.line,
                        start: clause.start + tokens[j].span.start,
                        end: clause.start + tokens[j].span.end,
                    })
                    .collect::<Vec<_>>();
                if let Some(reference) = self.value_reference(file, &path)? {
                    calls.push(reference);
                }
            }
        }
        Ok(calls)
    }
}
