//! Source-level possible effects. This pass runs after lexical and module
//! resolution, before linking or selecting an execution backend.
use super::{
    ChannelOp, Definition, Fragment, HostOp, Project, Reference, Resolved, Target, TaskOp, TimeOp,
    resolve::location, stdlib,
};
use crate::{
    catalogue,
    roles::{self, Role},
    source::{self, Kind},
    syntax_tree::{self, Node, NodeId, NodeKind},
};
use serde::{Serialize, Serializer, ser::SerializeSeq};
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
    pub no_suspend: bool,
    #[serde(
        rename = "suspension_summary",
        serialize_with = "SuspensionSummary::serialize_reasons"
    )]
    suspension: SuspensionSummary,
    #[serde(
        rename = "latent_stream_suspension_summary",
        skip_serializing_if = "SuspensionSummary::is_empty",
        serialize_with = "SuspensionSummary::serialize_reasons"
    )]
    latent_stream_suspension: SuspensionSummary,
    #[serde(skip)]
    behavior: Behavior,
    #[serde(skip)]
    arity: Option<usize>,
    /// Whether the definition is a value such as `limit ← 100`.
    #[serde(skip)]
    pub(super) constant: bool,
    /// See [`Definition::gives`].
    #[serde(skip)]
    pub(super) gives: usize,
    #[serde(skip)]
    result: Value,
}

#[derive(Serialize)]
struct EffectWitnessView<'a> {
    #[serde(flatten)]
    summary: &'a EffectSummary,
    suspension: &'a SuspensionSummary,
    #[serde(skip_serializing_if = "SuspensionSummary::is_empty")]
    latent_stream_suspension: &'a SuspensionSummary,
}

impl fmt::Display for EffectWitnessView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.summary.describe(f, true)
    }
}

#[derive(Debug, Default, Serialize)]
struct SuspensionSummary {
    witnesses: BTreeMap<&'static str, Witness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unresolved: Option<Witness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parameter: Option<Witness>,
}

impl SuspensionSummary {
    fn from_behavior(behavior: &Behavior, deferred_start: usize) -> Self {
        Self {
            witnesses: behavior
                .suspension
                .iter()
                .map(|(&reason, cause)| (reason, Witness(cause.clone())))
                .collect(),
            unresolved: behavior
                .unknown
                .clone()
                .or_else(|| behavior.suspension_unknown.clone())
                .map(Witness),
            parameter: behavior.deferred[deferred_start..]
                .first()
                .map(|operation| Witness(operation.cause().clone())),
        }
    }

    fn is_empty(&self) -> bool {
        self.witnesses.is_empty() && self.unresolved.is_none() && self.parameter.is_none()
    }

    fn serialize_reasons<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Reasons<'a> {
            reasons: Vec<&'a str>,
            unresolved: bool,
            depends_on_parameter: bool,
        }
        Reasons {
            reasons: self.witnesses.keys().copied().collect(),
            unresolved: self.unresolved.is_some(),
            depends_on_parameter: self.parameter.is_some(),
        }
        .serialize(serializer)
    }

    fn describe(&self, f: &mut fmt::Formatter<'_>, label: &str, witnesses: bool) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "\n{label}: none");
        }
        write!(f, "\n{label}:")?;
        for (reason, cause) in &self.witnesses {
            write!(f, "\n  {reason}")?;
            if witnesses {
                write!(f, ": {cause}")?;
            }
        }
        if let Some(cause) = &self.unresolved {
            write!(f, "\n  unresolved")?;
            if witnesses {
                write!(f, ": {cause}")?;
            }
        }
        if let Some(cause) = &self.parameter {
            write!(f, "\n  depends on supplied callable or stream")?;
            if witnesses {
                write!(f, ": {cause}")?;
            }
        }
        Ok(())
    }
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
        self.describe(f, false)
    }
}

impl EffectSummary {
    /// Inspect implementation sites; public interfaces only expose the reasons.
    pub fn with_witnesses(&self) -> impl Serialize + fmt::Display + '_ {
        EffectWitnessView {
            summary: self,
            suspension: &self.suspension,
            latent_stream_suspension: &self.latent_stream_suspension,
        }
    }

    fn describe(&self, f: &mut fmt::Formatter<'_>, witnesses: bool) -> fmt::Result {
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
        self.suspension
            .describe(f, "Possible suspension", witnesses)?;
        if self.no_suspend {
            write!(f, "\nnoSuspend: verified")?;
        }
        if !self.latent_stream_suspension.is_empty() {
            self.latent_stream_suspension
                .describe(f, "Latent stream suspension", witnesses)?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
struct CauseSite {
    module: PathBuf,
    site: Fragment,
}

#[derive(Debug)]
struct Cause {
    site: Arc<CauseSite>,
    next: Option<Arc<Self>>,
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, site) in self.sites().enumerate() {
            if i != 0 {
                write!(f, " → ")?;
            }
            write!(
                f,
                "{} at {}",
                site.site.text,
                location(&site.module, &site.site)
            )?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Witness(Arc<Cause>);

impl fmt::Display for Witness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Serialize for Witness {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(None)?;
        for site in self.0.sites() {
            sequence.serialize_element(site.as_ref())?;
        }
        sequence.end()
    }
}

// All replaceable providers are conservatively treated as possibly suspending.
// A synchronous implementation used today cannot strengthen the source claim
// about a future binding. The task scheduler has its own suspension points.
fn host_suspension(op: HostOp) -> Option<&'static str> {
    match op {
        HostOp::Task(op) if op.group() => Some("task.schedule"),
        HostOp::Task(
            TaskOp::Scope | TaskOp::Join | TaskOp::Cancel | TaskOp::Yield | TaskOp::Serve,
        )
        | HostOp::Channel(
            ChannelOp::Send
            | ChannelOp::Receive
            | ChannelOp::CloseReceive
            | ChannelOp::JoinUntil
            | ChannelOp::ReceiveUntil
            | ChannelOp::DrainUntil,
        ) => Some("task.schedule"),
        HostOp::Time(TimeOp::Sleep | TimeOp::SleepUntil) => Some("time.timer"),
        _ => op.capability().map(super::Capability::name),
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
    fn sites(&self) -> impl Iterator<Item = &Arc<CauseSite>> {
        std::iter::successors(Some(self), |cause| cause.next.as_deref()).map(|cause| &cause.site)
    }

    fn followed_by(&self, tail: Arc<Self>) -> Arc<Self> {
        let sites = self.sites().collect::<Vec<_>>();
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
    suspension: BTreeMap<&'static str, Arc<Cause>>,
    suspension_unknown: Option<Arc<Cause>>,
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
        // A body that gives a function has no names for its arguments.
        let name = match &definition.parameters {
            Some(parameters) => &parameters[index].text,
            None => &(index + 1).to_string(),
        };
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
    /// Nothing is known about it. It can hold any function.
    #[default]
    Data,
    /// Data that holds these functions and streams and no others, in a record, a
    /// list or a case. Which part has which is not followed.
    Held(Vec<Value>),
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
    FileStream(Arc<Cause>),
    Alternatives(Vec<Value>),
}

#[derive(Debug)]
struct StreamEffects {
    upstream: Option<Value>,
    callback: Option<Value>,
    origin: Arc<Cause>,
}

impl Value {
    fn stream(upstream: Option<Self>, callback: Option<Self>, origin: Arc<Cause>) -> Self {
        Self::Stream(Arc::new(StreamEffects {
            upstream,
            callback,
            origin,
        }))
    }

    fn may_be_stream(&self) -> bool {
        matches!(
            self,
            Self::Stream(_) | Self::FileStream(_) | Self::Parameter(_) | Self::Returned { .. }
        ) || matches!(self, Self::Alternatives(values) if values.iter().all(Self::may_be_stream))
    }

    fn record_producer_call(self, call: &Arc<Cause>) -> Self {
        match self {
            Self::FileStream(origin) => Self::FileStream(call.followed_by(origin)),
            Self::Stream(producer) => Self::stream(
                producer.upstream.clone(),
                producer.callback.clone(),
                call.followed_by(producer.origin.clone()),
            ),
            Self::Alternatives(values) => Self::Alternatives(
                values
                    .into_iter()
                    .map(|value| value.record_producer_call(call))
                    .collect(),
            ),
            value => value,
        }
    }
}

/// More functions in one value are not told apart.
const MOST_HELD: usize = 32;

impl Value {
    /// Data without a function in it, such as a number.
    const PLAIN: Self = Self::Held(vec![]);

    /// The functions and streams in this value, or None if that is not known.
    fn inside(&self) -> Option<Vec<Self>> {
        match self {
            Self::Data => None,
            Self::Held(values) => Some(values.clone()),
            Self::Alternatives(values) => {
                let inside = values
                    .iter()
                    .map(Self::inside)
                    .collect::<Option<Vec<_>>>()?;
                Some(inside.concat())
            }
            // `true`, `None` and the like are values.
            Self::Primitive(name, _) if catalogue::find(name).any(|p| p.arity == 0) => Some(vec![]),
            function => Some(vec![function.clone()]),
        }
    }

    fn is_same_symbol(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Parameter(a), Self::Parameter(b)) => a == b,
            (Self::Returned { operation: a, .. }, Self::Returned { operation: b, .. }) => a == b,
            _ => false,
        }
    }

    /// Data made of these parts.
    fn holding<'a>(parts: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut held: Vec<Self> = vec![];
        for part in parts {
            let Some(inside) = part.inside() else {
                return Self::Data;
            };
            for value in inside {
                if !held.iter().any(|other| value.is_same_symbol(other)) {
                    held.push(value);
                }
            }
            if held.len() > MOST_HELD {
                return Self::Data;
            }
        }
        Self::Held(held)
    }

    /// A field, an item or another part of this value: it can be any function
    /// that the value holds.
    fn part(&self) -> Self {
        Self::holding([self])
    }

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
            Self::Held(values) => Self::holding(&substitute(values)),
            Self::FileStream(cause) => Self::FileStream(cause),
            Self::Stream(producer) => Self::stream(
                producer
                    .upstream
                    .clone()
                    .map(|value| value.specialize(args, results)),
                producer
                    .callback
                    .clone()
                    .map(|value| value.specialize(args, results)),
                producer.origin.clone(),
            ),
            Self::Alternatives(values) => Self::Alternatives(substitute(values)),
        }
    }
}

/// The types of the parameters, if the signature states them.
fn parameter_types(definition: &Definition) -> Vec<String> {
    let Some((input, _)) = definition.signature_parts() else {
        return vec![];
    };
    let types = crate::products::split(&input, '×').map(|ty| ty.trim().to_owned());
    let types: Vec<_> = types.collect();
    let count = definition.parameters.as_ref().map_or(0, Vec::len);
    if types.len() == count { types } else { vec![] }
}

/// Whether values of this type hold no function and no stream. `named` answers for
/// a name that the file binds, also if there is a built-in type with that name.
/// False when in doubt.
fn plain_type(text: &str, named: &mut impl FnMut(&str) -> Option<bool>) -> bool {
    // A built-in type has no function in it, and only these can have a stream.
    let built_in = |name: &str| {
        crate::composite::scalars::type_word(name)
            && !matches!(name, "Type" | "Stream" | "Task" | "Transition")
    };
    if text.trim().is_empty() || text.contains(['→', '>', '"']) {
        return false;
    }
    let mut rest = text;
    // The names after `Vec` or `Matrix` are lengths, as the `n` in `Vec Int n`.
    let mut lengths = false;
    while let Some(first) = rest.chars().next() {
        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
        if !word(first) {
            lengths &= first == ' ';
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        rest = after;
        let label = after.trim_start().starts_with(':');
        if label || lengths && first.is_lowercase() || first.is_ascii_digit() {
            continue;
        }
        let own = named(name);
        if !own.unwrap_or_else(|| built_in(name)) {
            return false;
        }
        lengths |= own.is_none() && matches!(name, "Vec" | "Matrix");
    }
    true
}

impl Project {
    /// The same for a type as this file writes it.
    fn plain_in(&self, file: &Resolved, text: &str, seen: &mut BTreeSet<Target>) -> bool {
        plain_type(text, &mut |name| {
            let part = |text: &str| Fragment {
                text: text.into(),
                line: 0,
                start: 0,
                end: 0,
            };
            let path: Vec<_> = name.split('.').map(part).collect();
            if !file.bindings.contains_key(&path[0].text) {
                return None;
            }
            let Ok(Some(reference)) = self.resolve_reference(file, &path) else {
                return Some(false);
            };
            let target = reference.target;
            let definition = self.declaration(file, &target);
            let owner = self.files.get(&target.module).unwrap_or(file);
            Some(definition.is_some_and(|definition| {
                // A type that contains itself holds what its other parts hold.
                definition.type_alias.is_some()
                    && (!seen.insert(target)
                        || definition
                            .type_parts()
                            .all(|part| self.plain_in(owner, &part.text, seen)))
            }))
        })
    }

    /// Whether the signature says that the result holds no function.
    fn plain_result(&self, file: &Resolved, definition: &Definition) -> bool {
        let parts = definition.signature_parts();
        parts.is_some_and(|(_, result)| self.plain_in(file, &result, &mut BTreeSet::new()))
    }
}

/// Whether the result of a built-in function is a number, a text, a truth value
/// or a list of these: its signature gives nothing of the types of its arguments.
fn gives_plain_data(name: &str) -> bool {
    let mut signatures = catalogue::find(name).map(|p| p.signature).peekable();
    signatures.peek().is_some()
        && signatures.flat_map(|text| text.split(';')).all(|one| {
            let result = one.rsplit('→').next().unwrap_or(one);
            let mut words = result.split(|c: char| !c.is_alphanumeric());
            !words.any(|word| word.len() == 1 && word.starts_with(|c: char| c.is_ascii_uppercase()))
        })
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
    lambda_cause: Option<Arc<Cause>>,
    /// Whether a function stands where the body needs a value, as in
    /// `sum ÷ length`.
    needs_input: bool,
    /// The first use of a value as a function, or the reverse.
    problem: Option<String>,
}

impl Analysis<'_> {
    /// How many arguments a function still needs, or None for data.
    fn awaits(&self, value: &Value) -> Option<usize> {
        match value {
            Value::Definition(target, given) => {
                let summary = self.summary(target);
                match summary.arity {
                    Some(0) if self.project.constructor(self.file, target).is_some() => None,
                    arity => arity.map(|arity| arity.saturating_sub(given.len())),
                }
            }
            Value::Primitive(name, given) => {
                let arity = catalogue::find(name).map(|p| p.arity).min()?;
                arity.checked_sub(given.len()).filter(|&left| left > 0)
            }
            Value::Lambda(source, id, _, given) => {
                let parameters = source.nodes[*id].children[0];
                let count = match source.nodes[parameters].kind {
                    NodeKind::Name | NodeKind::Wildcard => 1,
                    _ => {
                        let parts = source.nodes[parameters].children.iter();
                        parts
                            .filter(|&&c| source.nodes[c].kind != NodeKind::Token)
                            .count()
                    }
                };
                Some(count.saturating_sub(given.len()))
            }
            Value::Alternatives(values) => values.iter().find_map(|value| self.awaits(value)),
            _ => None,
        }
    }

    /// A value where the source needs data.
    fn data(&mut self, value: &Value, id: NodeId) {
        if matches!(value, Value::Lambda(..)) || !self.active_lambdas.is_empty() {
            return;
        }
        match self.awaits(value) {
            Some(1) => self.needs_input = true,
            Some(0) => {
                let at = self.fragment(id);
                self.refuse(&at, |at, name| {
                    format!("{at}: {}", crate::parser::uncalled(name))
                });
            }
            _ => {}
        }
    }

    fn refuse(&mut self, at: &Fragment, message: impl Fn(&str, &str) -> String) {
        if self.problem.is_none() {
            let place = location(&self.syntax.module, at);
            self.problem = Some(message(&place, &at.text));
        }
    }

    /// Refuse a call of a value, such as `limit(xs)` or `x → limit`.
    fn called(&mut self, id: NodeId) {
        let at = self.fragment(id);
        let start = self.syntax.nodes[id].span.start;
        if let Some((target, site)) = self.syntax.sites.get(&start)
            && site.end == at.end
            && self.summary(target).constant
        {
            self.refuse(&at, super::constants::called_value);
        }
    }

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
        let cause = Arc::new(Cause {
            site: Arc::new(CauseSite {
                module: self.syntax.module.clone(),
                site: at.clone(),
            }),
            next,
        });
        match &self.lambda_cause {
            Some(prefix) => prefix.followed_by(cause),
            None => cause,
        }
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
        let suspension = summary.behavior.suspension.clone();
        let suspension_unknown = summary.behavior.suspension_unknown.clone();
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
        for (reason, cause) in suspension {
            if !self.behavior.suspension.contains_key(reason) {
                let cause = self.cause(at, witness(cause));
                self.behavior.suspension.insert(reason, cause);
            }
        }
        if self.behavior.suspension_unknown.is_none() {
            self.behavior.suspension_unknown =
                suspension_unknown.map(|cause| self.cause(at, witness(cause)));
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
        let result = result.specialize(args, &results);
        if result.may_be_stream() {
            result.record_producer_call(&self.cause(at, through))
        } else {
            result
        }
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
            _ if values
                .iter()
                .all(|value| matches!(value, Value::Data | Value::Held(_))) =>
            {
                Value::holding(&values)
            }
            _ => Value::Alternatives(values),
        }
    }

    fn pull(&mut self, producer: Value, at: &Fragment, through: Option<Arc<Cause>>) {
        let with_origin = |origin: &Arc<Cause>| {
            Some(match &through {
                Some(prefix) => prefix.followed_by(origin.clone()),
                None => origin.clone(),
            })
        };
        match producer {
            Value::FileStream(origin) => {
                let cause = self.cause(at, with_origin(&origin));
                self.behavior
                    .suspension
                    .entry(super::Capability::ReadFile.name())
                    .or_insert_with(|| cause.clone());
                self.behavior.effects.entry("fs.read").or_insert(cause);
            }
            Value::Stream(producer) => {
                let through = with_origin(&producer.origin);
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
            Value::Held(values) if values.iter().any(Value::may_be_stream) => {
                for value in values.into_iter().filter(Value::may_be_stream) {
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
                let call = roles::built_in(&name);
                let subject = call.and_then(|call| call.argument(&captured, Role::Subject));
                let function = call.and_then(|call| call.function(&captured));
                match (name.as_str(), function, subject) {
                    ("streamFrom", ..) if captured.len() == 1 => {
                        return Value::stream(None, None, self.cause(at, through));
                    }
                    ("unfoldStream" | "mapStream", Some(callback), upstream) => {
                        return Value::stream(
                            upstream.cloned(),
                            Some(callback.clone()),
                            self.cause(at, through),
                        );
                    }
                    ("takeUpTo" | "unicodeWordFrequencies", _, Some(producer)) => {
                        self.pull(producer.clone(), at, through.clone())
                    }
                    _ => {}
                }
                let list = call.is_some_and(|call| call.takes_list_for_function());
                let functions: Vec<_> = call.map_or(vec![], |call| call.functions().collect());
                let mut parts = captured.clone();
                for (place, _) in functions.iter().rev() {
                    if *place < parts.len() {
                        parts.remove(*place);
                    }
                }
                // The function gets the items, and its result can be in the result.
                let item = Value::holding(&parts);
                for (place, takes) in functions {
                    match captured.get(place) {
                        None => {}
                        Some(function) => {
                            let args = vec![item.clone(); takes];
                            let result = self.apply(function.clone(), args, at, through.clone());
                            if !list {
                                if matches!(name.as_str(), "map" | "parMap" | "mapRows") {
                                    parts.clear();
                                }
                                parts.push(result);
                            }
                        }
                    }
                }
                if gives_plain_data(&name) {
                    Value::PLAIN
                } else {
                    Value::holding(&parts)
                }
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
                let invocation = self.cause(at, through.clone());
                let previous = std::mem::replace(&mut self.syntax, source.clone());
                let children = &source.nodes[id].children;
                let parameters = if matches!(
                    source.nodes[children[0]].kind,
                    NodeKind::Name | NodeKind::Wildcard
                ) {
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
                    if source.nodes[p].kind == NodeKind::Tuple {
                        let value = value.part();
                        let mut parts = vec![p];
                        while let Some(part) = parts.pop() {
                            let node = &source.nodes[part];
                            parts.extend(&node.children);
                            if node.kind == NodeKind::Name {
                                locals.insert(source.text(part).into(), value.clone());
                            }
                        }
                    } else {
                        locals.insert(source.text(p).into(), value);
                    }
                }
                let previous_cause = self.lambda_cause.replace(invocation);
                let result = self.expression(children[2], &mut locals, None);
                self.lambda_cause = previous_cause;
                self.active_lambdas.remove(&key);
                self.syntax = previous;
                result
            }
            // Surely no function: a list of keys or truth values in place of one.
            Value::Held(values) if values.is_empty() => Value::PLAIN,
            Value::Held(values) => {
                let results = values
                    .into_iter()
                    .map(|value| self.apply(value, args.clone(), at, through.clone()))
                    .collect();
                Self::join(results)
            }
            Value::Alternatives(values) => {
                let results = values
                    .into_iter()
                    .map(|value| self.apply(value, args.clone(), at, through.clone()))
                    .collect();
                Self::join(results)
            }
            // Something is called that is no function, as far as this knows.
            Value::Data | Value::Stream(_) | Value::FileStream(_) => {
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
                    let summary = self.summary(target);
                    if summary.arity.is_none() {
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
                    let base = self.expression(children[0], locals, None);
                    self.data(&base, children[0]);
                    base.part()
                };
                if let Some(input) = piped {
                    self.apply(value, vec![input], &at, None)
                } else {
                    value
                }
            }
            Call | Apply => {
                self.called(children[0]);
                let value = self.expression(children[0], locals, None);
                let arguments = if node.kind == Call {
                    self.expressions(children[1]).collect::<Vec<_>>()
                } else {
                    children[1..].to_vec()
                };
                let mut args = arguments
                    .into_iter()
                    .map(|arg| self.expression(arg, locals, None))
                    .collect::<Vec<_>>();
                if let Some(piped) = piped {
                    let name = match &value {
                        Value::Primitive(name, given) if given.is_empty() => Some(name.as_str()),
                        _ => None,
                    };
                    args = roles::with_flowing(name, args, piped);
                }
                self.apply(value, args, &self.fragment(children[0]), None)
            }
            Pipeline => {
                let left = self.expression(children[0], locals, None);
                if self.awaits(&left) == Some(1) {
                    self.data(&left, children[0]);
                }
                self.called(children[2]);
                self.expression(children[2], locals, Some(left))
            }
            If => {
                let condition = self.expression(children[1], locals, None);
                self.data(&condition, children[1]);
                let yes = self.expression(children[3], locals, piped.clone());
                let no = self.expression(children[5], locals, piped);
                Self::join(vec![yes, no])
            }
            For => {
                let items = self.expression(children[3], locals, None);
                self.data(&items, children[3]);
                let mut body_locals = locals.clone();
                body_locals.insert(syntax.text(children[1]).into(), items.part());
                self.expression(children[4], &mut body_locals, None);
                Value::PLAIN
            }
            Match => {
                let subject = self.expression(children[1], locals, None);
                self.data(&subject, children[1]);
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
                            scope.insert(name.into(), subject.part());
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
                if syntax.nodes[children[0]].kind == Name {
                    locals.insert(syntax.text(children[0]).into(), value);
                } else {
                    let value = value.part();
                    let mut parts = vec![children[0]];
                    while let Some(part) = parts.pop() {
                        parts.extend(&syntax.nodes[part].children);
                        if syntax.nodes[part].kind == Name {
                            locals.insert(syntax.text(part).into(), value.clone());
                        }
                    }
                }
                Value::PLAIN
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
                    let value = self.expression(base, locals, None);
                    self.data(&value, base);
                    self.expression(children[1], locals, None);
                    value.part()
                }
            }
            Error => {
                self.conservative(node.span.clone(), locals);
                Value::Data
            }
            Suite => {
                let mut result = Value::PLAIN;
                for &child in children {
                    result = self.expression(child, locals, None);
                }
                result
            }
            _ => {
                if node.kind == Negate {
                    self.primitive("negate", &at, None);
                }
                let whole = matches!(node.kind, Tuple | List | Record | Field | RecordUpdate);
                let mut parts = vec![];
                for (i, &child) in children.iter().enumerate() {
                    if let Some((target, site)) = syntax.sites.get(&syntax.nodes[child].span.start)
                        && syntax.nodes[child].kind == Token
                    {
                        // A range or `..xs` calls the standard library.
                        self.include(target, &[], site, None);
                    } else if syntax.nodes[child].kind == Token {
                        self.primitive(syntax.text(child), &self.fragment(child), None);
                    } else {
                        let value = self.expression(child, locals, None);
                        // The first part of a field is its label.
                        let label = node.kind == Field && i == 0;
                        // A tuple can hold a function, so leave `(now, 1)`.
                        let held = whole && self.awaits(&value) == Some(0);
                        if !label && !held {
                            self.data(&value, child);
                        }
                        if !label {
                            parts.push(value);
                        }
                    }
                }
                match node.kind {
                    Tuple | List | Spread | Record | Field | RecordUpdate | Propagate => {
                        Value::holding(&parts)
                    }
                    // Calculations take data only. The compiler refuses a function
                    // here, so this only makes sure that it is not lost before.
                    Number | Text | Rune | Square | Negate | Multiply | Add | Range
                    | IndexedSum | Compare | And | Or => {
                        if parts.iter().any(|part| self.awaits(part) > Some(0)) {
                            Value::holding(&parts)
                        } else {
                            Value::PLAIN
                        }
                    }
                    _ => Value::Data,
                }
            }
        }
    }

    /// Include all resolved dependencies of recovered syntax; never silently
    /// drop effects because a region could not be parsed.
    fn conservative(&mut self, span: std::ops::Range<usize>, locals: &BTreeMap<String, Value>) {
        let syntax = self.syntax.clone();
        if self.behavior.suspension_unknown.is_none() {
            let line = syntax.starts.partition_point(|p| *p <= span.start) - 1;
            let at = Fragment {
                line,
                start: span.start - syntax.starts[line],
                end: span.start - syntax.starts[line],
                text: "unparsed expression".into(),
            };
            self.behavior.suspension_unknown = Some(self.cause(&at, None));
        }
        for (_, (target, site)) in syntax.sites.range(span.clone()) {
            self.include(target, &[], site, None);
        }
        let text = &syntax.text[span.clone()];
        let tokens = source::inline_interpolations(text, source::scan(text).tokens);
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
        tree: syntax_tree::Tree<'_>,
        order: Vec<&str>,
    ) -> Result<BTreeMap<String, EffectSummary>, String> {
        let source = tree.source;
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
        // Members of a recursive group read each other's summaries. Start with
        // none of the failures and repeat until no summary grows.
        let mut summaries: BTreeMap<String, EffectSummary> = file
            .recursive
            .iter()
            .flatten()
            .map(|name| {
                let definition = definitions[name.as_str()];
                let mut summary = EffectSummary {
                    arity: definition.parameters.as_ref().map(Vec::len),
                    result: if self.plain_result(file, definition) {
                        Value::PLAIN
                    } else {
                        Value::Data
                    },
                    ..Default::default()
                };
                summary
                    .behavior
                    .failures
                    .insert(crate::FailureClass::ResourceLimit.as_str());
                (name.clone(), summary)
            })
            .collect();
        let mut failures = 0;
        let mut again = true;
        while std::mem::take(&mut again) {
            for &name in &order {
                let definition = definitions[name];
                let mut analysis = Analysis {
                    file,
                    project: self,
                    local: &summaries,
                    syntax: syntax.clone(),
                    behavior: Behavior::default(),
                    active_lambdas: BTreeSet::new(),
                    specialization_depth: 0,
                    lambda_cause: None,
                    needs_input: false,
                    problem: None,
                };
                if let Some(op) = stdlib::host_op(&file.module.file, name) {
                    analysis.primitive(op.catalogue_name(), &definition.name, None);
                    for effect in op.effects() {
                        let cause = analysis.cause(&definition.name, None);
                        analysis.behavior.effects.insert(effect, cause);
                    }
                    if let Some(reason) = host_suspension(op) {
                        let cause = analysis.cause(&definition.name, None);
                        analysis.behavior.suspension.insert(reason, cause);
                    }
                    if let HostOp::Task(task) = op {
                        for callback in task.callbacks() {
                            let cause = analysis.cause(&definition.name, None);
                            analysis.defer(Deferred::Invoke {
                                callee: Value::Parameter(callback),
                                args: vec![Value::Data],
                                cause,
                            });
                        }
                    }
                    let callback = match op {
                        super::HostOp::WithFile => {
                            let call = roles::library("fs", "withFile");
                            call.and_then(|call| call.functions().next())
                                .map(|(at, _)| at)
                        }
                        _ => None,
                    };
                    if let Some(callback) = callback {
                        let cause = analysis.cause(&definition.name, None);
                        analysis.defer(Deferred::Invoke {
                            callee: Value::Parameter(callback),
                            args: vec![Value::Data],
                            cause,
                        });
                    }
                } else if definition.is_hole() {
                    analysis.behavior.suspension_unknown =
                        Some(analysis.cause(&definition.body[0], None));
                }
                let target = Target {
                    module: file.module.file.clone(),
                    definition: Some(name.into()),
                };
                let fields = self
                    .constructor(file, &target)
                    .map(|(_, case)| case.payload.len());
                let plain: Vec<_> = parameter_types(definition)
                    .iter()
                    .map(|ty| self.plain_in(file, ty, &mut BTreeSet::new()))
                    .collect();
                let plain = &plain;
                let mut locals = definition
                    .parameters
                    .iter()
                    .flatten()
                    .enumerate()
                    .flat_map(|(index, p)| {
                        p.pattern_names().into_iter().map(move |name| {
                            let value = match plain.get(index) {
                                Some(true) => Value::PLAIN,
                                // The parts of a tuple.
                                _ if p.text.starts_with('(') => Value::Parameter(index).part(),
                                _ => Value::Parameter(index),
                            };
                            (name.text, value)
                        })
                    })
                    .collect();
                let mut result = if matches!(
                    stdlib::host_op(&file.module.file, name),
                    Some(super::HostOp::StreamFile)
                ) {
                    Value::FileStream(analysis.cause(&definition.name, None))
                } else if let Some(fields) = fields {
                    Value::Held((0..fields).map(Value::Parameter).collect())
                } else if let Some(&suite) = suites.get(name) {
                    analysis.expression(suite, &mut locals, None)
                } else {
                    if let (Some(first), Some(last)) =
                        (definition.body.first(), definition.body.last())
                    {
                        analysis.conservative(
                            starts[first.line] + first.start..starts[last.line] + last.end,
                            &locals,
                        );
                    }
                    Value::Data
                };
                let needs_input = analysis.needs_input;
                let awaits = analysis.awaits(&result);
                let bare = definition.parameters.is_none()
                    && !definition.is_type_declaration()
                    && definition.constructor_of.is_none()
                    && !definition.is_hole();
                let gives = match awaits {
                    Some(count) if bare && !needs_input => count,
                    _ => 0,
                };
                if gives > 0 {
                    // The parser calls that function with the arguments.
                    let arguments = (0..gives).map(Value::Parameter).collect();
                    result = analysis.apply(result, arguments, &definition.name, None);
                }
                if self.plain_result(file, definition) {
                    result = Value::PLAIN;
                }
                let problem = analysis.problem.take();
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
                let suspension = SuspensionSummary::from_behavior(&behavior, 0);
                let latent_stream_suspension =
                    SuspensionSummary::from_behavior(&latent, latent_start);
                if let Some(constraint) = &definition.no_suspend {
                    let at = location(&file.module.file, constraint);
                    if let Some((reason, cause)) = suspension.witnesses.first_key_value() {
                        return Err(format!(
                            "{at}: noSuspend for '{name}' rejects possible suspension ({reason}): {cause}"
                        ));
                    }
                    if let Some(cause) = suspension
                        .unresolved
                        .as_ref()
                        .or(suspension.parameter.as_ref())
                    {
                        return Err(format!(
                            "{at}: cannot verify noSuspend for '{name}' with unresolved suspension: {cause}"
                        ));
                    }
                }
                let latent_stream_parameters = effect_parameters(
                    &latent.deferred[latent_start..],
                    latent.unknown.is_some(),
                    definition,
                );
                let effect_parameters =
                    effect_parameters(&behavior.deferred, behavior.unknown.is_some(), definition);
                let typed = definition.value_type().is_some();
                if bare && needs_input {
                    let at = location(&file.module.file, &definition.name);
                    let text = &analysis.syntax.text;
                    let now = super::renames::inputs::suggestion(text, name);
                    let now = now.unwrap_or_else(|| format!("{name}(xs) ← …"));
                    return Err(format!(
                        "{at}: '{name}' combines functions without a name for their input; write {now}"
                    ));
                }
                let function = awaits.is_some_and(|count| count > 0)
                    || !definition.signature.is_empty() && !typed;
                let constant = bare && !function;
                if bare {
                    let at = location(&file.module.file, &definition.name);
                    if constant && awaits == Some(0) {
                        let last = definition.body.last().unwrap();
                        let at = location(&file.module.file, last);
                        return Err(format!("{at}: {}", crate::parser::uncalled(&last.text)));
                    }
                    if typed && function {
                        return Err(format!(
                            "{at}: the type of '{name}' has no '→', so it names a value, but its body is a function"
                        ));
                    }
                    let effect = behavior.effects.first_key_value();
                    let effect = effect.or_else(|| latent.effects.first_key_value());
                    if constant && let Some((effect, cause)) = effect {
                        return Err(format!(
                            "{at}: '{name}' is a value, so it cannot have the effect '{effect}'; write '{name}() ← …' to make it a function: {cause}"
                        ));
                    }
                    let unknown = behavior.unknown.as_ref().or(latent.unknown.as_ref());
                    if constant && let Some(cause) = unknown {
                        return Err(format!(
                            "{at}: '{name}' is a value, so it cannot have effects, and Tessera cannot tell that it has none; write '{name}() ← …' to make it a function: {cause}"
                        ));
                    }
                }
                if let Some(problem) = problem {
                    return Err(problem);
                }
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
                        no_suspend: definition.no_suspend.is_some(),
                        suspension,
                        latent_stream_suspension,
                        behavior,
                        result,
                        constant,
                        gives,
                        arity: fields
                            .or_else(|| definition.parameters.as_ref().map(Vec::len))
                            .or_else(|| (gives > 0).then_some(gives))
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
            let recursive = file.recursive.iter().flatten();
            let found = recursive.map(|name| summaries[name].checked_failures.len());
            let found = found.sum();
            if found != failures {
                failures = found;
                again = true;
            }
        }
        for name in file.recursive.iter().flatten() {
            let summary = &summaries[name];
            let at = location(&file.module.file, &definitions[name.as_str()].name);
            if let Some((effect, cause)) = summary.behavior.effects.first_key_value() {
                return Err(format!(
                    "{at}: '{name}' calls itself, so it cannot have effects; it has '{effect}': {cause}"
                ));
            }
            if summary.behavior.unknown.is_some()
                || !summary.behavior.deferred.is_empty()
                || !summary.suspension.is_empty()
            {
                return Err(format!(
                    "{at}: '{name}' calls itself, so it cannot have effects; Tessera cannot tell that it has none"
                ));
            }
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
                    || def.parameter_names().any(|p| p.text == base)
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
                let called = word(end) == Some("(");
                let path = (i..end)
                    .step_by(2)
                    .map(|j| Fragment {
                        text: word(j).unwrap().into(),
                        line: clause.line,
                        start: clause.start + tokens[j].span.start,
                        end: clause.start + tokens[j].span.end,
                    })
                    .collect::<Vec<_>>();
                let Some(reference) = self.value_reference(file, &path)? else {
                    continue;
                };
                // `limit` can be a value such as `limit ← 100`.
                let own = file.module.definitions.iter().filter(|d| {
                    reference.target.module == file.module.file
                        && Some(&d.name.text) == reference.target.definition.as_ref()
                });
                let value = own
                    .chain(self.definition(&reference.target))
                    .next()
                    .is_some_and(|d| d.parameters.is_none() && !d.is_type_declaration());
                if called || value {
                    calls.push(reference);
                }
            }
        }
        Ok(calls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (bn-26ll6)
    #[test]
    fn a_plain_type_has_no_function_and_no_stream() {
        // The file binds `Row`, which is plain, and `Test`, a function. It also
        // binds `Set`, a function too, and `Vec`, which has no lengths then.
        let plain = |text: &str| {
            plain_type(text, &mut |name| match name {
                "Row" | "csv.Row" | "Vec" => Some(true),
                "Test" | "Set" => Some(false),
                _ => None,
            })
        };
        for text in [
            "Int",
            "Int[1..65535]",
            "Seq (String, Seq F64)",
            "Map String (Option Bytes)",
            "Result (Seq NativeString) IOError",
            "Matrix F64 rows cols",
            "⟨at: Int ∥ vec: Matrix F32 n m⟩",
            "Seq Row",
            "Option csv.Row",
        ] {
            assert!(plain(text), "{text}");
        }
        for text in [
            "",
            "Int → Int",
            "Int -> Int",
            "Seq (Int → Bool)",
            "a",
            "Seq a",
            "(Matrix F64 n m, a)",
            "Matrix F64 n m ∥ a",
            "Seq (Type item)",
            "Stream Int",
            "Option (Task Int)",
            "Test",
            "Seq Test",
            "Set",
            "Vec a",
            "Unheard",
            "io.Row",
        ] {
            assert!(!plain(text), "{text}");
        }
    }

    #[test]
    fn a_part_that_is_not_known_makes_the_whole_unknown() {
        let function = |n: usize| Value::Primitive("sort".into(), vec![Value::Parameter(n)]);
        let unknown = |value: &Value| value.inside().is_none();
        assert!(!unknown(&Value::holding(&[Value::PLAIN, function(1)])));
        assert!(unknown(&Value::holding(&[Value::PLAIN, Value::Data])));
        assert!(unknown(&Value::holding(&[Value::Alternatives(vec![
            function(1),
            Value::Data
        ])])));
        let many: Vec<_> = (0..=MOST_HELD).map(function).collect();
        assert!(!unknown(&Value::holding(&many[1..])));
        assert!(unknown(&Value::holding(&many)));
        // A parameter counts once, however often it is there.
        let same = vec![Value::Parameter(0); 2 * MOST_HELD];
        assert_eq!(Value::holding(&same).inside().unwrap().len(), 1);
    }
}
