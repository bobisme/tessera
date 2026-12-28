use super::composite::scalars::local_types::Stated;
use super::composite::scalars::polymorphism::{self, Declaration, Member, Restriction};
use super::composite::scalars::symbolic::{Annotation, Boundary, Function};
use super::composite::scalars::{
    Block, Interpolation, Repeat, Repetition, ScalarOp, StreamOp, StreamRegion, Sum, TextOp, Unary,
    patterns, regions::Region,
};
use super::composite::{arrays::ArrayOp, stages::Stage};
use super::{Binary, Graph, Op, SourceSpan};
use crate::composite::evaluator::Refusal;
use crate::language::Language;
use crate::modules::local_types::Role;
use crate::modules::variants::LinkedTypes;
use crate::modules::{HostOp, TaskOp};
#[cfg(test)]
use crate::parse;
use crate::products::Layout;
use crate::source::{self, Kind, identifier};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(crate) mod called;
mod matching;
mod partial;
mod resources;
mod stated;
mod testing;
pub(crate) use called::Called;
use partial::{Callback, Leading};
use stated::{StatedFunction, Typed};
pub(crate) use testing::{TestHelper, lower_test};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Operand {
    Slot(usize),
    Product(usize),
    Function(usize),
    TakeCount(usize),
    ReadOnly,
    FileLoan(usize),
}

impl Operand {
    fn slot(self, line: usize) -> Result<usize, String> {
        match self {
            Self::Slot(slot) => Ok(slot),
            Self::Product(_) => Err(format!("line {line}: operation does not accept a product")),
            Self::Function(index) => Err(format!("line {line}: {GOT_FUNCTION}{index}")),
            Self::TakeCount(_) => unreachable!("take count is consumed by its primitive"),
            Self::ReadOnly => Err(format!("line {line}: ReadOnly is a withFile mode")),
            Self::FileLoan(_) => Err(resources::borrow_escape(line)),
        }
    }
}

/// [`Operand::slot`] cannot name the function, so it gives its index after this
/// text, and [`Parser::name_function`] writes the message.
const GOT_FUNCTION: &str = "expected data, got function #";

/// Why a function without parameters cannot stand where data is needed.
pub(crate) fn uncalled(name: &str) -> String {
    format!("'{name}' is a function; write '{name}()' to call it")
}

/// The linker gives `inc ← add(1)` the parameter list `(incArg1)`, since only
/// it knows how many arguments the function in the body still needs. This is
/// the name without the name of the definition.
pub(crate) fn given_parameter(index: usize) -> String {
    format!("Arg{}", index + 1)
}

struct Definition<'a> {
    body: usize,
    parameters: Option<Vec<Parameter<'a>>>,
    /// Whether the body gives a function that takes the arguments.
    gives: bool,
    contracts: std::ops::Range<usize>,
}

/// The first token of a parameter and its index. One that starts with `(`
/// takes a tuple apart.
type Parameter<'a> = (&'a str, usize);

type Actual = (Operand, SourceSpan);

#[derive(Clone, Copy)]
enum Callee<'a> {
    Named(&'a str),
    Lambda(usize),
    /// A function passed to a parameter that declares its type.
    Declared(usize),
}

/// `function` indexes `Parser::functions`.
struct Declared {
    function: usize,
    ty: std::sync::Arc<Function>,
    /// The call that was given the function. They share type variables.
    call: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Expansion<'a> {
    Named(&'a str),
    Lambda { code: usize, owner: &'a str },
}

impl<'a> Expansion<'a> {
    fn owner(self) -> &'a str {
        match self {
            Self::Named(name) | Self::Lambda { owner: name, .. } => name,
        }
    }
}

/// Whether a program is refused only because it has too many calls or steps.
pub(crate) fn too_deep(message: &str) -> bool {
    message.contains(" specialization exceeds ")
}

const MAX_EXPANSIONS: usize = 4096;
const MAX_EXPANSION_DEPTH: usize = 64;
const MAX_EXPANDED_NODES: usize = 65_536;
/// How deep expressions can be inside each other, with the functions that they
/// expand. A level needs up to 20 KB of stack in a debug build.
const MAX_NESTING: usize = if cfg!(target_family = "wasm") {
    200
} else {
    1000
};

#[derive(PartialEq, Eq, Hash)]
enum StaticCode<'a> {
    Callable {
        code: Expansion<'a>,
        bound: usize,
        actuals: Vec<(usize, usize)>,
        captures: Vec<(usize, usize)>,
    },
    Product(Vec<(usize, usize)>),
    Take(usize),
}

struct ExpansionFrame<'a> {
    code: Expansion<'a>,
    specialization: Option<usize>,
    site: SourceSpan,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CodeOrigin {
    pub declaration: (usize, usize),
    pub specialization: usize,
}

pub(crate) struct ArrayExpansion {
    pub code: CodeOrigin,
    pub site: SourceSpan,
    pub body: std::ops::Range<usize>,
}

#[derive(Clone)]
struct Application<'a> {
    callee: Callee<'a>,
    actuals: Vec<Actual>,
    site: SourceSpan,
    static_code: usize,
    restriction: Option<Restriction>,
    borrows_file: bool,
    /// Calls being expanded where this value was written.
    calls: Vec<usize>,
}

struct LambdaCode<'a> {
    /// The first token of each parameter, its place and its token index. A
    /// parameter that starts with `(` is a tuple pattern.
    parameters: Vec<(&'a str, SourceSpan, usize)>,
    /// Every name the parameters declare.
    bound: Vec<&'a str>,
    free: Vec<&'a str>,
    body: std::ops::Range<usize>,
    /// Whether the body is a block of lines below the arrow.
    suite: bool,
}

#[derive(Clone)]
struct Lambda<'a> {
    code: usize,
    owner: &'a str,
    names: HashMap<&'a str, Operand>,
    options: HashMap<&'a str, Option<usize>>,
    captured_code: Vec<(usize, usize)>,
    borrows_file: bool,
    /// The types stated for its arguments and for its result.
    stated: Vec<StatedFunction>,
}

#[derive(Clone)]
enum Product<'a, T> {
    Record(Vec<(&'a str, T)>),
    Tuple(Vec<T>),
}

enum Pattern<'a> {
    Bind(&'a str),
    Product(Product<'a, Self>),
}

struct Parser<'a> {
    tokens: Vec<(&'a str, usize)>,
    token_columns: Vec<std::ops::Range<usize>>,
    pos: usize,
    limit: usize,
    control_suite_depth: usize,
    nesting: usize,
    /// Whether the arms of the current `if` can be blocks.
    if_blocks: bool,
    names: HashMap<&'a str, Operand>,
    graph: Graph,
    defs: HashMap<&'a str, Definition<'a>>,
    functions: Vec<Application<'a>>,
    lambda_code: HashMap<usize, LambdaCode<'a>>,
    /// The first problem of the syntax tree that `lambda_code` comes from.
    syntax_problem: Option<String>,
    lambdas: Vec<Lambda<'a>>,
    declared: Vec<Declared>,
    argument_depth: usize,
    active: Vec<ExpansionFrame<'a>>,
    static_codes: HashMap<StaticCode<'a>, usize>,
    product_codes: HashMap<usize, usize>,
    expansions: usize,
    /// How often each helper was expanded, for the choice of those to call.
    copies: BTreeMap<&'a str, called::Copies>,
    /// Steps so far that a called function cannot have.
    uncallable: usize,
    /// Helpers that are compiled once and called.
    called: Option<&'a Called>,
    /// Where each of them is called first: its line and the calls around it.
    first_calls: BTreeMap<String, Vec<usize>>,
    /// The function to lower, if it is not the entry of the source.
    function: Option<&'a str>,
    calls: HashMap<(usize, &'a str, Operand), (Operand, Option<usize>)>,
    scope: usize,
    scope_parents: Vec<usize>,
    sites: Vec<Call<'a>>,
    /// What the entry takes, if its definition names no parameter.
    unnamed: Option<Operand>,
    composite: bool,
    products: Vec<Product<'a, Operand>>,
    layout_budget: usize,
    options: HashMap<&'a str, Option<usize>>,
    arrays: Option<usize>,
    array_int: bool,
    array_ops: Vec<ArrayOp>,
    reshape_owners: HashMap<usize, &'a str>,
    vector_uses: Vec<VectorUse>,
    array_signatures: BTreeMap<&'a str, (usize, &'a SourceSpan)>,
    array_events: Vec<(usize, ArrayCallEvent<'a>)>,
    array_parameters: HashMap<&'a str, Vec<&'a str>>,
    array_expansions: Vec<ArrayExpansion>,
    array_failure: Option<crate::ExecutionFailure>,
    /// Set with an error about a construct that only the scalar evaluator has.
    /// The first error ends a parse, so this describes the one returned.
    lacks_construct: std::cell::Cell<bool>,
    /// The same for a construct that no program for the others can have.
    lacks_conditions: std::cell::Cell<bool>,
    scalars: Option<usize>,
    scalar_result: Option<&'a str>,
    scalar_ops: Vec<ScalarOp>,
    track_scalar_effects: bool,
    scalar_effects: usize,
    /// The first step of each call of a function with a typed signature.
    helper_starts: Vec<usize>,
    scalar_calls: Vec<polymorphism::Call>,
    scalar_closures: BTreeMap<usize, ScalarClosure>,
    scalar_propagates: bool,
    scalar_scoped: bool,
    scalar_bindings: Vec<ScalarBinding>,
    dropped: Vec<Dropped>,
    /// Where the last checked call, `if`, `match` or block ended, its value,
    /// and the parts of it that must be Unit if the value is dropped.
    droppable: Option<(usize, usize, Vec<Dropped>)>,
    durable_names: BTreeMap<usize, String>,
    /// The parts a pattern names, at the step that reads the first of them.
    destructured: BTreeMap<usize, Vec<String>>,
    durable_products: HashSet<usize>,
    ordered_scalar: bool,
    hosts: Option<&'a BTreeMap<String, HostOp>>,
    linked_types: Option<&'a LinkedTypes>,
    test: Option<testing::Lowering<'a>>,
    integration_calls_left: Option<usize>,
    bench: bool,
    measured: Option<usize>,
    stated: Vec<Stated>,
    typed: Typed,
}

/// Where the steps of an expanded call begin and end.
pub(crate) struct Call<'a> {
    pub name: &'a str,
    /// Token where the body of the function or lambda begins.
    pub code: usize,
    pub site: SourceSpan,
    /// How many expanded calls the body is in, with this one.
    pub depth: usize,
    /// Slots of the arguments and the result. A lambda has none.
    pub layouts: Option<(Layout<usize>, Layout<usize>)>,
    /// First step, which can be a check of an argument.
    pub start: usize,
    /// First step of the body, after the checks of the arguments.
    pub body: usize,
    /// After the last step. The check of the result belongs to the body.
    pub end: usize,
}

pub(crate) struct ModuleCall {
    pub name: String,
    pub input: Layout<usize>,
    pub output: Layout<usize>,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

pub(crate) struct ScalarBinding {
    pub slot: usize,
    pub line: usize,
    pub name: String,
}

/// A value that a statement drops, which must be Unit.
#[derive(Clone, Copy)]
pub(crate) struct Dropped {
    pub slot: usize,
    pub line: usize,
}

pub(crate) fn unused_value(line: usize) -> String {
    format!(
        "line {line}: the value of this line is not used; bind it with '←', or end a call that returns a Result with '?'"
    )
}

pub(crate) struct ScalarLowering {
    pub graph: Graph,
    pub ops: Vec<ScalarOp>,
    pub bindings: Vec<ScalarBinding>,
    pub dropped: Vec<Dropped>,
    pub durable_names: BTreeMap<usize, String>,
    pub destructured: BTreeMap<usize, Vec<String>>,
    pub calls: Vec<polymorphism::Call>,
    pub helper_starts: Vec<usize>,
    pub closures: BTreeMap<usize, ScalarClosure>,
    pub regions: Vec<Region>,
    /// First operation of a benchmark's last line.
    pub measured: Option<usize>,
    pub vector_uses: Vec<VectorUse>,
    /// See [`Parser::first_calls`].
    pub first_calls: BTreeMap<String, Vec<usize>>,
    /// The types that bodies state.
    pub stated: Vec<Stated>,
    /// The lambdas with types that nothing calls.
    pub uncalled: BTreeSet<usize>,
    /// The type of each step that stands for an argument of a `probed` lambda.
    pub given: BTreeMap<usize, String>,
}

/// What the entry's lines may contain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryBody {
    Program,
    Test,
    Bench,
}

/// A statically resolved lambda application in the expanded, typed plan.
/// Source execution still evaluates the original slots in order.
pub(crate) struct ScalarClosure {
    pub body: Block,
    pub environment: Vec<usize>,
}

pub(crate) enum ArrayCallEvent<'a> {
    Enter {
        name: &'a str,
        site: SourceSpan,
        args: Vec<(usize, SourceSpan)>,
    },
    Return(Layout<usize>),
}

/// A value that `vectorOnly` returned: typing refuses all but a Vec or Seq,
/// and the plan has no step for it.
pub(crate) struct VectorUse {
    pub slot: usize,
    /// The next node, before which typing knows the slot.
    pub node: usize,
    pub line: usize,
    pub calls: Vec<usize>,
}

pub(crate) struct ArrayLowering<'a> {
    pub graph: Graph,
    pub ops: Vec<ArrayOp>,
    pub calls: Vec<(usize, ArrayCallEvent<'a>)>,
    pub parameters: HashMap<&'a str, Vec<&'a str>>,
    pub reshape_owners: HashMap<usize, &'a str>,
    pub vector_uses: Vec<VectorUse>,
    pub expansions: Vec<ArrayExpansion>,
}

pub(crate) fn lower(
    source: &str,
    composite: bool,
    calls: Option<&mut Vec<ModuleCall>>,
) -> Result<Graph, Refusal> {
    Ok(lower_with_calls(source, composite, None, None, calls, None, None)?.graph)
}

pub(crate) fn lower_integer(
    source: &str,
    calls: Option<&mut Vec<ModuleCall>>,
    origins: Option<crate::observe::Origins>,
) -> Result<Graph, Refusal> {
    let graph = lower_with_calls(source, false, None, None, calls, origins, None)?.graph;
    crate::types::check_conversions(&graph, Default::default())?;
    Ok(graph)
}

pub(crate) fn lower_arrays<'a>(
    source: &'a str,
    arity: usize,
    integer: bool,
    signatures: BTreeMap<&'a str, (usize, &'a SourceSpan)>,
) -> Result<ArrayLowering<'a>, Refusal> {
    let (mut parser, header) = tokens(source, true, Some(arity), None)?;
    if !header.is_empty() {
        return Err("contracts are not supported for composite programs".into());
    }
    parser.array_signatures = signatures;
    parser.array_int = integer;
    if let Err(message) = parser.checked_program() {
        return Err(match parser.array_failure {
            Some(failure) => failure.into(),
            None => parser.refusal(message),
        });
    }
    Ok(ArrayLowering {
        graph: parser.graph,
        ops: parser.array_ops,
        calls: parser.array_events,
        parameters: parser.array_parameters,
        reshape_owners: parser.reshape_owners,
        vector_uses: parser.vector_uses,
        expansions: parser.array_expansions,
    })
}

pub(crate) fn lower_scalars<'a>(
    source: &'a str,
    arity: usize,
    result: &'a str,
    hosts: Option<&'a BTreeMap<String, HostOp>>,
    linked: &'a LinkedTypes,
    entry: EntryBody,
    called: &'a Called,
    function: Option<&'a str>,
    probed: &BTreeSet<usize>,
) -> Result<ScalarLowering, called::Error> {
    let (mut parser, header) = tokens(source, true, None, Some(arity)).map_err(String::from)?;
    if !header.is_empty() {
        let message = "contracts are not supported for scalar programs";
        return Err(message.to_owned().into());
    }
    parser.hosts = hosts;
    parser.linked_types = Some(linked);
    parser.scalar_result = Some(result);
    parser.track_scalar_effects =
        hosts.is_some_and(|hosts| hosts.values().any(|op| op.capability().is_some()));
    parser.bench = entry == EntryBody::Bench;
    parser.called = Some(called);
    parser.function = function;
    parser.typed.probed.clone_from(probed);
    if entry != EntryBody::Program {
        parser.check_test_token_budget()?;
        parser.integration_calls_left = Some(crate::testing::MAX_NODES);
    }
    parser.scalar_scoped =
        !linked.scalar_contracts.is_empty() || parser.tokens.iter().any(|(word, _)| *word == "?");
    if let Err(message) = parser.checked_program() {
        return Err(parser.too_large(message));
    }
    Ok(ScalarLowering {
        graph: parser.graph,
        ops: parser.scalar_ops,
        bindings: parser.scalar_bindings,
        dropped: parser.dropped,
        durable_names: parser.durable_names,
        destructured: parser.destructured,
        calls: parser.scalar_calls,
        helper_starts: parser.helper_starts,
        closures: parser.scalar_closures,
        regions: parser.sites.into_iter().map(Region::new).collect(),
        measured: parser.measured,
        vector_uses: parser.vector_uses,
        first_calls: parser.first_calls,
        stated: parser.stated,
        uncalled: parser.typed.uncalled(),
        given: parser.typed.given,
    })
}

fn lower_with_calls<'a>(
    source: &'a str,
    composite: bool,
    arrays: Option<usize>,
    scalars: Option<usize>,
    calls: Option<&mut Vec<ModuleCall>>,
    origins: Option<crate::observe::Origins>,
    hosts: Option<&'a BTreeMap<String, HostOp>>,
) -> Result<Parser<'a>, Refusal> {
    let (mut parser, header) = tokens(source, composite, arrays, scalars)?;
    parser.hosts = hosts;
    parser.graph.observation_origins = origins;
    if composite && !header.is_empty() {
        return Err("contracts are not supported for composite programs".into());
    }
    if let Err(message) = parser.checked_program() {
        return Err(parser.refusal(message));
    }
    parser.graph.set_source_spans(source);
    if let Some(calls) = calls {
        calls.extend(parser.sites.iter().filter_map(|site| {
            let (input, output) = site.layouts.clone()?;
            Some(ModuleCall {
                name: site.name.to_string(),
                input,
                output,
                line: site.site.line,
                start: site.start,
                end: site.end,
            })
        }));
    }
    let mut scoped = std::collections::BTreeMap::new();
    for (line, text) in header {
        let mut fields = text.split_whitespace();
        let kind = fields.next().unwrap();
        if let Some((name, target)) = fields.next().and_then(|s| s.split_once('.')) {
            let clause = format!("{kind} {target} {}", fields.collect::<Vec<_>>().join(" "));
            scoped
                .entry(name)
                .or_insert_with(Vec::new)
                .push((line, clause));
        } else {
            parser.graph.add_clause(line, text)?;
        }
    }
    if !scoped.is_empty() {
        parser
            .graph
            .check_helpers(scoped, std::mem::take(&mut parser.sites))?;
    }
    Ok(parser)
}

type Headers<'a> = Vec<(usize, &'a str)>;

/// Whether the program declares leading `requires`/`ensures` clauses.
pub(crate) fn has_contract_header(source: &str) -> Result<bool, String> {
    Ok(!tokens(source, false, None, None)?.1.is_empty())
}

fn tokens(
    source: &str,
    composite: bool,
    arrays: Option<usize>,
    scalars: Option<usize>,
) -> Result<(Parser<'_>, Headers<'_>), Refusal> {
    let scanned = source::execution_tokens(source, scalars.is_some())?;
    let scanned = source::inline_interpolations(source, scanned);
    let scanned = crate::syntax_tree::compound_symbols(source, scanned);
    let mut remaining = scanned.as_slice();
    let mut tokens = Vec::with_capacity(scanned.len());
    let mut token_columns = Vec::with_capacity(scanned.len());
    let has_lambda = scanned.iter().any(|t| &source[t.span.clone()] == "↦");
    let mut token_offsets = Vec::new();
    let mut header = Vec::new();
    for (i, line) in source.lines().enumerate() {
        let (row, tail) = remaining.split_at(remaining.partition_point(|t| t.line == i));
        remaining = tail;
        let text = |t: &source::Token| &source[t.span.clone()];
        let arrow = row.iter().any(|t| text(t) == "←");
        if tokens.is_empty()
            && matches!(row.first().map(text), Some("requires" | "ensures"))
            && !arrow
        {
            header.push((i + 1, line));
            continue;
        }
        if !tokens.is_empty()
            && arrow
            && row
                .first()
                .is_some_and(|t| t.column == 0 && matches!(t.kind, Kind::Name | Kind::Wildcard))
        {
            if has_lambda {
                token_offsets.push(row[0].span.start..row[0].span.start);
            }
            tokens.push(("", i));
            token_columns.push(0..0);
        }
        tokens.extend(row.iter().map(|t| (text(t), i + 1)));
        token_columns.extend(row.iter().map(|t| t.column..t.column + t.span.len()));
        if has_lambda {
            // The tokens inside an f-string follow it, so end it before them.
            token_offsets.extend(row.iter().enumerate().map(|(i, t)| {
                let inner = row.get(i + 1).filter(|next| next.span.start < t.span.end);
                t.span.start..inner.map_or(t.span.end, |next| next.span.start)
            }));
        }
    }
    let mut syntax_problem = None;
    let lambda_code = if has_lambda {
        let tree = crate::syntax_tree::parse(source, Language::Today);
        let problem = tree.problems.first();
        syntax_problem = problem.map(|p| format!("line {}: {}", p.line + 1, p.message));
        let index = |offset| token_offsets.partition_point(|span| span.end <= offset);
        let span = |pos: usize| SourceSpan {
            file: None,
            line: tokens[pos].1,
            start: token_columns[pos].start,
            end: token_columns[pos].end,
        };
        tree.lambdas()
            .map(|(head, parameters, body)| {
                let parameters: Vec<_> = parameters.collect();
                let names = parameters.iter().flat_map(|&id| tree.parameter_names(id));
                let names: Vec<_> = names.collect();
                let parameters = parameters
                    .into_iter()
                    .map(|parameter| {
                        let pos = index(tree.nodes[parameter].span.start);
                        (tokens[pos].0, span(pos), pos)
                    })
                    .collect::<Vec<_>>();
                let bound: Vec<_> = names
                    .into_iter()
                    .map(|id| &source[tree.nodes[id].span.clone()])
                    .collect();
                let free = tree.free_names(body, bound.clone());
                let start = index(tree.nodes[body].span.start);
                // End at the first token after the body, including a synthetic
                // definition separator at the following token's byte offset.
                let end = token_offsets.partition_point(|s| s.start < tree.nodes[body].span.end);
                (
                    index(head),
                    LambdaCode {
                        parameters,
                        bound,
                        free,
                        body: start..end,
                        suite: tree.nodes[body].kind == crate::syntax_tree::NodeKind::Suite,
                    },
                )
            })
            .collect()
    } else {
        HashMap::new()
    };
    tokens.push(("", source.lines().count().max(1)));
    token_columns.push(0..0);
    let ordered_scalar = scalars.is_some()
        && tokens.iter().any(|&(word, _)| {
            word == "for" || Repetition::named(word).is_some() || StreamOp::builtin(word)
        });
    let parser = Parser {
        tokens,
        token_columns,
        pos: 0,
        limit: usize::MAX,
        control_suite_depth: 0,
        nesting: 0,
        if_blocks: false,
        names: HashMap::new(),
        graph: Graph::default(),
        defs: HashMap::new(),
        functions: vec![],
        lambda_code,
        syntax_problem,
        lambdas: vec![],
        declared: vec![],
        argument_depth: 0,
        active: Vec::new(),
        static_codes: HashMap::new(),
        product_codes: HashMap::new(),
        expansions: 0,
        copies: BTreeMap::new(),
        uncallable: 0,
        called: None,
        first_calls: BTreeMap::new(),
        function: None,
        calls: HashMap::new(),
        scope: 0,
        scope_parents: vec![0],
        sites: vec![],
        unnamed: None,
        composite,
        products: vec![],
        layout_budget: 65_536,
        options: HashMap::new(),
        arrays,
        array_int: false,
        array_ops: vec![],
        reshape_owners: HashMap::new(),
        vector_uses: vec![],
        array_signatures: BTreeMap::new(),
        array_events: vec![],
        array_parameters: HashMap::new(),
        array_expansions: vec![],
        array_failure: None,
        lacks_construct: Default::default(),
        lacks_conditions: Default::default(),
        scalars,
        scalar_result: None,
        scalar_ops: vec![],
        track_scalar_effects: false,
        scalar_effects: 0,
        helper_starts: vec![],
        scalar_calls: vec![],
        scalar_closures: BTreeMap::new(),
        scalar_propagates: false,
        scalar_scoped: false,
        scalar_bindings: vec![],
        stated: vec![],
        typed: Typed::default(),
        dropped: vec![],
        droppable: None,
        durable_names: BTreeMap::new(),
        destructured: BTreeMap::new(),
        durable_products: HashSet::new(),
        ordered_scalar,
        hosts: None,
        linked_types: None,
        test: None,
        integration_calls_left: None,
        bench: false,
        measured: None,
    };
    Ok((parser, header))
}

/// Names the calls that led to an error inside a helper, innermost first.
/// Skips a call on the line just named.
pub(crate) fn call_note(calls: &[usize], line: usize) -> String {
    let mut note = String::new();
    let mut named = line;
    for &call in calls {
        if call != named {
            note += &format!("\n  called from line {call}");
        }
        named = call;
    }
    note
}

/// Whether a line that starts with this token continues the expression above.
fn continues(token: &str) -> bool {
    crate::syntax_tree::infix(token).is_some() || matches!(token, "." | "?" | "²")
}

/// Whether a line that starts with this token is a statement of its own, and
/// not a part of an expression or an `if` around it.
fn starts_statement(token: &str) -> bool {
    !continues(token) && !matches!(token, "" | "then" | "else" | "," | "∥" | ")" | "]" | "⟩")
}

/// The message has no column, since linking moves each body to the right.
fn misplaced(line: usize) -> String {
    format!(
        "line {line}: expected this line in the same column as the first statement of its block"
    )
}

const AXIS: &str = "zero-based axis";

impl<'a> Parser<'a> {
    fn intern_code(&mut self, code: StaticCode<'a>) -> usize {
        let next = self.static_codes.len();
        *self.static_codes.entry(code).or_insert(next)
    }

    fn static_operands(&self, operands: impl IntoIterator<Item = Operand>) -> Vec<(usize, usize)> {
        operands
            .into_iter()
            .enumerate()
            .filter_map(|(position, value)| match value {
                Operand::Function(id) => Some((position, self.functions[id].static_code)),
                Operand::Product(id) => self.product_codes.get(&id).map(|&id| (position, id)),
                _ => None,
            })
            .collect()
    }

    fn callee_code(&self, callee: Callee<'a>) -> Expansion<'a> {
        match callee {
            Callee::Named(name) => Expansion::Named(name),
            Callee::Lambda(index) => {
                let lambda = &self.lambdas[index];
                Expansion::Lambda {
                    code: lambda.code,
                    owner: lambda.owner,
                }
            }
            Callee::Declared(index) => {
                let function = self.declared[index].function;
                self.callee_code(self.functions[function].callee)
            }
        }
    }

    fn function(&mut self, callee: Callee<'a>, actuals: Vec<Actual>, site: SourceSpan) -> Operand {
        let static_code = self.specialization(callee, &actuals);
        let borrows_file = actuals.iter().any(|arg| self.borrows_file(arg.0))
            || match callee {
                Callee::Lambda(index) => self.lambdas[index].borrows_file,
                Callee::Declared(index) => {
                    self.functions[self.declared[index].function].borrows_file
                }
                Callee::Named(_) => false,
            };
        let result = Operand::Function(self.functions.len());
        let calls = self.call_lines();
        self.functions.push(Application {
            calls,
            callee,
            actuals,
            site,
            static_code,
            restriction: None,
            borrows_file,
        });
        result
    }

    fn restrict_functions(
        &mut self,
        value: Operand,
        key: fn(usize) -> Restriction,
    ) -> Result<Operand, String> {
        // Restrictions follow the value through aliases, captures and
        // partial application. The reusable code identity stays unchanged.
        fn visit<'a>(
            parser: &mut Parser<'a>,
            value: Operand,
            key: fn(usize) -> Restriction,
            rewritten: &mut HashMap<Operand, Operand>,
            depth: usize,
        ) -> Result<Operand, String> {
            if let Some(&result) = rewritten.get(&value) {
                return Ok(result);
            }
            if depth >= 96 {
                return Err("product layout nesting is too deep".into());
            }
            let result = match value {
                Operand::Function(id) if parser.functions[id].restriction.is_none() => {
                    let next = parser.functions.len();
                    let mut function = parser.functions[id].clone();
                    function.restriction = Some(key(next));
                    parser.functions.push(function);
                    Operand::Function(next)
                }
                Operand::Product(id) if parser.product_codes.contains_key(&id) => {
                    let parts = match parser.products[id].clone() {
                        Product::Record(fields) => Product::Record(
                            fields
                                .into_iter()
                                .map(|(name, field)| {
                                    Ok((name, visit(parser, field, key, rewritten, depth + 1)?))
                                })
                                .collect::<Result<_, String>>()?,
                        ),
                        Product::Tuple(items) => Product::Tuple(
                            items
                                .into_iter()
                                .map(|item| visit(parser, item, key, rewritten, depth + 1))
                                .collect::<Result<_, _>>()?,
                        ),
                    };
                    parser.product(parts)
                }
                _ => value,
            };
            rewritten.insert(value, result);
            Ok(result)
        }
        if self.scalars.is_none() || matches!(value, Operand::Slot(_) | Operand::TakeCount(_)) {
            return Ok(value);
        }
        visit(self, value, key, &mut HashMap::new(), 0)
    }

    fn specialization(&mut self, callee: Callee<'a>, actuals: &[Actual]) -> usize {
        let mut operands = self.static_operands(actuals.iter().map(|a| a.0));
        if let Some((Operand::TakeCount(count), _)) = actuals.first() {
            let count = self.intern_code(StaticCode::Take(*count));
            operands.insert(0, (0, count));
        }
        let captures = match callee {
            Callee::Lambda(index) => self.lambdas[index].captured_code.clone(),
            Callee::Declared(index) => {
                let function = self.declared[index].function;
                vec![(usize::MAX, self.functions[function].static_code)]
            }
            Callee::Named(_) => vec![],
        };
        self.intern_code(StaticCode::Callable {
            code: self.callee_code(callee),
            bound: actuals.len(),
            actuals: operands,
            captures,
        })
    }

    fn enter_expansion(
        &mut self,
        code: Expansion<'a>,
        specialization: usize,
        site: &SourceSpan,
    ) -> Result<(), String> {
        let line = site.line;
        let prefix = format!("line {line}, byte {}:", site.start + 1);
        if self.active.iter().any(|frame| {
            frame.code == code && frame.specialization.is_none_or(|id| id == specialization)
        }) {
            let label = |code| match code {
                Expansion::Named(name) => name,
                Expansion::Lambda { .. } => "lambda",
            };
            let chain = self
                .active
                .iter()
                .map(|frame| label(frame.code))
                .chain([label(code)])
                .collect::<Vec<_>>()
                .join(" → ");
            let sites = self
                .active
                .iter()
                .map(|frame| &frame.site)
                .chain([site])
                .map(|site| format!("{}:{}", site.line, site.start + 1))
                .collect::<Vec<_>>()
                .join(" → ");
            return Err(format!(
                "{prefix} recursive expansion: {chain}; call sites {sites}"
            ));
        }
        if self.active.len() >= MAX_EXPANSION_DEPTH {
            return Err(format!(
                "{prefix} specialization exceeds {MAX_EXPANSION_DEPTH} nested calls"
            ));
        }
        if self.expansions >= MAX_EXPANSIONS {
            return Err(format!(
                "{prefix} specialization exceeds {MAX_EXPANSIONS} expanded calls{}",
                self.most_expanded()
            ));
        }
        if let Some(left) = &mut self.integration_calls_left {
            *left = left
                .checked_sub(1)
                .ok_or_else(|| format!("line {line}: integration test exceeds its call budget"))?;
        }
        self.expansions += 1;
        if let Expansion::Named(name) = code
            && !self.graph.expanded.contains(name)
        {
            self.graph.expanded.insert(name.into());
        }
        self.active.push(ExpansionFrame {
            code,
            specialization: Some(specialization),
            site: site.clone(),
        });
        Ok(())
    }

    fn record_array_expansion(&mut self, before: usize, declaration: SourceSpan) {
        if self.arrays.is_some() && before < self.graph.nodes.len() {
            let frame = self.active.last().unwrap();
            self.array_expansions.push(ArrayExpansion {
                code: CodeOrigin {
                    declaration: (declaration.line, declaration.start),
                    specialization: frame.specialization.unwrap(),
                },
                site: frame.site.clone(),
                body: before..self.graph.nodes.len(),
            });
        }
    }

    fn callee_name(callee: Callee<'a>) -> &'a str {
        match callee {
            Callee::Named(name) => name,
            Callee::Declared(_) => "the function",
            Callee::Lambda(_) => "lambda",
        }
    }

    fn callee_arity(&self, callee: Callee<'a>) -> usize {
        match callee {
            Callee::Named(name) if self.is_special(name) => partial::arity(name),
            Callee::Named(name) => self.arity(name).unwrap_or_else(|| {
                let linked = self.linked_types.expect("resolved callee");
                linked.constructors[name].payload.len()
            }),
            Callee::Lambda(index) => self.lambda_code[&self.lambdas[index].code].parameters.len(),
            Callee::Declared(index) => self.declared[index].ty.arguments.len(),
        }
    }

    fn closure(&mut self) -> Result<Operand, String> {
        let code = self.pos;
        let lambda = &self.lambda_code[&code];
        let mut seen = std::collections::HashSet::new();
        let site = self.token_span(code);
        for name in &lambda.bound {
            if !seen.insert(name) {
                return Err(format!(
                    "line {}: duplicate lambda parameter {name}",
                    site.line
                ));
            }
        }
        self.pos = lambda.body.end;
        let index = self.lambdas.len();
        let names = lambda
            .free
            .iter()
            .filter_map(|&name| self.names.get(name).map(|&value| (name, value)))
            .collect::<BTreeMap<_, _>>();
        let captured_code = self.static_operands(names.values().copied());
        let borrows_file = names.values().any(|&value| self.borrows_file(value));
        let options = lambda
            .free
            .iter()
            .filter_map(|&name| self.options.get(name).map(|&value| (name, value)))
            .collect();
        self.lambdas.push(Lambda {
            code,
            owner: self.active.last().map_or("", |frame| frame.code.owner()),
            names: names.into_iter().collect(),
            options,
            captured_code,
            borrows_file,
            stated: vec![],
        });
        self.note_typed(index)?;
        Ok(self.function(Callee::Lambda(index), vec![], site))
    }

    fn closure_environment(&self, index: usize) -> Vec<usize> {
        let mut environment = std::collections::BTreeSet::new();
        let mut seen = HashSet::new();
        let mut pending: Vec<_> = self.lambdas[index].names.values().copied().collect();
        while let Some(value) = pending.pop() {
            if !seen.insert(value) {
                continue;
            }
            match value {
                Operand::Slot(slot) => {
                    environment.insert(slot);
                }
                Operand::Product(id) => match &self.products[id] {
                    Product::Record(fields) => {
                        pending.extend(fields.iter().map(|(_, value)| *value))
                    }
                    Product::Tuple(items) => pending.extend(items),
                },
                Operand::Function(id) => {
                    let application = &self.functions[id];
                    pending.extend(application.actuals.iter().map(|&(value, _)| value));
                    match application.callee {
                        Callee::Lambda(id) => {
                            pending.extend(self.lambdas[id].names.values().copied());
                        }
                        Callee::Declared(id) => {
                            pending.push(Operand::Function(self.declared[id].function));
                        }
                        Callee::Named(_) => {}
                    }
                }
                _ => {}
            }
        }
        environment.into_iter().collect()
    }

    fn invoke_lambda(
        &mut self,
        index: usize,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let mut lambda = self.lambdas[index].clone();
        let callee = Callee::Lambda(index);
        let specialization = self.specialization(callee, &args);
        self.enter_expansion(self.callee_code(callee), specialization, &site)?;
        let before = self.graph.nodes.len();
        self.typed.called.insert(lambda.code);
        let code = &self.lambda_code[&lambda.code];
        let body = code.body.clone();
        let suite = code.suite;
        let parameters = code.parameters.clone();
        let mut tuples = vec![];
        for (position, ((param, declaration, start), (arg, _))) in
            parameters.iter().zip(args).enumerate()
        {
            let arg = self.restrict_functions(arg, Restriction::Callback)?;
            let arg = self.state(declaration, Role::Parameter, arg)?;
            let arg = self.state_argument(&lambda.stated, position, declaration, arg)?;
            if *param == "_" {
                continue;
            }
            if *param == "(" {
                tuples.push((*start, declaration, arg));
                continue;
            }
            lambda.names.insert(param, arg);
            lambda.options.remove(param);
            if let Operand::Slot(slot) = arg {
                self.graph
                    .names
                    .push(((*param).into(), declaration.line, slot));
            }
        }
        let saved = (
            self.pos,
            std::mem::take(&mut self.argument_depth),
            std::mem::replace(&mut self.limit, body.end),
        );
        let names = std::mem::replace(&mut self.names, lambda.names);
        let options = std::mem::replace(&mut self.options, lambda.options);
        let outer_propagation = std::mem::take(&mut self.scalar_propagates);
        let previous_call = self.graph.call_span.replace(site.clone());
        let parent = self.graph.observation_origins.as_mut().and_then(|origins| {
            let parent = origins.parent;
            if !origins.bindings_only {
                origins.parent = Some(origins.call(site.clone(), None));
            }
            parent
        });
        for (start, declaration, arg) in tuples {
            self.pos = start;
            let pattern = self.pattern()?;
            self.bind_pattern(pattern, arg, declaration)?;
        }
        self.pos = body.start;
        let result = if suite {
            self.body_expression(0)?
        } else {
            self.pipeline()?
        };
        if self.pos != body.end {
            let (token, line) = self.current();
            return Err(self.unexpected(
                token,
                format!("line {line}: unexpected token in lambda body"),
            ));
        }
        let propagates = self.scalar_propagates;
        let result = self.finish_scalar_boundary(before, result, &site, outer_propagation)?;
        let result = self.state(&self.token_span(lambda.code), Role::Result, result)?;
        let result = self.state_result(&lambda.stated, result)?;
        let end = self.graph.nodes.len();
        if self.scalars.is_some()
            && end > before
            && let Operand::Slot(output) = result
            && output == end
        {
            // A forwarding lambda can end at the same slot as its nested
            // call. Outline the outer region so no initializer is skipped.
            let old = self.scalar_closures.get(&end);
            if old.is_none_or(|old| before < old.body.steps.start) {
                let body = if propagates {
                    let Some(ScalarOp::Boundary(body)) = self.scalar_ops.last() else {
                        unreachable!("lexical propagation emitted a boundary");
                    };
                    body.clone()
                } else {
                    Block {
                        steps: before..end,
                        result: output,
                    }
                };
                self.scalar_closures.insert(
                    end,
                    ScalarClosure {
                        body,
                        environment: self.closure_environment(index),
                    },
                );
            }
        }
        self.record_array_expansion(before, self.token_span(lambda.code));
        if self.scalars.is_some() {
            self.sites.push(Call {
                name: "lambda",
                code: lambda.code,
                site,
                depth: self.active.len() - 1,
                layouts: None,
                start: before,
                body: before,
                end,
            });
        }
        self.active.pop();
        if let Some(origins) = &mut self.graph.observation_origins {
            origins.parent = parent;
        }
        self.graph.call_span = previous_call;
        (self.pos, self.argument_depth, self.limit) = saved;
        self.names = names;
        self.options = options;
        Ok(result)
    }

    fn scalar(&mut self, src: Operand, op: ScalarOp, span: SourceSpan) -> Result<Operand, String> {
        if op.effect().is_some() {
            self.scalar_effects += 1;
        }
        self.uncallable += usize::from(called::uncallable(&op));
        let i = self.scalar_ops.len();
        self.scalar_ops.push(op);
        self.push_at(src, Op::Stage(Stage::Array(i)), span)
    }

    fn scalar_value(&mut self, value: Operand, span: &SourceSpan) -> Result<Operand, String> {
        if matches!(value, Operand::Slot(_)) {
            return Ok(value);
        }
        let layout = self.layout(value)?;
        self.scalar(Operand::Slot(0), ScalarOp::product(layout), span.clone())
    }

    fn arity(&self, name: &str) -> Option<usize> {
        if let Some(def) = self.defs.get(name) {
            return Some(def.parameters.as_ref().map_or(1, Vec::len));
        }
        if let Some(op) = self.hosts.and_then(|hosts| hosts.get(name)) {
            return Some(op.arity());
        }
        if let Some(call) = self.linked_types.and_then(|linked| linked.arrays.get(name)) {
            return Some(call.arity());
        }
        if let Some(linked) = self.linked_types
            && linked.recursive.contains_key(name)
        {
            return Some(linked.helpers[name].arguments.len());
        }
        if self.scalars.is_some() {
            if let Some(kind) = Repetition::named(name) {
                return Some(kind.arity());
            }
            if matches!(name, "Continue" | "Stop") {
                return Some(1);
            }
            if let Some(op) = TextOp::named(name) {
                return Some(op.arity());
            }
            if name == "parSum" || Unary::named(name).is_some() || Sum::unary(name).is_some() {
                return Some(1);
            }
        }
        if name == "take" {
            return Some(2);
        }
        if matches!(name, "vectorOnly" | "floatItems") {
            return Some(1);
        }
        if self.arrays.is_some() && matches!(name, "map" | "mapRows") {
            return Some(2);
        }
        if self.arrays.is_some() && matches!(name, "abs" | "sign" | "sqrt")
            || self.arrays.or(self.scalars).is_some() && matches!(name, "exp" | "transpose")
        {
            return Some(1);
        }
        primitive(name).map(|_| 1)
    }

    fn starts_argument(&self) -> bool {
        let (word, line) = self.current();
        let next = self.tokens.get(self.pos + 1);
        let signed_literal = (self.scalars.is_some() || self.arrays.is_some())
            && matches!(word, "-" | "−")
            && next.is_some_and(|&(word, next_line)| {
                next_line == line
                    && self.token_columns[self.pos].end == self.token_columns[self.pos + 1].start
                    && word.starts_with(|c: char| c.is_ascii_digit())
            });
        self.on_callee_line()
            && !matches!(word, "then" | "else" | "and" | "or" | "in")
            && next.is_none_or(|&(next, _)| !matches!(next, ":" | "←"))
            && (identifier(word)
                || word.starts_with(|c: char| c.is_ascii_digit())
                || word.starts_with('\'')
                || source::fixed_text(word)
                || matches!(word, "⟨" | "[" | "∑")
                || signed_literal)
    }

    fn on_callee_line(&self) -> bool {
        self.tokens[self.pos - 1].1 == self.current().1
    }

    fn actual(&mut self, name: &str, index: usize, parenthesized: bool) -> Result<Actual, String> {
        let start = self.pos;
        let value = if name == "take" && !self.defs.contains_key(name) && index == 0 {
            let (word, line) = self.current();
            let count = source::natural(word)
                .map_err(|_| format!("line {line}: take expects a nonnegative integer"))?;
            self.pos += 1;
            Operand::TakeCount(count)
        } else {
            let enclosing_depth = self.argument_depth;
            self.argument_depth += 1;
            let result = if parenthesized {
                self.pipeline()
            } else {
                self.atom()
            };
            self.argument_depth = enclosing_depth;
            result?
        };
        Ok((value, self.expression_span(start)))
    }

    fn application(
        &mut self,
        callee: Callee<'a>,
        mut actuals: Vec<Actual>,
        flowing: Option<Actual>,
        start: usize,
        restriction: Option<Restriction>,
    ) -> Result<Operand, String> {
        let effects = self.scalar_effects;
        let name = Self::callee_name(callee);
        let arity = self.callee_arity(callee);
        let mut flowing = flowing;
        let given = actuals.len();
        let explicit = self.on_callee_line() && self.eat("(");
        let optional_limit = explicit
            && self
                .hosts
                .and_then(|hosts| hosts.get(name))
                .is_some_and(|op| op.has_optional_read_limit());
        let max_arity = arity + usize::from(optional_limit);
        if explicit {
            while !self.eat(")") {
                let at = self.pos;
                // A lambda can also start with `_`.
                let hole = self.current().0 == "_"
                    && matches!(self.tokens.get(at + 1), Some((")" | ",", _)));
                let reserve = usize::from(flowing.is_some() && !hole);
                if actuals.len() + reserve >= max_arity {
                    return self.extra_argument(name, max_arity, start, self.token_span(at));
                }
                if hole {
                    self.pos += 1;
                    // `x → f(_, a)` says which argument the value is.
                    actuals.push(flowing.take().ok_or_else(|| {
                        format!(
                            "line {}: '_' stands for the value of a pipeline, once in a stage, as in x → f(_, 2)",
                            self.token_span(at).line
                        )
                    })?);
                } else {
                    actuals.push(self.actual(name, actuals.len(), true)?);
                }
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
        } else if actuals.len() + usize::from(flowing.is_some()) < arity && self.starts_argument() {
            actuals.push(self.actual(name, actuals.len(), false)?);
        }

        if let Some(input) = flowing {
            if let Some(error) = self.old_decreasing_loop(callee, &actuals, Some(&input)) {
                return Err(error);
            }
            if actuals.len() == max_arity {
                return self.extra_argument(name, arity, start, input.1);
            }
            if actuals.len() + 1 < arity {
                return Err(Self::missing_arguments(
                    name,
                    arity,
                    actuals.len() + 1,
                    input.1.line,
                ));
            }
            if given < actuals.len() {
                self.unambiguous(callee, input.1.line)?;
            }
            let own = self.is_decreasing_loop(callee).then_some(name);
            actuals = crate::roles::with_flowing(own, actuals, input);
        }
        if let Some(error) = self.old_decreasing_loop(callee, &actuals, None) {
            return Err(error);
        }
        let site = self.expression_span(start);
        if given < actuals.len() && actuals.len() < arity {
            self.unambiguous(callee, site.line)?;
        }
        let result = if (arity..=max_arity).contains(&actuals.len()) && (arity != 0 || explicit) {
            self.invoke_callee(callee, actuals, site, start, restriction)?
        } else if explicit && actuals.is_empty() {
            return Err(Self::missing_arguments(name, arity, 0, site.line));
        } else {
            let result = self.function(callee, actuals, site);
            self.functions.last_mut().unwrap().restriction = restriction;
            result
        };
        if self.scalar_effects != effects {
            self.restrict_functions(result, Restriction::Computed)
        } else {
            Ok(result)
        }
    }

    /// A function such as `startsWith(text, prefix)` takes the text first, but
    /// a stage and a partial application leave the last argument open. If both
    /// are text, a mix-up has no type error, so ask for the place.
    fn unambiguous(&self, callee: Callee<'a>, line: usize) -> Result<(), String> {
        let Callee::Named(name) = callee else {
            return Ok(());
        };
        let helper = self.linked_types.and_then(|types| types.helpers.get(name));
        let Some([first, .., last]) = helper.map(|helper| &helper.arguments[..]) else {
            return Ok(());
        };
        if &*first.text != "String" || &*last.text != "String" {
            return Ok(());
        }
        Err(format!(
            "line {line}: the open argument would be the last one, but the first is text too; say where the value goes with x → f(_, a) or x → f(a, _), or write a function as x ↦ f(x, a)"
        ))
    }

    fn invoke_callee(
        &mut self,
        callee: Callee<'a>,
        actuals: Vec<Actual>,
        site: SourceSpan,
        start: usize,
        restriction: Option<Restriction>,
    ) -> Result<Operand, String> {
        let declaration = match callee {
            Callee::Named(name) => self.defs.get(name).map(|def| Declaration::Named(def.body)),
            Callee::Lambda(index) => Some(Declaration::Lambda(self.lambdas[index].code)),
            // The function itself is recorded when it is invoked below.
            Callee::Declared(_) => None,
        };
        // Library functions such as `bracket` get their effects from the
        // functions they are given, and each call checks its own types.
        let owner = match callee {
            Callee::Named(name) => Some(name),
            Callee::Lambda(index) => Some(self.lambdas[index].owner),
            Callee::Declared(_) => None,
        };
        let library = owner.is_some_and(|name| {
            self.linked_types
                .and_then(|linked| linked.owners.get(name))
                .is_some_and(|file| crate::modules::in_library(file))
        });
        let declaration = declaration.filter(|_| !library);
        let track = self.scalars.is_some()
            && (restriction.is_some() || (declaration.is_some() && self.track_scalar_effects));
        let arguments = if track {
            actuals
                .iter()
                .map(|(arg, _)| self.specialization_layout(*arg))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![]
        };
        let effects = self.scalar_effects;
        let result = match callee {
            Callee::Named(name) => self.invoke(name, actuals, site.clone(), start),
            Callee::Lambda(index) => self.invoke_lambda(index, actuals, site.clone()),
            Callee::Declared(index) => self.invoke_declared(index, actuals, site.clone(), start),
        }?;
        if track {
            let result = self.specialization_layout(result)?;
            self.scalar_calls.push(polymorphism::Call {
                declaration,
                site,
                arguments,
                result,
                effectful: self.scalar_effects != effects,
                restriction,
            });
        }
        Ok(result)
    }

    /// Give a function the type that its parameter declares.
    fn declare_function(
        &mut self,
        value: Operand,
        ty: &std::sync::Arc<Function>,
        call: usize,
        site: &SourceSpan,
    ) -> Result<Operand, String> {
        let Operand::Function(function) = value else {
            return Err(format!(
                "line {}: {}: expected a function",
                site.line, ty.origin
            ));
        };
        let application = &self.functions[function];
        let arity = self.callee_arity(application.callee);
        let count = |n| format!("{n} argument{}", if n == 1 { "" } else { "s" });
        let missing = arity - application.actuals.len();
        if missing != ty.arguments.len() {
            return Err(format!(
                "line {}: {}: expected a function of {}, got a function of {}",
                site.line,
                ty.origin,
                count(ty.arguments.len()),
                count(missing)
            ));
        }
        let index = self.declared.len();
        self.declared.push(Declared {
            function,
            ty: ty.clone(),
            call,
        });
        Ok(self.function(Callee::Declared(index), vec![], site.clone()))
    }

    /// Check the arguments and the result against the declared type.
    fn invoke_declared(
        &mut self,
        index: usize,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        let Declared { function, ty, call } = &self.declared[index];
        let (function, ty, call) = (*function, ty.clone(), *call);
        let Application {
            callee,
            mut actuals,
            restriction,
            ..
        } = self.functions[function].clone();
        for (index, ((value, span), annotation)) in args.into_iter().zip(&ty.arguments).enumerate()
        {
            let value = self.annotate(value, annotation, (call, Some(index)), &ty.origin, &span)?;
            actuals.push((value, span));
        }
        let result = self.invoke_callee(callee, actuals, site.clone(), start, restriction)?;
        let result = self.scalar_value(result, &site)?;
        self.annotate(result, &ty.result, (call, None), &ty.origin, &site)
    }

    /// Check a value that goes to or from a given function. `place` is the call and, for an
    /// argument, its position.
    fn annotate(
        &mut self,
        value: Operand,
        ty: &Annotation,
        (call, argument): (usize, Option<usize>),
        origin: &str,
        site: &SourceSpan,
    ) -> Result<Operand, String> {
        if let Some(function) = &ty.function {
            return self.declare_function(value, function, call, site);
        }
        let value = self.scalar_value(value, site)?;
        let boundary = ty.boundary(call, argument, origin);
        let boundary = boundary.map(Boundary::of_callback);
        self.scalar(
            value,
            ScalarOp::Ascribe(ty.text.clone(), boundary),
            site.clone(),
        )
    }

    /// `toF64(n)` and `map(toF64, xs)` in a program on one integer vector,
    /// which has no other functions of a number.
    fn to_f64(&mut self, name: &str, start: usize) -> Result<Option<Operand>, String> {
        let word = |at: usize| self.tokens.get(at).map_or("", |&(word, _)| word);
        let at = self.pos;
        let each = match name {
            "toF64" if word(at) == "(" => false,
            "map" if [word(at), word(at + 1), word(at + 2)] == ["(", "toF64", ","] => true,
            _ => return Ok(None),
        };
        if self.arrays.is_some() || self.scalars.is_some() {
            return Ok(None);
        }
        let line = self.token_span(start).line;
        self.pos += if each { 3 } else { 1 };
        let value = self.pipeline()?;
        self.expect(")")?;
        let ty = self.graph.ty(value.slot(line)?);
        if matches!(ty, crate::Ty::Vector | crate::Ty::Counts) != each {
            // The scalar evaluator says what is wrong, if it can run at all.
            let fix = if each { "toF64 needs no map for one number" } else { "write map(toF64, xs) for a list" };
            return Err(self.missing(format!("line {line}: {fix}")));
        }
        let site = self.observed_span(start, self.token_span(start));
        self.push_at(value, Op::ToF64, site).map(Some)
    }

    /// Whether a `map` gives this value, which is then a `Seq`.
    fn is_map(&self, slot: usize) -> bool {
        let node = slot.checked_sub(1).and_then(|at| self.graph.nodes.get(at));
        node.is_some_and(|node| match node.op {
            Op::Stage(Stage::Array(op)) => {
                matches!(self.scalar_ops.get(op), Some(ScalarOp::Map { .. }))
            }
            _ => false,
        })
    }

    /// Mark an error about a construct that only the scalar evaluator has.
    fn missing(&self, message: String) -> String {
        self.lacks_construct.set(self.scalars.is_none());
        message
    }

    /// An error at a token that no rule reads. Comparisons are scalar syntax.
    fn unexpected(&self, token: &str, message: String) -> String {
        if ScalarOp::comparison(token, 0).is_some() {
            self.missing(message)
        } else {
            message
        }
    }

    fn refusal(&self, message: String) -> Refusal {
        if self.lacks_conditions.get() {
            Refusal::missing_type(message)
        } else if self.lacks_construct.get() {
            Refusal::missing(message)
        } else {
            message.into()
        }
    }

    /// Parse the program. An error inside a helper also names its call, which
    /// the linker maps to the author's file like the leading line.
    fn checked_program(&mut self) -> Result<(), String> {
        // `?` leaves the failing helper's frame in place.
        self.program().map_err(|message| {
            let message = self.name_function(message);
            let line = message
                .strip_prefix("line ")
                .and_then(|rest| rest.split_once(':'))
                .and_then(|(line, _)| line.parse().ok());
            match line {
                Some(line) if !message.contains("called from line") => {
                    message + &call_note(&self.call_lines(), line)
                }
                _ => message,
            }
        })
    }

    fn name_function(&self, message: String) -> String {
        let Some((line, index)) = message.split_once(GOT_FUNCTION) else {
            return message;
        };
        let digits = index.bytes().take_while(u8::is_ascii_digit).count();
        let (index, rest) = index.split_at(digits);
        let function = index
            .parse()
            .ok()
            .and_then(|i: usize| self.functions.get(i));
        match function {
            Some(function) if self.callee_arity(function.callee) == 0 => {
                let name = Self::callee_name(function.callee);
                format!("line {}: {}{rest}", function.site.line, uncalled(name))
            }
            _ => format!("{line}expected data, got a function with missing arguments{rest}"),
        }
    }

    /// Lines of the calls being expanded, innermost first.
    fn call_lines(&self) -> Vec<usize> {
        let calls = self.active.get(1..).unwrap_or_default();
        calls.iter().rev().map(|frame| frame.site.line).collect()
    }

    fn missing_arguments(name: &str, arity: usize, supplied: usize, line: usize) -> String {
        if arity == 0 {
            format!("line {line}: {}", uncalled(name))
        } else {
            format!(
                "line {line}: {name} expects {arity} arguments, got {supplied}; missing arguments"
            )
        }
    }

    fn extra_argument(
        &mut self,
        name: &'a str,
        arity: usize,
        start: usize,
        extra: SourceSpan,
    ) -> Result<Operand, String> {
        let message = format!("{name}: extra argument {}", arity + 1);
        if self.array_signatures.contains_key(name) {
            self.array_call_error(name, self.expression_span(start), message, vec![extra])
        } else {
            Err(format!(
                "line {}, byte {}: {message}",
                extra.line,
                extra.start + 1
            ))
        }
    }

    fn invoke_array_helper(
        &mut self,
        name: &'a str,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        if let Some((index, (value, span))) = args
            .iter()
            .enumerate()
            .find(|(_, (arg, _))| !matches!(arg, Operand::Slot(_)))
        {
            let kind = if matches!(value, Operand::Product(_)) {
                "a product"
            } else {
                "a function"
            };
            return self.array_call_error(
                name,
                site,
                format!("argument {} expects an array, got {kind}", index + 1),
                vec![span.clone()],
            );
        }
        let inputs = args
            .iter()
            .map(|(arg, span)| Ok((arg.slot(site.line)?, span.clone())))
            .collect::<Result<_, String>>()?;
        self.array_events.push((
            self.graph.nodes.len(),
            ArrayCallEvent::Enter {
                name,
                site: site.clone(),
                args: inputs,
            },
        ));
        let result = self.expand(name, args, site)?;
        let output = self.layout(result)?;
        self.array_events
            .push((self.graph.nodes.len(), ArrayCallEvent::Return(output)));
        Ok(result)
    }

    fn array_call_error(
        &mut self,
        name: &'a str,
        site: SourceSpan,
        message: String,
        related: Vec<SourceSpan>,
    ) -> Result<Operand, String> {
        let message = format!("line {}: {message}", site.line);
        let mut failure = crate::ExecutionFailure::new(
            crate::FailureClass::Diagnostic,
            "array_call_type",
            message.clone(),
        );
        failure.declaration = Some(Box::new(self.array_signatures[name].1.clone()));
        failure.call = Some(Box::new(site));
        failure.related = related
            .into_iter()
            .chain(self.graph.call_span.clone())
            .collect();
        self.array_failure = Some(failure);
        Err(message)
    }

    fn constructor_call(
        &mut self,
        name: &'a str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let ctor = self.linked_types.unwrap().constructors[name].clone();
        let arity = ctor.payload.len();
        let explicit = arity
            .checked_sub(usize::from(flowing.is_some()))
            .ok_or_else(|| format!("line {}: {} takes no arguments", span.line, ctor.case))?;
        let ends =
            !self.on_callee_line() || matches!(self.current().0, "" | "," | ")" | "]" | "⟩" | "∥");
        if ends && explicit != 0 && flowing.is_none() {
            // Without arguments it is a function, as in `apply(Moment, n)`.
            return Ok(self.function(Callee::Named(name), vec![], span));
        }
        let mut args = Vec::with_capacity(arity);
        if self.eat("(") {
            for i in 0..explicit {
                if i != 0 {
                    self.expect(",")?;
                }
                args.push(self.pipeline()?);
            }
            self.expect(")")?;
        } else if explicit == 1 {
            args.push(self.atom()?);
        } else if explicit != 0 {
            return Err(format!(
                "line {}: {} expects {arity} arguments",
                span.line, ctor.case
            ));
        }
        args.extend(flowing);
        self.construct(ctor, args, span)
    }

    fn construct(
        &mut self,
        ctor: crate::modules::variants::Constructor,
        args: Vec<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let args = if ctor.parameters.is_empty() {
            self.ascribe_arguments(args, &ctor.payload, &span)?
        } else {
            args.into_iter()
                .map(|arg| self.scalar_value(arg, &span))
                .collect::<Result<_, _>>()?
        };
        let slots = args
            .into_iter()
            .map(|arg| arg.slot(span.line))
            .collect::<Result<_, _>>()?;
        self.scalar(Operand::Slot(0), ScalarOp::Construct(ctor, slots), span)
    }

    fn ascribe_arguments(
        &mut self,
        args: Vec<Operand>,
        types: &[String],
        span: &SourceSpan,
    ) -> Result<Vec<Operand>, String> {
        if args.len() != types.len() {
            return Err(format!(
                "line {}: expected {} arguments",
                span.line,
                types.len()
            ));
        }
        args.into_iter()
            .zip(types)
            .map(|(arg, ty)| self.ascribe(arg, ty, span))
            .collect()
    }

    fn ascribe(&mut self, value: Operand, ty: &str, span: &SourceSpan) -> Result<Operand, String> {
        let value = self.scalar_value(value, span)?;
        self.scalar(value, ScalarOp::Ascribe(ty.into(), None), span.clone())
    }

    fn is_constructor(&self, name: &str) -> bool {
        self.linked_types
            .is_some_and(|linked| linked.constructors.contains_key(name))
    }

    fn is_special_sum_call(&self, name: &str) -> bool {
        self.scalars.is_some()
            && !self.defs.contains_key(name)
            && matches!(
                name,
                "None" | "none" | "getOr" | "map" | "parMap" | "mapErr" | "tryFold"
            )
    }

    fn is_stream_call(&self, name: &str) -> bool {
        self.scalars.is_some() && !self.defs.contains_key(name) && StreamOp::builtin(name)
    }

    fn stream_call(
        &mut self,
        name: &'a str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let parenthesized = flowing.is_none()
            || !matches!(name, "streamFrom" | "cancelStream")
            || self.current().0 == "(";
        if parenthesized {
            self.expect("(")?;
        }
        let callback = if matches!(name, "unfoldStream" | "mapStream") {
            let start = self.pos;
            let site = self.token_span(start);
            let callback = self.actual(name, 0, true)?.0;
            if self.borrows_file(callback) {
                return Err(resources::borrow_escape(site.line));
            }
            Some((callback, start, site))
        } else {
            None
        };
        let bound = if matches!(name, "takeUpTo" | "unicodeWordFrequencies") {
            let bound = self.pipeline()?;
            Some(self.scalar_value(bound, &span)?.slot(span.line)?)
        } else {
            None
        };
        let input = if let Some(input) = flowing {
            input
        } else {
            if callback.is_some() || bound.is_some() {
                if self.eat(")") {
                    let given = match (callback, bound) {
                        (Some((callable, _, site)), _) => (callable, site),
                        (_, bound) => (Operand::Slot(bound.unwrap()), span.clone()),
                    };
                    return Ok(self.function(Callee::Named(name), vec![given], span));
                }
                self.expect(",")?;
            }
            self.pipeline()?
        };
        if parenthesized {
            self.expect(")")?;
        }
        self.stream_value(name, callback, bound, input, span)
    }

    /// The step of a stream call. A callback comes with its first token.
    fn stream_value(
        &mut self,
        name: &str,
        callback: Option<(Operand, usize, SourceSpan)>,
        bound: Option<usize>,
        input: Operand,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let input = self.scalar_value(input, &span)?;
        let op = if let Some((callable, start, site)) = callback {
            let mut argument = 0;
            let body = self.lazy_block(|p| {
                let op = if name == "unfoldStream" {
                    StreamOp::State
                } else {
                    StreamOp::Item
                };
                let placeholder = p.scalar(input, ScalarOp::Stream(op), span.clone())?;
                argument = placeholder.slot(span.line)?;
                p.invoke_sum_callback(callable, &[placeholder], start, site)
            })?;
            let region = StreamRegion {
                argument,
                body,
                captures: vec![],
            };
            if name == "unfoldStream" {
                StreamOp::Unfold(region)
            } else {
                StreamOp::Map(region)
            }
        } else if let Some(bound) = bound {
            if name == "takeUpTo" {
                StreamOp::Take(bound)
            } else {
                StreamOp::WordFrequencies(bound)
            }
        } else if name == "cancelStream" {
            StreamOp::Cancel
        } else {
            StreamOp::From
        };
        self.scalar(input, ScalarOp::Stream(op), span)
    }

    fn sum_call(
        &mut self,
        name: &'a str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        if matches!(name, "None" | "none") {
            if flowing.is_some() {
                return Err(format!("line {}: None takes no argument", span.line));
            }
            if self.eat("(") {
                self.expect(")")?;
            }
            return self.scalar(Operand::Slot(0), ScalarOp::Sum(Sum::None), span);
        }
        if matches!(name, "map" | "parMap" | "mapErr" | "tryFold") {
            return self.sum_callback_call(name, flowing, span);
        }
        self.expect("(")?;
        let value = match flowing {
            Some(input) => input,
            None => {
                let start = self.pos;
                let input = self.pipeline()?;
                if self.eat(")") {
                    let given = vec![(input, self.token_span(start))];
                    return Ok(self.function(Callee::Named(name), given, span));
                }
                self.expect(",")?;
                input
            }
        };
        let value = self.scalar_value(value, &span)?;
        let fallback = self.pipeline()?;
        self.expect(")")?;
        self.get_or(value, fallback, span)
    }

    fn sum_callback_call(
        &mut self,
        name: &'a str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        self.expect("(")?;
        let callback_start = self.pos;
        let callback_site = self.token_span(callback_start);
        let callback_name = self.current().0;
        let constructor = !self.names.contains_key(callback_name)
            && self.is_constructor(callback_name)
            && matches!(self.tokens.get(self.pos + 1), Some(("," | ")", _)));
        let callable = if constructor {
            self.pos += 1;
            None
        } else {
            Some(self.actual(name, 0, true)?.0)
        };
        if name == "parMap" && callable.is_some_and(|callback| self.borrows_file(callback)) {
            return Err(format!(
                "line {}: parMap callback cannot capture a scoped file borrow",
                callback_site.line
            ));
        }
        // What is given so far, as the arguments of a function.
        let given = |p: &mut Self, seed: Option<Operand>| {
            let callable = callable.unwrap_or_else(|| {
                p.function(Callee::Named(callback_name), vec![], callback_site.clone())
            });
            let seed = seed.map(|seed| (seed, span.clone()));
            let first = (callable, callback_site.clone());
            let given = std::iter::once(first).chain(seed).collect();
            p.function(Callee::Named(name), given, span.clone())
        };
        let seed = if name == "tryFold" {
            if flowing.is_none() && self.eat(")") {
                return Ok(given(self, None));
            }
            self.expect(",")?;
            let seed = self.pipeline()?;
            Some(self.scalar_value(seed, &span)?)
        } else {
            None
        };
        let input = if let Some(input) = flowing {
            input
        } else {
            if self.eat(")") {
                return Ok(given(self, seed));
            }
            self.expect(",")?;
            self.pipeline()?
        };
        self.expect(")")?;
        let callback = match callable {
            Some(callable) => Callback::Value(callable),
            None => Callback::Constructor(callback_name),
        };
        self.sum_callback_value(
            name,
            (callback, callback_start, callback_site),
            seed,
            input,
            span,
        )
    }

    /// The step of `map`, `parMap`, `mapErr` or `tryFold`. The callback comes
    /// with its first token and its place.
    fn sum_callback_value(
        &mut self,
        name: &str,
        (callback, callback_start, callback_site): (Callback<'a>, usize, SourceSpan),
        seed: Option<Operand>,
        input: Operand,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let input = self.scalar_value(input, &span)?;
        let mut arguments = vec![];
        let body = self.lazy_block(|p| {
            if let Some(seed) = seed {
                arguments.push(p.scalar(seed, ScalarOp::FoldState, span.clone())?);
                arguments.push(p.scalar(input, ScalarOp::FoldItem, span.clone())?);
            } else {
                let item = if matches!(name, "map" | "parMap") {
                    ScalarOp::MapItem
                } else {
                    ScalarOp::MapErrInput
                };
                arguments.push(p.scalar(input, item, span.clone())?);
            }
            match (callback, arguments.as_slice()) {
                (Callback::Value(callable), arguments) => {
                    p.invoke_sum_callback(callable, arguments, callback_start, callback_site)
                }
                (Callback::Constructor(name), &[argument]) => {
                    let ctor = p.linked_types.unwrap().constructors[name].clone();
                    p.construct(ctor, vec![argument], callback_site)
                }
                _ => Err(format!(
                    "line {}: expected a two-argument callback",
                    callback_site.line
                )),
            }
        })?;
        let op = if let Some(seed) = seed {
            ScalarOp::TryFold {
                seed: seed.slot(span.line)?,
                arguments: [arguments[0].slot(span.line)?, arguments[1].slot(span.line)?],
                body,
            }
        } else if matches!(name, "map" | "parMap") {
            ScalarOp::Map {
                item: arguments[0].slot(span.line)?,
                body,
                parallel: name == "parMap",
            }
        } else {
            ScalarOp::MapErr {
                input: arguments[0].slot(span.line)?,
                mapper: body,
            }
        };
        self.scalar(input, op, span)
    }

    fn invoke_sum_callback(
        &mut self,
        callable: Operand,
        args: &[Operand],
        start: usize,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let Operand::Function(index) = callable else {
            return Err(format!(
                "line {}: expected a function as callback",
                site.line
            ));
        };
        let Application {
            callee,
            mut actuals,
            restriction,
            ..
        } = self.functions[index].clone();
        if self.callee_arity(callee) != actuals.len() + args.len() {
            let tuple = args.len() == 1 && self.callee_arity(callee) > actuals.len() + 1;
            return Err(format!(
                "line {}: expected a callback accepting {} arguments{}",
                site.line,
                args.len(),
                if tuple {
                    "; to take one tuple apart, write `((a, b)) ↦ …`"
                } else {
                    ""
                }
            ));
        }
        actuals.extend(args.iter().map(|&arg| (arg, site.clone())));
        let result = self.invoke_callee(callee, actuals, site.clone(), start, restriction)?;
        self.scalar_value(result, &site)
    }

    fn finish_scalar_boundary(
        &mut self,
        start: usize,
        result: Operand,
        span: &SourceSpan,
        outer: bool,
    ) -> Result<Operand, String> {
        let propagates = std::mem::replace(&mut self.scalar_propagates, outer);
        if !propagates {
            return Ok(result);
        }
        let result = self.scalar_value(result, span)?.slot(span.line)?;
        self.scalar(
            Operand::Slot(result),
            ScalarOp::Boundary(Block {
                steps: start..self.graph.nodes.len(),
                result,
            }),
            span.clone(),
        )
    }

    fn propagate(&mut self, value: Operand, postfix: usize) -> Result<Operand, String> {
        self.scalar_propagates = true;
        let propagate = ScalarOp::Sum(Sum::Propagate);
        let value = self.scalar(value, propagate, self.token_span(postfix))?;
        Ok(self.set_droppable(value, vec![]))
    }

    fn lazy_block(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<Operand, String>,
    ) -> Result<Block, String> {
        let line = self.current().1;
        let start = self.graph.nodes.len();
        // A cached helper result from a sibling block may never have run.
        let parent = self.scope;
        self.scope = self.scope_parents.len();
        self.scope_parents.push(parent);
        let result = parse(self);
        self.scope = parent;
        Ok(Block {
            steps: start..self.graph.nodes.len(),
            result: result?.slot(line)?,
        })
    }

    fn repeat_call(
        &mut self,
        kind: Repetition,
        args: &[Actual],
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        if kind == Repetition::LoopDecreasing {
            return self.decreasing_loop(args, site, start);
        }
        let Operand::Function(index) = args[0].0 else {
            return Err(format!(
                "line {}: {} needs a step function",
                site.line,
                kind.name()
            ));
        };
        let mut callback = self.functions[index].clone();
        let has_item = !kind.takes_count();
        let callback_arity = if has_item { 2 } else { 1 };
        if self.callee_arity(callback.callee) != callback.actuals.len() + callback_arity {
            return Err(format!(
                "line {}: {} step must take {callback_arity} remaining argument(s)",
                site.line,
                kind.name()
            ));
        }
        let (seed, input) = if kind.takes_count() {
            let count = self.scalar_value(args[1].0, &args[1].1)?;
            (self.scalar_value(args[2].0, &args[2].1)?, count)
        } else {
            let seed = self.scalar_value(args[1].0, &args[1].1)?;
            let (input, span) = args.last().expect("checked repetition arity");
            (seed, self.scalar_value(*input, span)?)
        };
        let offsets = if kind.segmented() {
            Some(self.scalar_value(args[2].0, &args[2].1)?.slot(site.line)?)
        } else {
            None
        };
        let mut state = None;
        let mut item = None;
        let body = self.lazy_block(|parser| {
            let operand = parser.scalar(seed, ScalarOp::LoopInput { item: false }, site.clone())?;
            state = Some(operand.slot(site.line)?);
            callback.actuals.push((operand, site.clone()));
            if has_item {
                let operand =
                    parser.scalar(input, ScalarOp::LoopInput { item: true }, site.clone())?;
                item = Some(operand.slot(site.line)?);
                callback.actuals.push((operand, site.clone()));
            }
            let result = parser.invoke_callee(
                callback.callee,
                callback.actuals,
                callback.site,
                start,
                callback.restriction,
            )?;
            parser.scalar_value(result, &site)
        })?;
        self.scalar(
            input,
            ScalarOp::Repeat(Repeat {
                kind,
                seed: Some(seed.slot(site.line)?),
                offsets,
                state,
                item,
                size: None,
                body,
            }),
            site,
        )
    }

    fn is_decreasing_loop(&self, callee: Callee<'a>) -> bool {
        matches!(callee, Callee::Named("loopDecreasing"))
            && self.scalars.is_some()
            && !self.defs.contains_key("loopDecreasing")
    }

    /// What to write for `loopDecreasing(step, n)`, the form that it had, or for
    /// `n → loopDecreasing(step)`. `flowing` is the value of a pipeline.
    fn old_decreasing_loop(
        &self,
        callee: Callee<'a>,
        given: &[Actual],
        flowing: Option<&Actual>,
    ) -> Option<String> {
        let (step, n) = match (given, flowing) {
            ([step, n], None) | ([step], Some(n)) => (step, n),
            _ => return None,
        };
        let is_function = |given: &Actual| matches!(given.0, Operand::Function(_));
        if !self.is_decreasing_loop(callee) || !is_function(step) || is_function(n) {
            return None;
        }
        let text = |given: &Actual, other: &str| {
            let words = self.words(&given.1);
            words.unwrap_or_else(|| other.to_owned())
        };
        Some(format!(
            "line {}: loopDecreasing takes the start, the size of a state and the step now; write 'loopDecreasing({}, n ↦ n, {})'",
            step.1.line,
            text(n, "start"),
            text(step, "step"),
        ))
    }

    /// The text of an expression on one line, with the spaces that it has.
    fn words(&self, span: &SourceSpan) -> Option<String> {
        let mut text = String::new();
        let mut end = span.start;
        let inside = |at: usize| {
            let place = &self.token_columns[at];
            self.tokens[at].1 == span.line && span.start <= place.start && place.end <= span.end
        };
        for at in (0..self.tokens.len()).filter(|&at| inside(at)) {
            let place = &self.token_columns[at];
            text += &" ".repeat(place.start.checked_sub(end)?.min(1));
            text += self.tokens[at].0;
            end = place.end;
        }
        (end == span.end && !text.is_empty()).then_some(text)
    }

    /// Whether a declaration or a conversion states the type of this value.
    fn has_stated_type(&self, value: Operand) -> bool {
        let Operand::Slot(slot) = value else {
            return false;
        };
        // The only argument of an entry has no step of its own.
        let Some(node) = slot.checked_sub(1) else {
            return true;
        };
        let Op::Stage(Stage::Array(at)) = &self.graph.nodes[node].op else {
            return false;
        };
        matches!(
            self.scalar_ops.get(*at),
            Some(
                ScalarOp::Argument(_) | ScalarOp::Ascribe(..) | ScalarOp::Unary(Unary::ToRange(..))
            )
        )
    }

    /// What a function of a loop gives for a state.
    fn on_state(
        &mut self,
        mut function: Application<'a>,
        state: Operand,
        site: &SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        function.actuals.push((state, site.clone()));
        let result = self.invoke_callee(
            function.callee,
            function.actuals,
            function.site,
            start,
            function.restriction,
        )?;
        self.scalar_value(result, site)
    }

    /// `loopDecreasing(start, size, step)`. Each round takes the size of its state
    /// and compares it with the round before, and then calls the step. The first
    /// round finds a size below zero, which no state may have.
    fn decreasing_loop(
        &mut self,
        args: &[Actual],
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        let [size, step] = [("size", 1), ("step", 2)].map(|(what, at)| {
            let Operand::Function(index) = args[at].0 else {
                return Err(format!(
                    "line {}: loopDecreasing needs a function for the {what}, as in loopDecreasing(start, size, step)",
                    site.line
                ));
            };
            let function = self.functions[index].clone();
            if self.callee_arity(function.callee) != function.actuals.len() + 1 {
                return Err(format!(
                    "line {}: the {what} of loopDecreasing must take one argument, the state",
                    site.line
                ));
            }
            Ok(function)
        });
        let (size, step) = (size?, step?);
        let mut seed = self.scalar_value(args[0].0, &args[0].1)?;
        if self.has_stated_type(seed) {
            let start = super::composite::scalars::sized::START.into();
            seed = self.scalar(seed, ScalarOp::Ascribe(start, None), site.clone())?;
        }
        let before = self.scalar(
            Operand::Slot(0),
            ScalarOp::literal("1", true)?,
            site.clone(),
        )?;
        let mut slots = (0, 0, 0);
        let body = self.lazy_block(|parser| {
            let mut input =
                |from| parser.scalar(from, ScalarOp::LoopInput { item: false }, site.clone());
            let (state, previous) = (input(seed)?, input(before)?);
            let measure = parser.on_state(size, state, &site, start)?;
            let previous = previous.slot(site.line)?;
            let now = parser.scalar(measure, ScalarOp::Shrinks(previous), site.clone())?;
            slots = (state.slot(site.line)?, previous, now.slot(site.line)?);
            parser.on_state(step, state, &site, start)
        })?;
        let (state, previous, now) = slots;
        self.scalar(
            before,
            ScalarOp::Repeat(Repeat {
                kind: Repetition::LoopDecreasing,
                seed: Some(seed.slot(site.line)?),
                offsets: None,
                state: Some(state),
                item: None,
                size: Some((previous, now)),
                body,
            }),
            site,
        )
    }

    fn for_expression(&mut self, start: usize) -> Result<Operand, String> {
        let site = self.token_span(start);
        if self.scalars.is_none() {
            return Err(self.missing(format!(
                "line {}: for needs an explicit CPU interpreter signature",
                site.line
            )));
        }
        if self.control_suite_depth == 64 {
            return Err(format!("line {}: for nesting is too deep", site.line));
        }
        let indent = self.token_columns[self.row_start(start)].start;
        let name = if self.eat("_") { "_" } else { self.name()? };
        self.expect("in")?;
        let input = self.pipeline()?;
        if self.current().0.is_empty()
            || self.tokens[self.pos - 1].1 == self.current().1
            || self.token_columns[self.pos].start <= indent
        {
            return Err(format!("line {}: for needs an indented body", site.line));
        }
        let mut item = None;
        let saved = self.names.clone();
        let options = self.options.clone();
        self.control_suite_depth += 1;
        let body = self.lazy_block(|parser| {
            let operand = parser.scalar(input, ScalarOp::LoopInput { item: true }, site.clone())?;
            item = Some(operand.slot(site.line)?);
            if name != "_" {
                parser.names.insert(name, operand);
            }
            let result = parser.body_expression(indent)?;
            parser.scalar_value(result, &site)
        });
        self.control_suite_depth -= 1;
        self.names = saved;
        self.options = options;
        self.scalar(
            input,
            ScalarOp::Repeat(Repeat {
                kind: Repetition::For,
                offsets: None,
                seed: None,
                state: None,
                item,
                size: None,
                body: body?,
            }),
            site,
        )
    }

    fn array(&mut self, a: Operand, op: ArrayOp, line: usize) -> Result<Operand, String> {
        let a = a.slot(line)?;
        let i = self.array_ops.len();
        if matches!(op, ArrayOp::Reshape(_)) {
            self.reshape_owners
                .insert(i, self.active.last().unwrap().code.owner());
        }
        self.array_ops.push(op);
        self.check_expansion_nodes(line)?;
        self.graph
            .push(a, Op::Stage(Stage::Array(i)), line)
            .map(Operand::Slot)
    }

    /// An operation on arrays in a function of arrays, or as a step of a scalar
    /// one. An operand in `op` is a slot.
    fn array_step(
        &mut self,
        a: Operand,
        mut op: ArrayOp,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        if self.scalars.is_none() {
            return self.array(a, op, span.line);
        }
        let mut args = vec![self.scalar_value(a, &span)?.slot(span.line)?];
        if let ArrayOp::Matmul(b) | ArrayOp::Contract(_, _, Some(b)) = &mut op {
            args.push(std::mem::replace(b, 1));
        }
        self.scalar(Operand::Slot(0), ScalarOp::ArrayStep(op, args), span)
    }

    fn axis(&mut self) -> Result<usize, String> {
        self.array_natural(AXIS)
    }

    /// The numbers of a stage, as in `sliceAxis 0 1 3` or `sliceAxis(0, 1, 3)`.
    fn stage_numbers<const N: usize>(&mut self, kinds: [&str; N]) -> Result<[usize; N], String> {
        let brackets = self.eat("(");
        let mut numbers = [0; N];
        for (at, (number, kind)) in numbers.iter_mut().zip(kinds).enumerate() {
            if brackets && at > 0 {
                self.expect(",")?;
            }
            *number = self.array_natural(kind)?;
        }
        if brackets {
            self.expect(")")?;
        }
        Ok(numbers)
    }

    /// The shape of `reshape [_, 3]` or `reshape([_, 3])`.
    fn stage_shape(&mut self) -> Result<Vec<String>, String> {
        let line = self.current().1;
        let brackets = self.eat("(");
        self.expect("[")?;
        let mut dims = vec![];
        loop {
            let mut factors = vec![];
            loop {
                let dim = self.current().0;
                if dim == "_" || identifier(dim) {
                    factors.push(dim.to_string());
                } else if let Ok(n) = source::natural(dim) {
                    factors.push(n.to_string());
                } else {
                    return Err(format!("line {line}: expected dimension"));
                }
                self.pos += 1;
                if !self.eat("*") {
                    break;
                }
            }
            dims.push(factors.join("*"));
            if self.eat("]") {
                break;
            }
            self.expect(",")?;
        }
        if brackets {
            self.expect(")")?;
        }
        Ok(dims)
    }

    fn array_natural(&mut self, kind: &str) -> Result<usize, String> {
        let (n, line) = self.current();
        let axis = source::natural(n).map_err(|_| format!("line {line}: expected {kind}"))?;
        self.pos += 1;
        Ok(axis)
    }

    fn int_bound(&mut self) -> Result<i64, String> {
        let negative = self.eat("-") || self.eat("−");
        let (word, line) = self.current();
        let bound = source::signed_int(&format!("{}{word}", if negative { "-" } else { "" }))
            .map_err(|e| format!("line {line}: expected Int bound: {e}"))?;
        self.pos += 1;
        Ok(bound)
    }

    fn range_conversion(&mut self) -> Result<Unary, String> {
        let line = self.current().1;
        let lo = self.int_bound()?;
        self.expect("..")?;
        let hi = self.int_bound()?;
        self.expect("]")?;
        if lo > hi {
            return Err(format!("line {line}: expected Int[lo..hi] with lo ≤ hi"));
        }
        Ok(Unary::ToRange(lo, hi))
    }
    fn current(&self) -> (&'a str, usize) {
        let (word, line) = self.tokens[self.pos];
        (if self.pos < self.limit { word } else { "" }, line)
    }

    fn token_span(&self, pos: usize) -> SourceSpan {
        let columns = &self.token_columns[pos];
        SourceSpan {
            file: None,
            line: self.tokens[pos].1,
            start: columns.start,
            end: columns.end,
        }
    }

    fn observed_span(&self, start: usize, fallback: SourceSpan) -> SourceSpan {
        if self
            .graph
            .observation_origins
            .as_ref()
            .is_some_and(|origins| !origins.bindings_only)
            && start < self.pos
        {
            let mut span = self.token_span(start);
            let end = self.token_span(self.pos - 1);
            if span.line == end.line {
                span.end = end.end;
                return span;
            }
        }
        fallback
    }

    fn expression_span(&self, start: usize) -> SourceSpan {
        let mut span = self.token_span(start);
        if start < self.pos {
            let end = self.token_span(self.pos - 1);
            if span.line == end.line {
                span.end = end.end;
            }
        }
        span
    }

    fn push_at(&mut self, input: Operand, op: Op, span: SourceSpan) -> Result<Operand, String> {
        self.check_expansion_nodes(span.line)?;
        if (self.test.is_some() || self.integration_calls_left.is_some())
            && self.graph.nodes.len() >= crate::testing::MAX_NODES
        {
            return Err(format!(
                "line {}: test graph exceeds its node budget",
                span.line
            ));
        }
        let id = self
            .graph
            .push_at(input.slot(span.line)?, op, span.line, Some(span))?;
        if self.scalars.is_some() {
            let calls = self.call_lines();
            self.graph.nodes[id - 1].helper_depth = calls.len();
            self.graph.nodes[id - 1].call_lines = calls;
        }
        Ok(Operand::Slot(id))
    }

    fn check_expansion_nodes(&self, line: usize) -> Result<(), String> {
        if self.active.len() > 1 && self.graph.nodes.len() >= MAX_EXPANDED_NODES {
            return Err(format!(
                "line {line}: specialization exceeds {MAX_EXPANDED_NODES} graph nodes{}",
                self.most_expanded()
            ));
        }
        Ok(())
    }

    fn eat(&mut self, token: &str) -> bool {
        if self.current().0 != token {
            return false;
        }
        self.pos += 1;
        true
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        let (found, line) = self.current();
        if self.eat(token) {
            Ok(())
        } else {
            Err(self.lost_lambda().unwrap_or_else(|| {
                self.unexpected(
                    found,
                    format!("line {line}: expected {token}, found '{found}'"),
                )
            }))
        }
    }

    /// The syntax problem behind an error on this line, if the line has a `↦`
    /// with no lambda. The syntax tree finds the lambdas, and it drops a
    /// statement that it cannot read.
    fn lost_lambda(&self) -> Option<String> {
        let problem = self.syntax_problem.as_ref()?;
        let row = self.row_start(self.pos);
        let line = self.tokens[row].1;
        let mut lost = 0isize;
        for (at, &(token, _)) in (row..)
            .zip(&self.tokens[row..])
            .take_while(|t| t.1.1 == line)
        {
            lost += isize::from(token == "↦") - isize::from(self.lambda_code.contains_key(&at));
        }
        (lost > 0).then(|| problem.clone())
    }

    fn name(&mut self) -> Result<&'a str, String> {
        let (name, line) = self.current();
        if !identifier(name) {
            if self.pos > 0
                && self.scalars.is_none()
                && name.starts_with(|c: char| c.is_ascii_digit())
            {
                return Err(self.missing(format!(
                    "line {line}: the number {name} needs a function with declared types, such as f(xs: Seq Int) → Int"
                )));
            }
            let message = format!("line {line}: expected a name, found '{name}'");
            // Only the scalar evaluator has list literals.
            return Err(if name == "[" {
                self.missing(message)
            } else {
                message
            });
        }
        self.pos += 1;
        Ok(name)
    }

    fn product(&mut self, product: Product<'a, Operand>) -> Operand {
        let id = self.products.len();
        let codes = match &product {
            Product::Record(fields) => self.static_operands(fields.iter().map(|(_, value)| *value)),
            Product::Tuple(values) => self.static_operands(values.iter().copied()),
        };
        if !codes.is_empty() {
            let code = self.intern_code(StaticCode::Product(codes));
            self.product_codes.insert(id, code);
        }
        self.products.push(product);
        Operand::Product(id)
    }

    fn product_parts(&self, value: Operand) -> Option<Product<'a, Operand>> {
        match value {
            Operand::Product(id) => Some(self.products[id].clone()),
            Operand::Slot(id) if self.test.is_some() => {
                let Op::Test(node) = &self.graph.nodes.get(id.checked_sub(1)?)?.op else {
                    return None;
                };
                let crate::testing::Node::Tuple(items) = node.as_ref() else {
                    return None;
                };
                Some(Product::Tuple(
                    items.iter().copied().map(Operand::Slot).collect(),
                ))
            }
            Operand::Slot(_)
            | Operand::Function(_)
            | Operand::TakeCount(_)
            | Operand::ReadOnly
            | Operand::FileLoan(_) => None,
        }
    }

    fn project(&mut self, value: Operand, key: &str, span: SourceSpan) -> Result<Operand, String> {
        let line = span.line;
        if let Some(parts) = self.product_parts(value) {
            return match parts {
                Product::Record(fields) => fields
                    .into_iter()
                    .find_map(|(label, value)| (label == key).then_some(value)),
                Product::Tuple(values) => source::natural(key)
                    .ok()
                    .and_then(|index| values.get(index).copied()),
            }
            .ok_or_else(|| format!("line {line}: product has no field {key}"));
        }
        if self.scalars.is_some() && (identifier(key) || source::natural(key).is_ok()) {
            return self.scalar(value, ScalarOp::Field(key.into()), span);
        }
        Err(format!("line {line}: projection requires a product"))
    }

    fn interpolate(&mut self, raw: &str, span: SourceSpan) -> Result<Operand, String> {
        let line = span.line;
        let scan = source::scan(raw);
        let source::TextLiteral::Interpolated(parts) = source::lower_text(raw, &scan.tokens[0])?
        else {
            unreachable!("interpolation token")
        };
        // `inline_interpolations` put the tokens of each expression next.
        let mut inner = false;
        let mut lowered = Vec::with_capacity(parts.len());
        for part in parts {
            lowered.push(match part {
                source::TextPart::Text(text) => Interpolation::Text(text),
                source::TextPart::Expression(_) => {
                    inner = true;
                    self.expect("{")?;
                    let site = self.token_span(self.pos);
                    let value = self.pipeline()?;
                    self.expect("}")?;
                    Interpolation::Value(self.scalar_value(value, &site)?.slot(line)?)
                }
            });
        }
        if inner {
            self.expect("\"")?;
        }
        self.scalar(Operand::Slot(0), ScalarOp::Interpolate(lowered), span)
    }

    fn record_fields<T>(
        &mut self,
        mut field: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<Vec<(&'a str, T)>, String> {
        let mut fields = Vec::new();
        while !self.eat("⟩") {
            let line = self.current().1;
            let label = self.name()?;
            if fields.iter().any(|(key, _)| *key == label) {
                return Err(format!("line {line}: duplicate field {label}"));
            }
            self.expect(":")?;
            fields.push((label, field(self)?));
            if self.current().0 != "⟩"
                && !self.eat("∥")
                && self.tokens.get(self.pos + 1).is_none_or(|t| t.0 != ":")
            {
                self.expect("∥")?;
            }
        }
        Ok(fields)
    }

    fn record_update(&mut self, start: usize) -> Result<Operand, String> {
        let span = self.token_span(start);
        let line = span.line;
        if self.scalars.is_none() {
            return Err(format!(
                "line {line}: record update requires a scalar entry signature"
            ));
        }
        let base = self.pipeline()?;
        self.expect("∥")?;
        if self.current().0 == "⟩" {
            return Err(format!(
                "line {line}: record update needs at least one field"
            ));
        }
        let base = self.scalar_value(base, &span)?;
        let fields = self.record_fields(|p| {
            let site = p.token_span(p.pos);
            let value = p.pipeline()?;
            p.scalar_value(value, &site)?.slot(site.line)
        })?;
        let fields = fields
            .into_iter()
            .map(|(label, id)| (label.into(), id))
            .collect();
        self.scalar(
            base,
            ScalarOp::RecordUpdate(fields),
            self.expression_span(start),
        )
    }

    /// Parse something inside the current expression.
    fn nested(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<Operand, String>,
    ) -> Result<Operand, String> {
        if self.nesting >= MAX_NESTING {
            let line = self.current().1;
            return Err(format!(
                "line {line}: expressions are nested more than {MAX_NESTING} deep here; each 'else if' counts as one level"
            ));
        }
        self.nesting += 1;
        let result = parse(self);
        self.nesting -= 1;
        result
    }

    fn atom(&mut self) -> Result<Operand, String> {
        self.nested(Self::any_atom)
    }

    fn any_atom(&mut self) -> Result<Operand, String> {
        let start = self.pos;
        let (name, line) = self.current();
        if self.test.is_some() {
            self.mark_test_coverage(line, false);
        }
        // Keep dispatch frames small: a helper expansion can parse another atom
        // before the current call, its arguments, or its match arm has returned.
        let id = if self.lambda_code.contains_key(&start) {
            return self.closure();
        } else if self.eat("match") {
            self.match_expression(start)?
        } else if self.eat("for") {
            self.for_expression(start)?
        } else if self.eat("if") {
            self.if_atom(start, line)?
        } else if self.test.is_some() && self.test_literal_start(name) {
            self.test_literal()?
        } else if self.scalars.is_some() && self.eat("[") {
            self.collection_atom(start, line)?
        } else if name == "∑" {
            self.indexed_atom(start, line)?
        } else if self.eat("⟨") {
            if source::record_update_starts(
                self.current().0,
                self.tokens.get(self.pos + 1).map_or("", |token| token.0),
            ) {
                self.record_update(start)?
            } else {
                let fields = self.record_fields(Self::pipeline)?;
                self.resource_safe_product(Product::Record(fields), line)?
            }
        } else if self.eat("(") {
            self.group_atom(start, line)?
        } else if let Some(literal) = self.literal_atom(start, name, line)? {
            literal
        } else {
            self.named_atom(start, name, line)?
        };
        self.atom_postfix(start, id)
    }

    fn if_atom(&mut self, start: usize, line: usize) -> Result<Operand, String> {
        if self.scalars.is_none() {
            self.lacks_conditions.set(true);
            return Err(self.missing(format!(
                "line {line}: if needs a scalar entry signature and a scalar Bool condition"
            )));
        }
        let condition = self.pipeline()?;
        self.expect("then")?;
        let blocks = self.starts_statement(start, self.if_blocks);
        let outer = std::mem::replace(&mut self.if_blocks, blocks);
        let line = self.current().1;
        let yes = self.if_arm()?;
        let mut parts = self.dropped_parts(yes.result, line);
        self.expect("else")?;
        let line = self.current().1;
        let no = self.if_arm()?;
        parts.extend(self.dropped_parts(no.result, line));
        self.if_blocks = outer;
        let select = ScalarOp::Select { arms: [yes, no] };
        let value = self.scalar(condition, select, self.token_span(start))?;
        Ok(self.set_droppable(value, parts))
    }

    /// Parse the arm after `then` or `else`: an expression, or an indented
    /// block of statements whose bindings end with the block.
    fn if_arm(&mut self) -> Result<Block, String> {
        let keyword = self.pos - 1;
        let (word, line) = self.tokens[keyword];
        if self.current().0.is_empty() || self.current().1 == line {
            return self.lazy_block(Self::arm_value);
        }
        let span = self.token_span(self.pos);
        let opener = self.row_start(keyword);
        let outer = self.token_columns[opener].start;
        let deeper = span.start > outer;
        let statement = self.binding_head() || self.current().0 == "for";
        if statement && !deeper {
            return Err(format!(
                "line {}: expected an indented block after '{word}'",
                span.line
            ));
        }
        let refused = || {
            format!(
                "line {}: a block after '{word}' needs an if that starts its statement; bind the if to a name first",
                span.line
            )
        };
        if statement && !self.if_blocks {
            return Err(refused());
        }
        if !statement && !(deeper && self.if_blocks && self.several_statements(outer)) {
            // One expression, which can continue on lines left of its start.
            let arm = self.lazy_block(Self::arm_value)?;
            let (next, row) = self.current();
            let found = self.token_columns[self.pos].start;
            // The body of a `for` follows an `if` in its header.
            if deeper
                && self.tokens[opener].0 != "for"
                && self.starts_later_line()
                && found > outer
                && starts_statement(next)
            {
                return Err(if found == span.start {
                    refused()
                } else {
                    misplaced(row)
                });
            }
            return Ok(arm);
        }
        let end = self.block_end(span.start, outer);
        let names = self.names.clone();
        let options = self.options.clone();
        let arm = self.lazy_block(|parser| {
            parser.until(end, |parser| {
                let value = parser.body_expression(outer)?;
                parser.scalar_value(value, &span)
            })
        });
        self.names = names;
        self.options = options;
        let arm = arm?;
        // This line would apply to the whole `if`, but an arm that is one
        // expression would take it as part of that expression.
        let (next, line) = self.current();
        if continues(next) {
            return Err(format!(
                "line {line}: '{next}' cannot continue an if that ends with a block; bind the if to a name first"
            ));
        }
        Ok(arm)
    }

    /// The arms of an `if` meet in one value, so build a record or tuple.
    fn arm_value(&mut self) -> Result<Operand, String> {
        let span = self.token_span(self.pos);
        match self.pipeline()? {
            value @ Operand::Product(_) => self.scalar_value(value, &span),
            value => Ok(value),
        }
    }

    /// Whether the `if` at `at` starts a statement or an arm, so that its own
    /// arms can be blocks. `outer` says so for the `if` around it.
    fn starts_statement(&self, at: usize, outer: bool) -> bool {
        let Some(&(before, line)) = at.checked_sub(1).and_then(|at| self.tokens.get(at)) else {
            return true;
        };
        match before {
            "then" | "else" => outer,
            "" | "←" | "→" => true,
            _ if line == self.tokens[at].1 || crate::syntax_tree::infix(before).is_some() => false,
            _ => !self.in_brackets(at),
        }
    }

    /// Whether a bracket is open at `at` in the current definition.
    fn in_brackets(&self, at: usize) -> bool {
        let mut closed = 0usize;
        for &(token, _) in self.tokens[..at].iter().rev() {
            match token {
                "" => break,
                ")" | "]" | "⟩" => closed += 1,
                "(" | "[" | "⟨" if closed == 0 => return true,
                "(" | "[" | "⟨" => closed -= 1,
                _ => {}
            }
        }
        false
    }

    /// Whether a later line of the block that starts here starts a statement,
    /// so it stands at the same column and does not continue the line before.
    fn several_statements(&self, outer: usize) -> bool {
        let column = self.token_columns[self.pos].start;
        let mut depth = 0usize;
        for at in self.pos..self.block_end(column, outer) {
            let (token, line) = self.tokens[at];
            let (before, row) = self.tokens[at - 1];
            if at > self.pos
                && depth == 0
                && line > row
                && self.token_columns[at].start == column
                && starts_statement(token)
                && crate::syntax_tree::infix(before).is_none()
            {
                return true;
            }
            match token {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        false
    }

    /// The end of the block that starts here, outside brackets: the first line
    /// not right of `outer`, or left of the block and part of what is around it.
    fn block_end(&self, column: usize, outer: usize) -> usize {
        let limit = self.limit.min(self.tokens.len());
        let mut depth = 0usize;
        let mut line = self.current().1;
        for at in self.pos..limit {
            let (token, row) = self.tokens[at];
            let start = self.token_columns[at].start;
            let ends = start <= outer || start < column && !starts_statement(token);
            if token.is_empty() || depth == 0 && row > line && ends {
                return at;
            }
            line = row;
            match token {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        limit
    }

    fn collection_atom(&mut self, start: usize, line: usize) -> Result<Operand, String> {
        let mut elements = Vec::new();
        while !self.eat("]") {
            let item = self.pipeline()?;
            elements.push(
                self.scalar_value(item, &self.token_span(start))?
                    .slot(line)?,
            );
            if !self.eat(",") {
                self.expect("]")?;
                break;
            }
        }
        self.scalar(
            Operand::Slot(0),
            ScalarOp::Collection(elements),
            self.token_span(start),
        )
    }

    fn literal_atom(
        &mut self,
        start: usize,
        name: &str,
        line: usize,
    ) -> Result<Option<Operand>, String> {
        let numeric = |word: &str| word.starts_with(|c: char| c.is_ascii_digit());
        let literal = if self.scalars.is_some() && name.starts_with("f\"") {
            self.pos += 1;
            self.interpolate(name, self.token_span(start))?
        } else if self.scalars.is_some() && (name.starts_with('\'') || source::fixed_text(name)) {
            self.pos += 1;
            let literal = ScalarOp::text_literal(name).map_err(|e| format!("line {line}: {e}"))?;
            self.scalar(Operand::Slot(0), literal, self.token_span(start))?
        } else if self.scalars.is_some()
            && (numeric(name)
                || (matches!(name, "-" | "−")
                    && self.tokens.get(start + 1).is_some_and(|t| numeric(t.0))
                    && self.tokens.get(start + 2).is_none_or(|t| t.0 != "²")))
        {
            let negative = self.eat("-") || self.eat("−");
            let word = self.current().0;
            self.pos += 1;
            let literal =
                ScalarOp::literal(word, negative).map_err(|e| format!("line {line}: {e}"))?;
            self.scalar(Operand::Slot(0), literal, self.token_span(start))?
        } else if self.scalars.is_some() && matches!(name, "true" | "false") {
            self.pos += 1;
            self.scalar(
                Operand::Slot(0),
                ScalarOp::boolean(name == "true"),
                self.token_span(start),
            )?
        } else if self.arrays.is_some()
            && (matches!(name, "-" | "−") || name.starts_with(|c: char| c.is_ascii_digit()))
        {
            let negative = self.eat("-") || self.eat("−");
            let word = self.current().0;
            // An Int is exact also between floats: see `arrays::integers`.
            let op = if self.array_int || source::int_literal(word) {
                let spelling = if negative {
                    format!("-{word}")
                } else {
                    word.to_owned()
                };
                source::signed_int(&spelling).map(|x| ArrayOp::IntLiteral((x, negative)))
            } else {
                source::real(word, negative).map(ArrayOp::Literal)
            }
            .map_err(|e| format!("line {line}: {e}"))?;
            self.pos += 1;
            self.array(Operand::Slot(0), op, line)?
        } else {
            return Ok(None);
        };
        Ok(Some(literal))
    }

    fn indexed_atom(&mut self, start: usize, line: usize) -> Result<Operand, String> {
        let (input, transform, reduction) =
            crate::indexed::parser::embedded(&self.tokens, &mut self.pos)
                .map_err(|e| format!("line {line}: {e}"))?;
        if !self.composite && (transform.is_some() || !reduction.is_distance()) {
            return Err(format!(
                "line {line}: indexed operations require a composite plan"
            ));
        }
        let &src = self
            .names
            .get(input)
            .ok_or_else(|| format!("line {line}: unknown vector {input}"))?;
        let src = src.slot(line)?;
        let src = if let Some(map) = transform {
            let op = if map == "abs" { Op::Abs } else { Op::Sign };
            if let Some(i) = self
                .graph
                .nodes
                .iter()
                .position(|n| n.source == src && n.op == op)
            {
                i + 1
            } else {
                self.graph.push(src, op, line)?
            }
        } else {
            src
        };
        self.push_at(
            Operand::Slot(src),
            Op::Indexed(Box::new(reduction)),
            self.observed_span(start, self.token_span(start)),
        )
    }

    fn group_atom(&mut self, start: usize, line: usize) -> Result<Operand, String> {
        if self.eat(")") {
            if self.scalars.is_some() {
                self.scalar(Operand::Slot(0), ScalarOp::unit(), self.token_span(start))
            } else if self.test.is_some() {
                self.test_node(crate::testing::Node::Tuple(vec![]), self.token_span(start))
            } else {
                Ok(self.product(Product::Tuple(vec![])))
            }
        } else {
            let first = self.pipeline()?;
            if self.eat(",") {
                let mut values = vec![first];
                while !self.eat(")") {
                    values.push(self.pipeline()?);
                    if !self.eat(",") {
                        self.expect(")")?;
                        break;
                    }
                }
                if self.test.is_some() {
                    let slots = values
                        .into_iter()
                        .map(|value| value.slot(line))
                        .collect::<Result<_, _>>()?;
                    self.test_node(crate::testing::Node::Tuple(slots), self.token_span(start))
                } else {
                    self.resource_safe_product(Product::Tuple(values), line)
                }
            } else {
                let parts = match (first, &self.droppable) {
                    (Operand::Slot(slot), Some(last)) if (last.0, last.1) == (self.pos, slot) => {
                        Some(last.2.clone())
                    }
                    _ => None,
                };
                self.expect(")")?;
                Ok(match parts {
                    Some(parts) => self.set_droppable(first, parts),
                    None => first,
                })
            }
        }
    }

    fn named_atom(&mut self, start: usize, name: &'a str, line: usize) -> Result<Operand, String> {
        self.name()?;
        let id = if let Some(&id) = self.names.get(name) {
            if let Operand::Function(index) = id
                && ((self.on_callee_line() && self.current().0 == "(") || self.starts_argument())
            {
                let function = self.functions[index].clone();
                self.application(
                    function.callee,
                    function.actuals,
                    None,
                    start,
                    function.restriction,
                )?
            } else {
                id
            }
        } else if self.scalars.is_some() && name == "toInt" && self.eat("[") {
            let op = self.range_conversion()?;
            self.expect("(")?;
            let input = self.pipeline()?;
            self.expect(")")?;
            self.scalar(input, ScalarOp::Unary(op), self.token_span(start))?
        } else if self.scalars.is_some() && matches!(name, "quotient" | "quotientResult") {
            match self.leading_arguments(name, start)? {
                Leading::Partial(function) => function,
                Leading::All(args) => self.quotient_call(name, args, self.token_span(start))?,
            }
        } else if !self.defs.contains_key(name)
            && let Some(hint) = crate::modules::removed(name)
        {
            return Err(format!("line {line}: unknown name '{name}'{hint}"));
        } else if self.arrays.is_some() && name == "causalSoftmax" && self.eat("(") {
            let x = self.pipeline()?;
            self.expect(")")?;
            self.array(x, ArrayOp::Causal, line)?
        } else if self.arrays.is_some() && name == "attention" && self.eat("(") {
            let q = self.pipeline()?;
            self.expect(",")?;
            let k = self.pipeline()?;
            self.expect(",")?;
            let v = self.pipeline()?;
            self.expect(")")?;
            self.array(q, ArrayOp::Attention(k.slot(line)?, v.slot(line)?), line)?
        } else if (self.arrays.is_some()
            || self.scalars.is_some()
                && !self.names.contains_key(name)
                && !self.defs.contains_key(name))
            && name == "einsum"
            && self.eat("[")
        {
            let mut labels = vec![self.name()?.to_owned()];
            if self.eat(",") {
                labels.push(self.name()?.to_owned());
            }
            self.expect("→")?;
            let output = if self.eat("]") {
                String::new()
            } else {
                let s = self.name()?.to_owned();
                self.expect("]")?;
                s
            };
            if !labels
                .iter()
                .chain([&output])
                .all(|s| s.bytes().all(|b| b.is_ascii_alphabetic()))
            {
                return Err(format!("line {line}: einsum labels must be ASCII letters"));
            }
            self.expect("(")?;
            let a = self.pipeline()?;
            let b = if labels.len() == 2 {
                self.expect(",")?;
                Some(self.pipeline()?.slot(line)?)
            } else {
                None
            };
            self.expect(")")?;
            let span = self.token_span(start);
            self.array_step(a, ArrayOp::Contract(labels, output, b), span)?
        } else if self.composite && name == "pair" && !self.defs.contains_key(name) {
            self.expect("(")?;
            let first = self.pipeline()?;
            self.expect(",")?;
            let second = self.pipeline()?;
            self.expect(")")?;
            self.resource_safe_product(
                Product::Record(vec![("first", first), ("second", second)]),
                line,
            )?
        } else if self.composite
            && self.scalars.is_none()
            && name == "getOr"
            && !self.defs.contains_key(name)
        {
            self.expect("(")?;
            let var = self.name()?;
            let opt = *self
                .options
                .get(var)
                .ok_or_else(|| format!("line {line}: expected Option binding"))?;
            self.expect(",")?;
            let fallback = self.pipeline()?.slot(line)?;
            self.expect(")")?;
            if let Some(value) = opt
                && self.graph.ty(value) != self.graph.ty(fallback)
            {
                return Err(format!("line {line}: incompatible Option fallback"));
            }
            Operand::Slot(opt.unwrap_or(fallback))
        } else if name == "ReadOnly" && self.scalars.is_some() && !self.defs.contains_key(name) {
            Operand::ReadOnly
        } else if self.test.is_some() && self.test_callable(name) {
            self.test_atom_call(name, self.token_span(start))?
        } else if self.is_constructor(name) {
            self.constructor_call(name, None, self.token_span(start))?
        } else if self.is_special_sum_call(name) {
            self.sum_call(name, None, self.token_span(start))?
        } else if self.is_stream_call(name) {
            self.stream_call(name, None, self.token_span(start))?
        } else if self.arity(name).is_some() {
            self.application(Callee::Named(name), vec![], None, start, None)?
        } else if let Some(value) = self.to_f64(name, start)? {
            value
        } else if let Some(problem) = self.lost_lambda() {
            return Err(problem);
        } else {
            return Err(match crate::modules::std_alternative(name) {
                Some(hint) => format!("line {line}: {hint}"),
                None => self.missing(format!("line {line}: unknown binding {name}")),
            });
        };
        Ok(id)
    }

    fn atom_postfix(&mut self, start: usize, mut id: Operand) -> Result<Operand, String> {
        loop {
            let postfix = self.pos;
            if let Operand::Function(index) = id
                && self.on_callee_line()
                && self.current().0 == "("
            {
                let function = self.functions[index].clone();
                id = self.application(
                    function.callee,
                    function.actuals,
                    None,
                    start,
                    function.restriction,
                )?;
                continue;
            }
            if self.scalars.is_some() && self.eat("?") {
                id = self.propagate(id, postfix)?;
                continue;
            }
            // A list that starts a line is a value of its own.
            if self.scalars.is_some() && self.on_callee_line() && self.eat("[") {
                let span = self.token_span(postfix);
                let index = self.pipeline()?.slot(span.line)?;
                self.expect("]")?;
                id = self.scalar(id, ScalarOp::Text(TextOp::Index, [Some(index), None]), span)?;
                continue;
            }
            if !self.eat(".") {
                break;
            }
            let key = self.current().0;
            id = self.project(id, key, self.token_span(postfix))?;
            self.pos += 1;
        }
        while self.current().0 == "²" {
            let span = self.token_span(self.pos);
            self.pos += 1;
            id = self.push_at(
                id,
                Op::Binary(Binary::Mul, id.slot(span.line)?),
                self.observed_span(start, span),
            )?;
        }
        Ok(id)
    }

    fn arithmetic(&mut self, min: u8) -> Result<Operand, String> {
        let start = self.pos;
        let unary_minus = self.scalars.is_some()
            && matches!(self.current().0, "-" | "−")
            && (!self
                .tokens
                .get(start + 1)
                .is_some_and(|t| t.0.starts_with(|c: char| c.is_ascii_digit()))
                || self.tokens.get(start + 2).is_some_and(|t| t.0 == "²"));
        let mut id = if unary_minus {
            self.pos += 1;
            let arg = self.nested(|parser| parser.arithmetic(3))?;
            self.scalar(arg, ScalarOp::Unary(Unary::Neg), self.token_span(start))?
        } else {
            self.atom()?
        };
        loop {
            let (token, line) = self.current();
            if self.arrays.or(self.scalars).is_some() && token == "@" && min <= 2 {
                let span = self.token_span(self.pos);
                self.pos += 1;
                let b = self.arithmetic(3)?.slot(line)?;
                id = self.array_step(id, ArrayOp::Matmul(b), span)?;
                continue;
            }
            let (op, prec) = match token {
                "+" => (Binary::Add, 1),
                "-" | "−" => (Binary::Sub, 1),
                "*" | "×" => (Binary::Mul, 2),
                "/" | "÷" => (Binary::Div, 2),
                _ => break,
            };
            if prec < min || matches!(token, "-" | "−") && self.minus_starts_statement() {
                break;
            }
            let span = self.token_span(self.pos);
            self.pos += 1;
            let rhs = self.arithmetic(prec + 1)?.slot(line)?;
            id = if self.arrays.is_some() && matches!(op, Binary::Div) {
                self.array(id, ArrayOp::Binary("/", rhs), line)?
            } else {
                self.push_at(id, Op::Binary(op, rhs), self.observed_span(start, span))?
            };
        }
        Ok(id)
    }

    /// Whether a minus is the first word below a complete `name ← value`, in
    /// the same column. It negates the next statement's value there, and does
    /// not subtract from the binding.
    fn minus_starts_statement(&self) -> bool {
        let column = self.token_columns[self.pos].start;
        if self.row_start(self.pos) != self.pos {
            return false;
        }
        let mut depth = 0i32;
        let mut binds = false;
        let mut at = self.pos;
        while at > 0 && !self.tokens[at - 1].0.is_empty() {
            at -= 1;
            match self.tokens[at].0 {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth -= 1,
                _ => {}
            }
            // An open bracket still contains this line.
            if depth > 0 {
                return false;
            }
            binds |= depth == 0 && self.tokens[at].0 == "←";
            if self.row_start(at) == at {
                if self.token_columns[at].start <= column {
                    return binds && self.token_columns[at].start == column;
                }
                binds = false;
            }
        }
        false
    }

    fn comparison_link(&mut self, lhs: Operand) -> Result<(Operand, Operand), String> {
        let token = self.current().0;
        let span = self.token_span(self.pos);
        self.pos += 1;
        let comparison_value = |parser: &mut Self, value| {
            if ScalarOp::is_equality(token)
                && (matches!(value, Operand::Function(_))
                    || matches!(value, Operand::Product(id) if parser.product_codes.contains_key(&id)))
            {
                return Err(format!(
                    "line {}: equality (Eq) does not accept functions",
                    span.line
                ));
            }
            parser.scalar_value(value, &span)
        };
        let lhs = comparison_value(self, lhs)?;
        let rhs = self.arithmetic(1)?;
        let rhs = comparison_value(self, rhs)?;
        let compare = ScalarOp::comparison(token, rhs.slot(span.line)?).unwrap();
        Ok((self.scalar(lhs, compare, span)?, rhs))
    }

    fn comparisons(&mut self) -> Result<Operand, String> {
        let lhs = self.arithmetic(1)?;
        let comparison = |token| ScalarOp::comparison(token, 0).is_some();
        if !comparison(self.current().0) {
            return Ok(lhs);
        }
        let span = self.token_span(self.pos);
        let (first, mut previous) = self.comparison_link(lhs)?;
        let mut links = vec![];
        while comparison(self.current().0) {
            links.push(self.lazy_block(|parser| {
                let (test, rhs) = parser.comparison_link(previous)?;
                previous = rhs;
                Ok(test)
            })?);
        }
        if links.is_empty() {
            Ok(first)
        } else {
            self.scalar(first, ScalarOp::Chain(links), span)
        }
    }

    fn logic(&mut self, min: u8) -> Result<Operand, String> {
        let mut lhs = self.comparisons()?;
        loop {
            let (and, prec) = match self.current().0 {
                "or" | "∨" | "||" => (false, 1),
                "and" | "∧" | "&&" => (true, 2),
                _ => break,
            };
            if prec < min {
                break;
            }
            let span = self.token_span(self.pos);
            self.pos += 1;
            let rhs = self.lazy_block(|parser| parser.logic(prec + 1))?;
            lhs = self.scalar(lhs, ScalarOp::Logical { rhs, and }, span)?;
        }
        Ok(lhs)
    }

    fn pipeline(&mut self) -> Result<Operand, String> {
        let input_start = self.pos;
        let mut id = if self.scalars.is_some() {
            self.logic(1)?
        } else {
            self.arithmetic(1)?
        };
        loop {
            let postfix = self.pos;
            if self.scalars.is_some() && self.eat("?") {
                id = self.propagate(id, postfix)?;
                continue;
            }
            if !self.eat("→") {
                break;
            }
            let start = self.pos;
            let line = self.current().1;
            if self.current().0 == "(" || self.lambda_code.contains_key(&start) {
                let Operand::Function(index) = self.atom()? else {
                    return Err(format!("line {line}: pipeline stage is not a function"));
                };
                let function = self.functions[index].clone();
                let input = (id, self.flowing_span(input_start, start));
                id = self.application(
                    function.callee,
                    function.actuals,
                    Some(input),
                    start,
                    function.restriction,
                )?;
                continue;
            }
            let op = match self.name()? {
                name if self.names.contains_key(name) || self.defs.contains_key(name) => {
                    id = self.apply_stage(name, id, start, input_start)?;
                    continue;
                }
                name if self.is_constructor(name) => {
                    id = self.constructor_call(name, Some(id), self.token_span(start))?;
                    continue;
                }
                name if self.is_special_sum_call(name) => {
                    id = self.sum_call(name, Some(id), self.token_span(start))?;
                    continue;
                }
                name if self.is_stream_call(name) => {
                    id = self.stream_call(name, Some(id), self.token_span(start))?;
                    continue;
                }
                "toInt" if self.scalars.is_some() && self.eat("[") => {
                    let op = self.range_conversion()?;
                    id = self.scalar(id, ScalarOp::Unary(op), self.token_span(start))?;
                    continue;
                }
                name @ ("softmax" | "layerNorm" | "transpose" | "swapAxes" | "sumAxis"
                | "sliceAxis" | "compact" | "reshape" | "flatten")
                    if self.arrays.or(self.scalars).is_some() =>
                {
                    let op = match name {
                        "transpose" => ArrayOp::Transpose,
                        "compact" => ArrayOp::Compact,
                        "flatten" => ArrayOp::Flatten,
                        "reshape" => ArrayOp::Reshape(self.stage_shape()?),
                        "swapAxes" => {
                            let [a, b] = self.stage_numbers([AXIS; 2])?;
                            ArrayOp::Swap(a, b)
                        }
                        "sliceAxis" => {
                            let kinds = [AXIS, "slice start", "slice end"];
                            let [axis, start, end] = self.stage_numbers(kinds)?;
                            ArrayOp::Slice(axis, start, end)
                        }
                        name => {
                            let [axis] = self.stage_numbers([AXIS])?;
                            match name {
                                "softmax" => ArrayOp::Normalize(axis, false),
                                "layerNorm" => ArrayOp::Normalize(axis, true),
                                _ => ArrayOp::Reduce(axis),
                            }
                        }
                    };
                    id = self.array_step(id, op, self.token_span(start))?;
                    continue;
                }
                name @ ("exp" | "sqrt") if self.arrays.is_some() => {
                    let op = match name {
                        "exp" => ArrayOp::Unary("exp"),
                        _ => ArrayOp::Unary("sqrt"),
                    };
                    id = self.array(id, op, line)?;
                    continue;
                }
                "abs" if self.composite => Op::Abs,
                "sign" if self.composite => Op::Sign,
                name if self.composite
                    && crate::composite::stages::Stage::parse(name, 1).is_some() =>
                {
                    let mut k = 1;
                    if name != "scanSum" {
                        let brackets = self.eat("(");
                        k = source::natural(self.current().0)
                            .ok()
                            .filter(|&n| n > 0)
                            .ok_or_else(|| {
                                format!("line {line}: {name} expects a positive width")
                            })?;
                        self.pos += 1;
                        if brackets {
                            self.expect(")")?;
                        }
                    }
                    Op::Stage(crate::composite::stages::Stage::parse(name, k).unwrap())
                }
                "keysByCount" => {
                    self.expect("(")?;
                    let descending = self.eat("desc");
                    if !descending {
                        self.expect("asc")?;
                    }
                    self.expect(")")?;
                    Op::KeysByCount { descending }
                }
                "selectRank" if !self.composite => {
                    self.expect("(")?;
                    let p = self.axis()?;
                    self.expect("/")?;
                    let q = self.axis()?;
                    self.expect(",")?;
                    let upper = self.eat("upper");
                    if !upper {
                        self.expect("lower")?;
                    }
                    self.expect(")")?;
                    Op::SelectRank(crate::quantile::Rank::new(p, q, upper)?)
                }
                stage => {
                    id = self.apply_stage(stage, id, start, input_start)?;
                    continue;
                }
            };
            id = self.push_at(id, op, self.observed_span(start, self.token_span(start)))?;
        }
        Ok(id)
    }

    fn flowing_span(&self, input_start: usize, stage_start: usize) -> SourceSpan {
        let mut span = self.token_span(input_start);
        let end = self.token_span(stage_start - 2);
        if span.line == end.line {
            span.end = end.end;
        }
        span
    }

    fn apply_stage(
        &mut self,
        name: &'a str,
        input: Operand,
        start: usize,
        input_start: usize,
    ) -> Result<Operand, String> {
        let stage = self.token_span(start);
        let (callee, actuals, restriction) = match self.names.get(name) {
            Some(&Operand::Function(index)) => {
                let function = self.functions[index].clone();
                (function.callee, function.actuals, function.restriction)
            }
            Some(_) => return Err(format!("line {}: {name} is not a function", stage.line)),
            None if self.test.is_some()
                && self.test_callable(name)
                && primitive(name).is_none() =>
            {
                return self.test_call(name, vec![input], stage);
            }
            None if self.arity(name).is_some() => (Callee::Named(name), vec![], None),
            None if name == "sqrt" && self.arrays.is_none() => {
                return Err(format!(
                    "line {}: sqrt requires an F32 or F64 array entry signature",
                    stage.line
                ));
            }
            None => {
                return Err(self.missing(format!("line {}: unknown stage {name}", stage.line)));
            }
        };
        let span = self.flowing_span(input_start, start);
        self.application(callee, actuals, Some((input, span)), start, restriction)
    }

    fn invoke(
        &mut self,
        name: &'a str,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        if self.array_parameters.contains_key(name) {
            return self.invoke_array_helper(name, args, site);
        }
        let site = self.observed_span(start, self.token_span(start));
        if let Some(function) = self
            .linked_types
            .and_then(|linked| linked.recursive.get(name))
        {
            return self.call_function(name, function.callee(), args, site);
        }
        if let Some(function) = self.called.and_then(|called| called.functions.get(name)) {
            return self.call_once(name, function, args, site);
        }
        if self.defs.contains_key(name) {
            return self.expand(name, args, site);
        }
        if self.is_constructor(name) {
            let ctor = self.linked_types.unwrap().constructors[name].clone();
            return self.construct(ctor, args.into_iter().map(|arg| arg.0).collect(), site);
        }
        if self.is_special(name) {
            return self.invoke_special(name, args, site, start);
        }
        if self.arrays.is_some() && matches!(name, "map" | "mapRows") {
            return self.map_array(name, args, site, start);
        }
        if self.arrays.or(self.scalars).is_some() {
            let op = match name {
                "exp" => Some(ArrayOp::Unary("exp")),
                "transpose" => Some(ArrayOp::Transpose),
                _ => None,
            };
            if let Some(op) = op {
                return self.array_step(args[0].0, op, site);
            }
        }
        if self.arrays.is_some() {
            match name {
                "abs" => return self.push_at(args[0].0, Op::Abs, site),
                "sign" => return self.push_at(args[0].0, Op::Sign, site),
                "sqrt" => return self.array(args[0].0, ArrayOp::Unary("sqrt"), site.line),
                _ => {}
            }
        }
        if let Some(&op) = self.hosts.and_then(|hosts| hosts.get(name)) {
            if let HostOp::Task(op) = op {
                return self.task_call(op, args, site, start);
            }
            if let HostOp::Channel(op) = op {
                let first = self.scalar_value(args[0].0, &site)?;
                let second = args
                    .get(1)
                    .map(|(value, span)| self.scalar_value(*value, span)?.slot(span.line))
                    .transpose()?;
                return self.scalar(first, ScalarOp::Channel(op, second), site);
            }
            if matches!(op, HostOp::WithFile | HostOp::ReadUpTo | HostOp::StreamFile) {
                return self.scoped_file_call(op, args, site, start);
            }
            // Application has already evaluated explicit arguments in order
            // and placed the flowing operand last. Zero-argument operations
            // use the graph's root slot without consuming it as an argument.
            let mut args = args.into_iter();
            let first = args.next().map_or(Operand::Slot(0), |(arg, _)| arg);
            let mut extra = [None; 2];
            for (slot, (arg, span)) in extra.iter_mut().zip(args) {
                *slot = Some(arg.slot(span.line)?);
            }
            return self.scalar(first, ScalarOp::Host(op, extra), site);
        }
        if let Some(call) = self.linked_types.and_then(|linked| linked.arrays.get(name)) {
            let operands = args
                .into_iter()
                .enumerate()
                .map(|(at, (arg, span))| {
                    let slot = self.scalar_value(arg, &span)?.slot(span.line)?;
                    // The helper checks shapes only when it runs, and takes no Seq.
                    // The type of its parameter says that this one is an array.
                    let read = call.vector(at).filter(|_| self.is_map(slot));
                    let Some(ty) = read else {
                        return Ok(slot);
                    };
                    let ascribed = ScalarOp::Ascribe(ty, None);
                    self.scalar(Operand::Slot(slot), ascribed, span.clone())?
                        .slot(span.line)
                })
                .collect::<Result<_, String>>()?;
            return self.scalar(
                Operand::Slot(0),
                ScalarOp::ArrayCall(call.clone(), operands),
                site,
            );
        }
        if self.scalars.is_some() {
            if name == "parSum" {
                let value = self.scalar_value(args[0].0, &site)?;
                return self.scalar(value, ScalarOp::ParSum, site);
            }
            if let Some(op) = Sum::unary(name) {
                let value = self.scalar_value(args[0].0, &site)?;
                return self.scalar(value, ScalarOp::Sum(op), site);
            }
            if let Some(kind) = Repetition::named(name) {
                return self.repeat_call(kind, &args, site, start);
            }
            if matches!(name, "Continue" | "Stop") {
                let state = self.scalar_value(args[0].0, &site)?;
                return self.scalar(
                    state,
                    ScalarOp::Transition {
                        stop: name == "Stop",
                    },
                    site,
                );
            }
            if let Some(op) = TextOp::named(name) {
                if matches!(op, TextOp::Filter | TextOp::SortBy)
                    && matches!(args[0].0, Operand::Function(_))
                {
                    return self.select_by(op, args, site, start);
                }
                let mut operands = args
                    .into_iter()
                    .map(|(arg, span)| self.scalar_value(arg, &span)?.slot(span.line))
                    .collect::<Result<Vec<_>, String>>()?;
                let input = Operand::Slot(operands.pop().expect("text operation has an input"));
                let extras = [operands.first().copied(), operands.get(1).copied()];
                return self.scalar(input, ScalarOp::Text(op, extras), site);
            }
            if let Some(op) = Unary::named(name) {
                return self.scalar(args[0].0, ScalarOp::Unary(op), site);
            }
        }
        if name == "take" {
            let Operand::TakeCount(count) = args[0].0 else {
                unreachable!("take count is parsed before invocation");
            };
            return self.push_at(args[1].0, Op::Take(count), site);
        }
        if name == "floatItems" {
            let input = args[0].0;
            return if self.scalars.is_some() {
                let one = ScalarOp::literal("1", false)?;
                let one = self.scalar(Operand::Slot(0), one, site.clone())?.slot(site.line)?;
                self.push_at(input, Op::Binary(Binary::Div, one), site)
            } else if self.arrays.is_some() || self.graph.ty(input.slot(site.line)?) == crate::Ty::Reals {
                Ok(input)
            } else {
                self.push_at(input, Op::ToF64, site)
            };
        }
        if name == "vectorOnly" {
            let input = args[0].0;
            self.vector_uses.push(VectorUse {
                slot: input.slot(site.line)?,
                node: self.graph.nodes.len(),
                line: site.line,
                calls: self.call_lines(),
            });
            return Ok(input);
        }
        self.push_at(
            args[0].0,
            primitive(name).expect("resolved primitive"),
            site,
        )
    }

    /// `filter(keep, xs)` calls `keep` on each item to make the mask, and
    /// `sortBy(key, xs)` calls `key` on each item to make the keys.
    fn select_by(
        &mut self,
        op: TextOp,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        let [(keep, at), (items, items_at)]: [Actual; 2] =
            args.try_into().ok().expect("two arguments");
        let items = self.scalar_value(items, &items_at)?;
        let mut item = Operand::Slot(0);
        let body = self.lazy_block(|p| {
            item = p.scalar(items, ScalarOp::MapItem, at.clone())?;
            p.invoke_sum_callback(keep, &[item], start, at.clone())
        })?;
        let map = ScalarOp::Map {
            item: item.slot(at.line)?,
            body,
            parallel: false,
        };
        let made = self.scalar(items, map, at)?.slot(site.line)?;
        self.scalar(items, ScalarOp::Text(op, [Some(made), None]), site)
    }

    fn task_call(
        &mut self,
        op: TaskOp,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        if op.group() {
            return self.task_group(op, args, site, start);
        }
        if op.pairs() {
            return self.task_pair(op, args, site, start);
        }
        let input = match op {
            TaskOp::Scope | TaskOp::Yield | TaskOp::RequestStop => Operand::Slot(0),
            TaskOp::Spawn => self.scalar_value(args[1].0, &site)?,
            TaskOp::Join | TaskOp::Cancel => self.scalar_value(args[0].0, &site)?,
            _ => unreachable!("group task lowered separately"),
        };
        let block = if matches!(op, TaskOp::Scope | TaskOp::Spawn) {
            let (callback, callback_site) = args[0].clone();
            if matches!(op, TaskOp::Spawn) && self.borrows_file(callback) {
                return Err(format!(
                    "line {}: spawn cannot capture a scoped file borrow",
                    callback_site.line
                ));
            }
            Some(self.lazy_block(|p| {
                let unit = p.scalar(Operand::Slot(0), ScalarOp::unit(), site.clone())?;
                p.invoke_sum_callback(callback, &[unit], start, callback_site)
            })?)
        } else {
            None
        };
        self.scalar(input, ScalarOp::Task(op, block), site)
    }

    fn task_pair(
        &mut self,
        op: TaskOp,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        use crate::composite::scalars::TaskPair;
        let [(body, body_site), (second, second_site)] =
            args.try_into().expect("checked arity of two");
        let body = self.lazy_block(|p| {
            let unit = p.scalar(Operand::Slot(0), ScalarOp::unit(), site.clone())?;
            p.invoke_sum_callback(body, &[unit], start, body_site)
        })?;
        let mut input = 0;
        let second = self.lazy_block(|p| {
            let value = Operand::Slot(body.result);
            let argument = p.scalar(value, ScalarOp::PairInput(op), site.clone())?;
            input = argument.slot(site.line)?;
            p.invoke_sum_callback(second, &[argument], start, second_site)
        })?;
        let pair = TaskPair {
            op,
            blocks: [body, second],
            input,
        };
        self.scalar(Operand::Slot(0), ScalarOp::TaskPair(pair), site)
    }

    fn task_group(
        &mut self,
        op: TaskOp,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        use crate::composite::scalars::TaskGroup;
        let rights_index = if op.maps() { 3 } else { 2 };
        let rights = self
            .scalar_value(args[rights_index].0, &site)?
            .slot(site.line)?;
        let deadline = if op.timed() {
            Some(
                self.scalar_value(args[rights_index + 1].0, &site)?
                    .slot(site.line)?,
            )
        } else {
            None
        };
        let (input, limit) = if op.maps() {
            (
                self.scalar_value(args[2].0, &site)?,
                Some(self.scalar_value(args[0].0, &site)?.slot(site.line)?),
            )
        } else {
            (Operand::Slot(0), None)
        };
        let mut item = None;
        let mut bodies = Vec::new();
        for index in op.callbacks() {
            let (callback, callback_site) = args[index].clone();
            if self.borrows_file(callback) {
                return Err(format!(
                    "line {}: {} cannot capture a scoped file borrow",
                    callback_site.line,
                    op.name()
                ));
            }
            bodies.push(self.lazy_block(|p| {
                let argument = if op.maps() {
                    let argument = p.scalar(input, ScalarOp::MapItem, site.clone())?;
                    item = Some(argument.slot(site.line)?);
                    argument
                } else {
                    p.scalar(Operand::Slot(0), ScalarOp::unit(), site.clone())?
                };
                p.invoke_sum_callback(callback, &[argument], start, callback_site)
            })?);
        }
        self.scalar(
            input,
            ScalarOp::TaskGroup(TaskGroup {
                op,
                bodies,
                rights,
                limit,
                item,
                deadline,
            }),
            site,
        )
    }

    fn map_array(
        &mut self,
        name: &str,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        let [(function, callback), (source, _)] = args.try_into().ok().unwrap();
        let Operand::Function(id) = function else {
            return Err(format!(
                "line {}: {name} needs a unary function",
                callback.line
            ));
        };
        let Application {
            callee,
            mut actuals,
            ..
        } = self.functions[id].clone();
        if self.callee_arity(callee) != actuals.len() + 1 {
            return Err(format!(
                "line {}: {name} needs a unary function",
                callback.line
            ));
        }
        let split = self.array_ops.len();
        self.array_ops.push(ArrayOp::MapInput {
            rows: name == "mapRows",
            end: 0,
        });
        let input = self.push_at(source, Op::Stage(Stage::Array(split)), site.clone())?;
        actuals.push((input, callback.clone()));
        let restriction = self.functions[id].restriction;
        // No cached body from inside a map is visible to the enclosing graph.
        let body = self.lazy_block(|parser| {
            parser.invoke_callee(callee, actuals, callback, start, restriction)
        })?;
        self.array_ops[split] = ArrayOp::MapInput {
            rows: name == "mapRows",
            end: body.steps.end,
        };
        let op = ArrayOp::Map {
            input: input.slot(site.line)?,
            result: body.result,
        };
        let index = self.array_ops.len();
        self.array_ops.push(op);
        self.push_at(source, Op::Stage(Stage::Array(index)), site)
    }

    fn expand(
        &mut self,
        name: &'a str,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let line = site.line;
        let def = &self.defs[name];
        let start = def.body;
        let params = def.parameters.clone().filter(|_| !def.gives);
        let contracts = def.contracts.clone();
        let specialization = self.specialization(Callee::Named(name), &args);
        let values: Vec<_> = args.iter().map(|(arg, _)| *arg).collect();
        let input = match values.as_slice() {
            &[value] => value,
            _ => self.product(Product::Tuple(values.clone())),
        };
        // A resolved provider call can be nested anywhere in a scalar helper.
        // Preserve each expansion, including checked work before the effect.
        // Typed calls retain each boundary, in evaluation order, even when
        // operands repeat. Generic helpers in such graphs may contain one.
        let cache = values.len() == 1
            && self.hosts.is_none()
            && !self.scalar_scoped
            && self.array_signatures.len() <= 1
            && !self.ordered_scalar;
        if cache {
            let mut scope = self.scope;
            loop {
                if let Some(&(id, expansion)) = self.calls.get(&(scope, name, input)) {
                    if let Some(origins) = &mut self.graph.observation_origins
                        && !origins.bindings_only
                    {
                        origins.call(site, expansion);
                    }
                    return Ok(id);
                }
                if scope == 0 {
                    break;
                }
                scope = self.scope_parents[scope];
            }
        }
        self.enter_expansion(Expansion::Named(name), specialization, &site)?;
        let counted = (self.expansions, self.uncallable);
        let before = self.graph.nodes.len();
        let typed = self
            .linked_types
            .and_then(|linked| linked.helpers.get(name))
            .cloned();
        let call = self.helper_starts.len();
        self.helper_starts.push(before);
        let either = typed
            .as_ref()
            .is_some_and(|helper| self.takes_either(helper));
        let bound = if let Some(helper) = &typed {
            if args.len() != helper.arguments.len() {
                return Err(format!(
                    "line {line}: expected {} arguments",
                    helper.arguments.len()
                ));
            }
            args.into_iter()
                .zip(&helper.arguments)
                .enumerate()
                .map(|(index, ((value, span), ty))| {
                    if let Some(function) = &ty.function {
                        return self.declare_function(value, function, call, &span);
                    }
                    let value = self.scalar_value(value, &site)?;
                    let boundary = if either {
                        Some(helper.either_boundary(call, Some(index)))
                    } else {
                        ty.boundary(call, Some(index), &helper.origin)
                    };
                    let span = if boundary.is_some() && !either {
                        span
                    } else {
                        site.clone()
                    };
                    self.scalar(value, ScalarOp::Ascribe(ty.text.clone(), boundary), span)
                })
                .collect::<Result<_, String>>()?
        } else {
            values
        };
        let saved = (
            self.pos,
            std::mem::take(&mut self.names),
            self.limit,
        );
        let options = std::mem::take(&mut self.options);
        let argument_depth = std::mem::take(&mut self.argument_depth);
        let outer_propagation = std::mem::take(&mut self.scalar_propagates);
        self.pos = start;
        self.limit = usize::MAX;
        let mut expansion = None;
        if let Some(origins) = &mut self.graph.observation_origins {
            if origins.bindings_only {
                origins.expanded_definitions.insert(name.into());
            } else {
                expansion = Some(origins.call(site.clone(), None));
                origins.parent = expansion;
            }
        }
        let previous_call = self.graph.call_span.replace(site.clone());
        let header = self.tokens[start - 1].1;
        let mut given = vec![];
        if let Some(params) = params {
            let mut tuples = vec![];
            for ((param, at), arg) in params.into_iter().zip(bound) {
                let arg = self.restrict_functions(arg, Restriction::Callback)?;
                if param == "(" {
                    tuples.push((at, arg));
                    continue;
                }
                self.names.insert(param, arg);
                if let Operand::Slot(slot) = arg {
                    self.graph.names.push((param.into(), header, slot));
                }
            }
            self.take_apart(tuples)?;
        } else {
            for arg in bound {
                given.push(self.restrict_functions(arg, Restriction::Callback)?);
            }
        }
        let body = self.graph.nodes.len();
        self.scalar_contracts(contracts.clone(), None)?;
        let body_start = self.graph.nodes.len();
        let arguments = (!contracts.is_empty()).then(|| self.names.clone());
        let mut result = self.body_expression(0)?;
        if !given.is_empty() {
            result = self.call_given(result, given, start, &site)?;
        }
        if let Some(helper) = &typed {
            let result_value = self.scalar_value(result, &site)?;
            let ty = &helper.result;
            let boundary = if either {
                Some(helper.either_boundary(call, None))
            } else {
                ty.boundary(call, None, &helper.origin)
            };
            result = self.scalar(
                result_value,
                ScalarOp::Ascribe(ty.text.clone(), boundary),
                site.clone(),
            )?;
        }
        result = self.finish_scalar_boundary(body_start, result, &site, outer_propagation)?;
        if let Some(arguments) = arguments {
            self.names = arguments;
            self.scalar_contracts(contracts, Some(result))?;
        }
        if let (Some(origins), Some(expansion)) = (&mut self.graph.observation_origins, expansion) {
            origins.parent = origins.calls[expansion].parent;
        }
        self.graph.call_span = previous_call;
        self.end()?;
        if let Operand::Slot(result) = result {
            self.graph.names.push((name.into(), header, result));
        }
        self.record_array_expansion(before, self.token_span(start - 1));
        self.count_copy(name, counted);
        self.active.pop();
        (self.pos, self.names, self.limit) = saved;
        self.options = options;
        self.argument_depth = argument_depth;
        if cache {
            self.calls
                .insert((self.scope, name, input), (result, expansion));
        }
        let input = self.call_layout(input)?;
        let output = self.call_layout(result)?;
        self.sites.push(Call {
            name,
            code: start,
            site,
            depth: self.active.len(),
            layouts: Some((input, output)),
            start: before,
            body,
            end: self.graph.nodes.len(),
        });
        Ok(result)
    }

    /// Call the function that a body such as `add(1)` gives. `body` is the
    /// first token of the body.
    fn call_given(
        &mut self,
        value: Operand,
        given: Vec<Operand>,
        body: usize,
        site: &SourceSpan,
    ) -> Result<Operand, String> {
        let Operand::Function(index) = value else {
            return Err(format!(
                "line {}: this definition names no parameter, so its body has to be a function; name the input, as in f(xs) ← sum(xs) ÷ length(xs)",
                self.tokens[body].1
            ));
        };
        let Application {
            callee,
            mut actuals,
            site: written,
            restriction,
            ..
        } = self.functions[index].clone();
        let missing = self.callee_arity(callee) - actuals.len();
        if missing == 0 {
            let name = Self::callee_name(callee);
            return Err(format!("line {}: {}", written.line, uncalled(name)));
        }
        if missing != given.len() {
            return Err(format!(
                "line {}: this function needs {missing} arguments here and {} elsewhere",
                written.line,
                given.len()
            ));
        }
        // In `add(1)` the call of `add` stands in the body. A lambda has no
        // call there, so name the call of the definition.
        let site = if matches!(callee, Callee::Lambda(_)) {
            site.clone()
        } else {
            written.clone()
        };
        let start = (body..self.pos)
            .find(|&token| {
                let span = self.token_span(token);
                (span.line, span.start) == (written.line, written.start)
            })
            .unwrap_or(body);
        actuals.extend(given.into_iter().map(|value| (value, site.clone())));
        self.invoke_callee(callee, actuals, site, start, restriction)
    }

    /// Bind the names of tuple parameters. Each has the token index of its
    /// pattern and the value.
    fn take_apart(&mut self, tuples: Vec<(usize, Operand)>) -> Result<(), String> {
        let saved = self.pos;
        for (at, value) in tuples {
            self.pos = at;
            let site = self.token_span(at);
            let pattern = self.pattern()?;
            self.bind_pattern(pattern, value, &site)?;
        }
        self.pos = saved;
        Ok(())
    }

    fn parameter(&mut self) -> Result<Parameter<'a>, String> {
        let at = self.pos;
        if self.current().0 != "(" {
            return Ok((self.name()?, at));
        }
        self.pattern()?;
        if self.arrays.is_some() {
            let line = self.token_span(at).line;
            return Err(self.missing(format!(
                "line {line}: a parameter of an array function cannot take a tuple apart"
            )));
        }
        Ok(("(", at))
    }

    fn program(&mut self) -> Result<(), String> {
        // Index definitions first. A call lowers its body for a specific input node.
        let (entry, param, params, header) = loop {
            let line = self.current().1;
            let name = self.name()?;
            let mut params = vec![];
            let has_parens = self.eat("(");
            let nullary = has_parens && self.eat(")");
            let param = if has_parens && !nullary {
                let mut p = self.parameter()?;
                while self.composite && self.eat(",") {
                    params.push(p);
                    let value = self.parameter()?;
                    if value.0 != "(" && params.iter().any(|(name, _)| *name == value.0) {
                        return Err(format!("line {line}: duplicate parameter {}", value.0));
                    }
                    if params.len()
                        >= if self.arrays.or(self.scalars).is_some() {
                            64
                        } else {
                            8
                        }
                    {
                        return Err(format!("line {line}: too many parameters"));
                    }
                    p = value;
                }
                self.expect(")")?;
                Some(p)
            } else {
                None
            };
            self.expect("←")?;
            let explicit = params.iter().copied().chain(param).collect::<Vec<_>>();
            let contract_start = self.pos;
            if self
                .linked_types
                .is_some_and(|types| types.scalar_contracts.contains(name))
            {
                while matches!(self.current().0, "requires" | "ensures") {
                    self.pos = self.row_end(self.pos);
                }
            }
            let gives = explicit.first().is_some_and(|(parameter, _)| {
                parameter.strip_prefix(name) == Some(&given_parameter(0))
            });
            let definition = Definition {
                body: self.pos,
                gives,
                parameters: has_parens.then(|| explicit.clone()),
                contracts: contract_start..self.pos,
            };
            if primitive(name).is_some() || self.defs.insert(name, definition).is_some() {
                return Err(format!(
                    "line {line}: duplicate or reserved definition {name}"
                ));
            }
            let end = self.pos
                + self.tokens[self.pos..]
                    .iter()
                    .position(|t| t.0.is_empty())
                    .unwrap();
            if end == self.pos {
                return Err(format!("line {line}: empty definition {name}"));
            }
            if self.array_signatures.contains_key(name) {
                let actual = if has_parens {
                    explicit.into_iter().map(|(name, _)| name).collect()
                } else {
                    vec!["_"]
                };
                let (expected, _) = self.array_signatures[name];
                if actual.len() != expected {
                    return Err(format!(
                        "line {line}: {name} signature requires {expected} arguments"
                    ));
                }
                self.array_parameters.insert(name, actual);
            }
            if end + 1 == self.tokens.len() {
                break (name, param, params, line);
            }
            self.pos = end + 1;
        };
        let (entry, param, params, header) = match self.function {
            Some(name) => self.function_entry(name)?,
            None => (entry, param, params, header),
        };
        self.active.push(ExpansionFrame {
            code: Expansion::Named(entry),
            specialization: None,
            site: self.token_span(self.pos - 1),
        });
        if let Some(origins) = &mut self.graph.observation_origins
            && origins.bindings_only
        {
            origins.expanded_definitions.insert(entry.into());
        }
        if let Some(arity) = self.arrays.or(self.scalars) {
            if self.arity(entry) != Some(arity) {
                let kind = if self.scalars.is_some() {
                    "scalar"
                } else {
                    "array"
                };
                return Err(format!("{kind} signature requires {arity} arguments"));
            }
            if !params.is_empty() {
                let line = self.current().1;
                let mut slot = Operand::Slot(0);
                let mut tuples = vec![];
                for (i, (p, at)) in params.into_iter().enumerate() {
                    if p == "(" {
                        tuples.push((at, slot));
                    } else {
                        self.names.insert(p, slot);
                        self.graph.names.push((p.into(), header, slot.slot(line)?));
                    }
                    slot = if self.scalars.is_some() {
                        self.scalar(
                            Operand::Slot(0),
                            ScalarOp::Argument(i + 1),
                            self.token_span(self.pos),
                        )?
                    } else {
                        self.array(Operand::Slot(0), ArrayOp::Argument(i + 1), line)?
                    };
                }
                self.bind_last(param, slot, header, &mut tuples);
                self.take_apart(tuples)?;
                if self.integration_calls_left.is_some() {
                    self.integration_body()?;
                } else {
                    self.named_body(entry)?;
                }
                self.end()?;
                return Ok(());
            }
        } else if self.arity(entry) != Some(1) {
            return Err("entry must take one vector".into());
        }
        if self.integration_calls_left.is_some() {
            if param.is_some() {
                let mut tuples = vec![];
                self.bind_last(param, Operand::Slot(0), header, &mut tuples);
                self.take_apart(tuples)?;
            }
            self.integration_body()?;
            return self.end();
        }
        let mut tuples = vec![];
        self.bind_last(param, Operand::Slot(0), header, &mut tuples);
        self.take_apart(tuples)?;
        self.named_body(entry)?;
        self.end()?;
        Ok(())
    }

    fn end(&self) -> Result<(), String> {
        let (extra, line) = self.current();
        if !extra.is_empty() {
            if extra == "("
                && let Some(&(name, _)) = self.pos.checked_sub(1).and_then(|i| self.tokens.get(i))
                && self.names.contains_key(name)
            {
                return Err(format!("line {line}: {name} is not a function"));
            }
            if extra == "[" && self.scalars.is_none() && self.pos > 0 {
                return Err(self.missing(format!(
                    "line {line}: cannot read one item of a Vec here; declare the input as a Seq, such as `Seq F64`"
                )));
            }
            return Err(self.unexpected(extra, format!("line {line}: unexpected '{extra}'")));
        }
        Ok(())
    }

    fn binding_head(&self) -> bool {
        let (token, _) = self.current();
        if matches!(token, "(" | "⟨") {
            let mut depth = 0;
            for (i, &(token, _)) in self.tokens[self.pos..].iter().enumerate() {
                match token {
                    "(" | "⟨" | "[" => depth += 1,
                    ")" | "⟩" | "]" => depth -= 1,
                    "" => break,
                    _ => {}
                }
                if depth == 0 {
                    return self
                        .tokens
                        .get(self.pos + i + 1)
                        .is_some_and(|t| t.0 == "←");
                }
            }
        }
        !token.is_empty() && self.tokens.get(self.pos + 1).is_some_and(|t| t.0 == "←")
    }

    fn pattern(&mut self) -> Result<Pattern<'a>, String> {
        Ok(if self.eat("⟨") {
            Pattern::Product(Product::Record(self.record_fields(Self::pattern)?))
        } else if self.eat("(") {
            if self.eat(")") {
                return Ok(Pattern::Product(Product::Tuple(vec![])));
            }
            let first = self.pattern()?;
            if !self.eat(",") {
                self.expect(")")?;
                return Ok(first);
            }
            let mut elements = vec![first];
            while !self.eat(")") {
                elements.push(self.pattern()?);
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
            Pattern::Product(Product::Tuple(elements))
        } else if self.eat("_") {
            Pattern::Bind("_")
        } else {
            Pattern::Bind(self.name()?)
        })
    }

    fn bind_pattern(
        &mut self,
        pattern: Pattern<'a>,
        value: Operand,
        site: &SourceSpan,
    ) -> Result<(), String> {
        let line = site.line;
        if matches!(value, Operand::FileLoan(_)) {
            return Err(resources::borrow_escape(line));
        }
        match pattern {
            Pattern::Bind("_") => {
                self.record_scalar_binding("_", value, line);
                Ok(())
            }
            Pattern::Bind(name) => {
                if self.names.contains_key(name) || self.options.contains_key(name) {
                    return Err(format!("line {line}: duplicate binding {name}"));
                }
                self.names.insert(name, value);
                self.record_scalar_binding(name, value, line);
                if self.track_scalar_effects && self.active.len() == 1 {
                    self.record_durable_binding(name, value);
                }
                if let Operand::Slot(slot) = value {
                    self.graph.names.push((name.into(), line, slot));
                }
                if let Some(origins) = &mut self.graph.observation_origins
                    && origins.bindings_only
                {
                    origins.bindings.push(crate::observe::values::Binding {
                        owner: self.active.last().unwrap().code.owner().to_string(),
                        name: name.into(),
                        slot: match value {
                            Operand::Slot(slot) => Some(slot),
                            Operand::Product(_)
                            | Operand::Function(_)
                            | Operand::TakeCount(_)
                            | Operand::ReadOnly
                            | Operand::FileLoan(_) => None,
                        },
                    });
                }
                Ok(())
            }
            Pattern::Product(pattern) => {
                let mismatch = || {
                    format!(
                        "line {line}: destructuring pattern does not match product kind, arity or field order"
                    )
                };
                let parts = match self.product_parts(value) {
                    Some(parts) => parts,
                    None if self.scalars.is_some() && matches!(value, Operand::Slot(_)) => {
                        self.project_parts(&pattern, value, site)?
                    }
                    None => return Err(mismatch()),
                };
                match (pattern, parts) {
                    (Product::Tuple(patterns), Product::Tuple(values))
                        if patterns.len() == values.len() =>
                    {
                        patterns
                            .into_iter()
                            .zip(values)
                            .try_for_each(|(p, v)| self.bind_pattern(p, v, site))
                    }
                    (Product::Record(patterns), Product::Record(values))
                        if patterns
                            .iter()
                            .map(|(k, _)| k)
                            .eq(values.iter().map(|(k, _)| k)) =>
                    {
                        patterns
                            .into_iter()
                            .zip(values)
                            .try_for_each(|((_, p), (_, v))| self.bind_pattern(p, v, site))
                    }
                    _ => Err(mismatch()),
                }
            }
        }
    }

    fn record_scalar_binding(&mut self, name: &str, value: Operand, line: usize) {
        if self.scalars.is_some()
            && let Operand::Slot(slot) = value
        {
            self.scalar_bindings.push(ScalarBinding {
                slot,
                line,
                name: name.into(),
            });
        }
    }

    fn record_durable_binding(&mut self, name: &str, value: Operand) {
        // Products may be flattened into several slots or share storage
        // with another binding. Use the first authored path to each slot,
        // visiting shared product nodes once rather than expanding a DAG.
        let mut pending = vec![(name.to_owned(), value)];
        while let Some((path, value)) = pending.pop() {
            match value {
                Operand::Slot(slot) => {
                    self.durable_names.entry(slot).or_insert(path);
                }
                Operand::Product(id) if self.durable_products.insert(id) => {
                    match &self.products[id] {
                        Product::Tuple(items) => pending.extend(
                            items
                                .iter()
                                .enumerate()
                                .rev()
                                .map(|(index, &item)| (format!("{path}.{index}"), item)),
                        ),
                        Product::Record(fields) => pending.extend(
                            fields
                                .iter()
                                .rev()
                                .map(|(field, item)| (format!("{path}.{field}"), *item)),
                        ),
                    }
                }
                _ => {}
            }
        }
    }

    /// Bind the last parameter of the entry, or its unnamed input.
    fn bind_last(
        &mut self,
        param: Option<Parameter<'a>>,
        arg: Operand,
        header: usize,
        tuples: &mut Vec<(usize, Operand)>,
    ) {
        self.unnamed = if let Some((p, at)) = param {
            if p == "(" {
                tuples.push((at, arg));
            } else {
                if let Operand::Slot(slot) = arg {
                    self.graph.names.push((p.into(), header, slot));
                }
                self.names.insert(p, arg);
            }
            None
        } else if self.scalars == Some(0) && self.active.len() == 1 {
            None
        } else {
            Some(arg)
        };
    }

    fn binding(&mut self) -> Result<(), String> {
        let site = self.token_span(self.pos);
        let line = site.line;
        let pattern = self.pattern()?;
        self.expect("←")?;
        let ctor = self.current().0;
        if let Pattern::Bind(name) = pattern
            && self.composite
            && self.scalars.is_none()
            && matches!(ctor, "some" | "none")
            && !self.defs.contains_key(ctor)
            && self.tokens.get(self.pos + 1).is_some_and(|t| t.0 == "(")
        {
            if self.names.contains_key(name) || self.options.contains_key(name) {
                return Err(format!("line {line}: duplicate binding {name}"));
            }
            self.pos += 2;
            let payload = if ctor == "some" {
                Some(self.pipeline()?.slot(line)?)
            } else {
                None
            };
            self.options.insert(name, payload);
            self.expect(")")?;
            return Ok(());
        }
        let effects = self.scalar_effects;
        let mut id = self.bound_value(&site)?;
        if self.scalar_effects != effects {
            id = self.restrict_functions(id, Restriction::Computed)?;
        }
        let id = self.state(&site, Role::Value, id)?;
        self.bind_pattern(pattern, id, &site)
    }

    /// Parse the value of a binding: an expression, or an indented block below
    /// the arrow whose own bindings end with it.
    fn bound_value(&mut self, site: &SourceSpan) -> Result<Operand, String> {
        let outer = site.start;
        let block = self.starts_later_line()
            && self.token_columns[self.pos].start > outer
            && (self.binding_head() || self.several_statements(outer));
        if !block {
            return self.pipeline();
        }
        let end = self.block_end(self.token_columns[self.pos].start, outer);
        let names = self.names.clone();
        let options = self.options.clone();
        let value = self.until(end, |parser| parser.body_expression(outer));
        self.names = names;
        self.options = options;
        value
    }

    /// Read each part of a value whose type is not known yet. Type checking
    /// compares the shape of the pattern with that type.
    fn project_parts(
        &mut self,
        pattern: &Product<'a, Pattern<'a>>,
        value: Operand,
        site: &SourceSpan,
    ) -> Result<Product<'a, Operand>, String> {
        let first = self.graph.nodes.len();
        let mut part = |key: &str| {
            let field = patterns::Projection::Field(key.into());
            self.scalar(value, ScalarOp::MatchProject(field), site.clone())
        };
        let (parts, keys) = match pattern {
            Product::Tuple(items) => {
                let keys: Vec<_> = (0..items.len()).map(|i| i.to_string()).collect();
                let parts = keys.iter().map(|key| part(key)).collect::<Result<_, _>>()?;
                (Product::Tuple(parts), keys)
            }
            Product::Record(fields) => {
                let parts = fields
                    .iter()
                    .map(|(key, _)| Ok((*key, part(key)?)))
                    .collect::<Result<_, String>>()?;
                let keys = fields.iter().map(|(key, _)| key.to_string()).collect();
                (Product::Record(parts), keys)
            }
        };
        if !keys.is_empty() {
            self.destructured.insert(first, keys);
        }
        Ok(parts)
    }

    fn scalar_contracts(
        &mut self,
        range: std::ops::Range<usize>,
        result: Option<Operand>,
    ) -> Result<(), String> {
        if range.is_empty() {
            return Ok(());
        }
        let saved = self.pos;
        if let Some(result) = result {
            self.names.insert("result", result);
        }
        let outer = std::mem::take(&mut self.scalar_propagates);
        self.pos = range.start;
        while self.pos < range.end {
            let post = self.current().0 == "ensures";
            let span = self.token_span(self.pos);
            let end = self.row_end(self.pos);
            self.pos += 1;
            if post != result.is_some() {
                self.pos = end;
                continue;
            }
            let predicate = self.lazy_block(|p| {
                let value = p.until(end, Self::pipeline)?;
                p.scalar_value(value, &span)
            })?;
            if self.scalar_propagates {
                return Err(format!(
                    "line {}: postfix ? cannot return from a contract predicate",
                    span.line
                ));
            }
            self.scalar(
                Operand::Slot(predicate.result),
                ScalarOp::Contract {
                    predicate,
                    result: result.map(|value| value.slot(span.line)).transpose()?,
                },
                span,
            )?;
        }
        self.pos = saved;
        self.scalar_propagates = outer;
        Ok(())
    }

    fn named_body(&mut self, entry: &str) -> Result<(), String> {
        let contracts = self.defs[entry].contracts.clone();
        self.scalar_contracts(contracts.clone(), None)?;
        let returns =
            self.function.is_some() || self.linked_types.is_some_and(|types| types.returns);
        let arguments = (returns || !contracts.is_empty()).then(|| self.names.clone());
        let body_start = self.graph.nodes.len();
        let body = self.pos;
        let body_site = self.token_span(body);
        let unnamed = self.unnamed.take();
        let mut value = self.body_expression(0)?;
        if let Some(input) = unnamed {
            value = self.call_given(value, vec![input], body, &body_site)?;
        } else if self.defs[entry].gives {
            let parameters = self.defs[entry].parameters.iter().flatten();
            let given = parameters.map(|(name, _)| self.names[name]).collect();
            self.graph.names.retain(|(name, ..)| {
                let part = name.strip_prefix(entry);
                part.is_none_or(|part| !part.starts_with("Arg"))
            });
            value = self.call_given(value, given, body, &body_site)?;
        }
        if let Some(arguments) = arguments {
            value = self.ascribe(value, self.scalar_result.unwrap(), &body_site)?;
            value = self.finish_scalar_boundary(body_start, value, &body_site, false)?;
            self.names = arguments;
            self.scalar_contracts(contracts, Some(value))?;
        }
        let layout = self.layout(value)?;
        self.graph.record_result = matches!(layout, Layout::Record(_));
        if let Layout::Record(fields) = &layout {
            for (name, field) in fields {
                Self::output_leaves(&mut self.graph, name, field);
            }
        } else {
            Self::output_leaves(&mut self.graph, "result", &layout);
        }
        let flat = match &layout {
            Layout::Leaf(_) => true,
            Layout::Record(fields) => fields
                .iter()
                .all(|(_, field)| matches!(field, Layout::Leaf(_))),
            Layout::Tuple(_) => false,
        };
        if !flat {
            self.graph.output_layout = Some(layout);
        }
        Ok(())
    }

    /// Parse the statements of a block, which all start in the column of the
    /// first. A line right of `outer`, the column of the line that opens the
    /// block, belongs to it.
    fn body_expression(&mut self, outer: usize) -> Result<Operand, String> {
        // A body beside its arrow is one expression.
        let starts_line = self.row_start(self.pos) == self.pos;
        let column = starts_line.then(|| self.token_columns[self.pos].start);
        // Source without a module can have its lines in any column, and
        // `tessera fmt` aligns them. Only linking records owners.
        let aligned = self
            .linked_types
            .is_some_and(|linked| !linked.owners.is_empty());
        loop {
            let (next, line) = self.current();
            // A line that is not right of `outer` is after the block.
            let left = aligned
                && column.is_some_and(|column| outer < column)
                && self.token_columns[self.pos].start <= outer;
            if next.is_empty() || left {
                return Err(format!(
                    "line {}: expected the final expression of this block",
                    self.tokens[self.pos - 1].1
                ));
            }
            if let Some(column) = column
                && aligned
                && self.token_columns[self.pos].start != column
            {
                return Err(misplaced(line));
            }
            if self.binding_head() {
                self.binding()?;
                continue;
            }
            let start = self.pos;
            let value = self.pipeline()?;
            let (next, line) = self.current();
            let Some(column) = column.filter(|_| self.starts_later_line()) else {
                return Ok(self.last_value(value, start));
            };
            let found = self.token_columns[self.pos].start;
            // A bracket or `else` around the block can stand in its column.
            if found <= outer || !starts_statement(next) || !aligned && found != column {
                return Ok(self.last_value(value, start));
            }
            if found != column {
                return Err(misplaced(line));
            }
            self.drop_value(value, self.tokens[start].1)?;
        }
    }

    /// Drop the value of a statement. Type checking then finds out whether the
    /// parts that no checked call produced are Unit.
    fn drop_value(&mut self, value: Operand, line: usize) -> Result<(), String> {
        match value {
            Operand::Slot(slot) if self.scalars.is_some() => {
                let parts = self.dropped_parts(slot, line);
                self.dropped.extend(parts);
                Ok(())
            }
            _ => Err(unused_value(line)),
        }
    }

    /// The parts of the expression that ends here which must be Unit if its
    /// value is dropped: none of a checked call, those of each arm of an `if`
    /// or a `match`, and else the value itself.
    fn dropped_parts(&self, slot: usize, line: usize) -> Vec<Dropped> {
        match &self.droppable {
            Some((end, value, parts)) if (*end, *value) == (self.pos, slot) => parts.clone(),
            _ => vec![Dropped { slot, line }],
        }
    }

    fn set_droppable(&mut self, value: Operand, parts: Vec<Dropped>) -> Operand {
        if let Operand::Slot(slot) = value {
            self.droppable = Some((self.pos, slot, parts));
        }
        value
    }

    /// The last expression of a block, with the line that a dropped value has.
    fn last_value(&mut self, value: Operand, start: usize) -> Operand {
        let Operand::Slot(slot) = value else {
            return value;
        };
        let parts = self.dropped_parts(slot, self.tokens[start].1);
        self.set_droppable(value, parts)
    }

    /// Whether the next token is on a line below the last one parsed.
    fn starts_later_line(&self) -> bool {
        !self.current().0.is_empty() && self.tokens[self.pos - 1].1 < self.current().1
    }

    /// Bindings, then the expression to measure.
    fn bench_body(&mut self) -> Result<(), String> {
        while self.binding_head() {
            self.binding()?;
        }
        let span = self.token_span(self.pos);
        if self.current().0.is_empty() {
            return Err(format!(
                "line {}: the last line of a bench is the expression to measure",
                span.line
            ));
        }
        self.measured = Some(self.graph.nodes.len());
        let value = self.pipeline()?;
        let value = self.scalar_value(value, &span)?;
        let unit = self.scalar(value, ScalarOp::Unary(Unary::Measure), span)?;
        let (token, line) = self.current();
        if !token.is_empty() {
            return Err(format!(
                "line {line}: a bench can have only one expression, and it must come last"
            ));
        }
        self.graph.outputs.push(("result".into(), unit.slot(1)?));
        Ok(())
    }

    fn integration_body(&mut self) -> Result<(), String> {
        if self.bench {
            return self.bench_body();
        }
        let mut last_assertion = None;
        // Only a property has inputs, so only a property has requirements.
        let property = self.scalars.is_some_and(|inputs| inputs > 0);
        let mut requirements = property;
        let bodies = self.linked_types.and_then(|types| types.bodies.as_ref());
        let outside = bodies.map(|_| (self.names.clone(), self.options.clone()));
        while !self.current().0.is_empty() {
            let span = self.token_span(self.pos);
            if let Some((names, options)) = &outside
                && bodies.is_some_and(|bodies| bodies.starts.contains(&span.line))
                && last_assertion.take().is_some()
            {
                // The next test does not see the names of this one.
                self.names.clone_from(names);
                self.options.clone_from(options);
            }
            if property && self.current().0 == "requires" {
                if !requirements {
                    return Err(format!(
                        "line {}: requires must come first in a property",
                        span.line
                    ));
                }
                self.pos += 1;
                let condition = self.pipeline()?;
                let condition = self.scalar_value(condition, &span)?;
                self.scalar(condition, ScalarOp::Unary(Unary::Require), span)?;
                continue;
            }
            requirements = false;
            if self.eat("assert") {
                let condition = self.pipeline()?;
                let condition = self.scalar_value(condition, &span)?;
                last_assertion =
                    Some(self.scalar(condition, ScalarOp::Unary(Unary::Assert), span)?);
            } else if self.eat("assertNear") {
                last_assertion = Some(self.value_near(span)?);
            } else if self.eat("expectFailure") {
                last_assertion = Some(self.value_failure(span)?);
            } else if self.binding_head() {
                self.binding()?;
            } else {
                let head = self.current().0;
                return Err(testing::refused_statement(head, span.line, property));
            }
        }
        let assertion = last_assertion
            .ok_or("a test must contain an explicit assertion, such as 'assert f(1) = 2'")?;
        self.graph
            .outputs
            .push(("result".into(), assertion.slot(1)?));
        Ok(())
    }

    // Shared bindings can describe exponentially many output paths. Charge
    // the expanded layout across all call sites, including empty products.
    fn layout(&mut self, value: Operand) -> Result<Layout<usize>, String> {
        self.expand_layout(value, 0, &|parser, value| match value {
            Operand::Slot(slot) => Ok(Layout::Leaf(slot)),
            Operand::Function(index) => Err(parser.function_as_data(index)),
            Operand::ReadOnly => Err("ReadOnly is a withFile mode".into()),
            Operand::FileLoan(_) => Err(resources::borrow_escape(parser.current().1)),
            _ => unreachable!("non-data operand used as a result"),
        })
    }

    fn call_layout(&mut self, value: Operand) -> Result<Layout<usize>, String> {
        self.expand_layout(value, 0, &|_, value| match value {
            Operand::Slot(slot) => Ok(Layout::Leaf(slot)),
            // Calls may pass static functions, which have no runtime slots.
            Operand::Function(_) | Operand::ReadOnly | Operand::FileLoan(_) => {
                Ok(Layout::Tuple(vec![]))
            }
            _ => unreachable!("take count is consumed by its primitive"),
        })
    }

    fn specialization_layout(&mut self, value: Operand) -> Result<Layout<Member>, String> {
        self.expand_layout(value, 0, &|parser, value| {
            Ok(Layout::Leaf(match value {
                Operand::Slot(slot) => Member::Data(slot),
                Operand::Function(index) => {
                    let function = &parser.functions[index];
                    Member::Function(parser.callee_arity(function.callee) - function.actuals.len())
                }
                Operand::TakeCount(_) => Member::TakeCount,
                Operand::ReadOnly => Member::ReadOnly,
                Operand::FileLoan(_) => Member::FileLoan,
                Operand::Product(_) => unreachable!("products expand recursively"),
            }))
        })
    }

    fn function_as_data(&self, index: usize) -> String {
        let function = &self.functions[index];
        if function.borrows_file {
            return resources::borrow_escape(function.site.line);
        }
        let name = Self::callee_name(function.callee);
        let arity = self.callee_arity(function.callee);
        let line = function.site.line;
        let mut message = Self::missing_arguments(name, arity, function.actuals.len(), line);
        message += &call_note(&function.calls, line);
        message
    }

    fn expand_layout<T>(
        &mut self,
        value: Operand,
        depth: usize,
        leaf: &impl Fn(&Self, Operand) -> Result<Layout<T>, String>,
    ) -> Result<Layout<T>, String> {
        if depth >= 96 {
            return Err("product layout nesting is too deep".into());
        }
        self.layout_budget = self
            .layout_budget
            .checked_sub(1)
            .ok_or("expanded product layout exceeds 65536 members")?;
        Ok(match value {
            Operand::Product(id) => {
                let parts = self.products[id].clone();
                let mut child = |field| self.expand_layout(field, depth + 1, leaf);
                match parts {
                    Product::Record(fields) => Layout::Record(
                        fields
                            .into_iter()
                            .map(|(key, field)| child(field).map(|layout| (key.into(), layout)))
                            .collect::<Result<_, _>>()?,
                    ),
                    Product::Tuple(values) => {
                        Layout::Tuple(values.into_iter().map(child).collect::<Result<_, _>>()?)
                    }
                }
            }
            value => return leaf(self, value),
        })
    }

    fn output_leaves(graph: &mut Graph, name: &str, layout: &Layout<usize>) {
        match layout {
            Layout::Leaf(slot) => graph.outputs.push((name.into(), *slot)),
            Layout::Record(fields) => {
                for (key, field) in fields {
                    Self::output_leaves(graph, &format!("{name}.{key}"), field);
                }
            }
            Layout::Tuple(values) => {
                for (i, field) in values.iter().enumerate() {
                    Self::output_leaves(graph, &format!("{name}.{i}"), field);
                }
            }
        }
    }
}

pub(crate) fn helper_name(name: &str) -> bool {
    identifier(name)
        && primitive(name).is_none()
        && !matches!(name, "f" | "xs" | "take" | "keysByCount")
}

use crate::catalogue::unary as primitive;

#[test]
fn removed_symbols_say_what_to_write() {
    for (body, name) in [
        ("⊕⧻", "⊕ is not part of Tessera any more; write a pipeline with frequencies"),
        ("⟨a: ↑2 ⍏ ∥ b: ↑1 ⍖⟩ ⊕⧻", "as in f(xs) ← xs → take(3)"),
        ("∏ ↑2", "∏ is not part of Tessera any more; write a pipeline with product"),
        ("⍖ ⊕⧻", "keysByCount(desc)"),
        ("⍏ ⊕⧻", "keysByCount(asc)"),
    ] {
        let err = parse(&format!("f ←\n  {body}")).err().unwrap();
        assert!(err.contains("line 2") && err.contains(name), "{err}");
    }
    // In a text and in a comment they are characters like others.
    parse("f(xs) ← sum xs # ⍖").unwrap();
}

#[test]
fn named_programs() {
    let day = parse(include_str!("../examples/day1.tes")).unwrap();
    assert_eq!(day.nodes.len(), 7);
    assert_eq!(
        day.run(vec![5, 5, 2, 3, 3, 3, 1, 7], false).unwrap(),
        "⟨most: 30, least: 14⟩"
    );
    let graph = parse("f(v) ← v → take 2 → product").unwrap();
    assert_eq!(graph.run(vec![2, 3, 4], false).unwrap(), "⟨result: 6⟩");
    for bad in [
        "missing",
        "v → bogus",
        "⟨a:v a:v⟩",
        "v junk",
        "v → take -1",
        "v → product → product",
    ] {
        let err = parse(&format!("f(v) ←\n{bad}")).err().unwrap();
        assert!(err.contains("line 2"), "{err}");
    }
}
