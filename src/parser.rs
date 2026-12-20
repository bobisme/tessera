use super::composite::scalars::{Block, Interpolation, ScalarOp, Sum, TextOp, Unary};
use super::composite::{arrays::ArrayOp, stages::Stage};
use super::{Binary, Graph, Op, SourceSpan};
use crate::modules::HostOp;
use crate::modules::variants::LinkedTypes;
#[cfg(test)]
use crate::parse;
use crate::products::Layout;
use crate::source::{self, Kind, identifier};
use std::collections::{BTreeMap, HashMap};

mod matching;
mod testing;
pub(crate) use testing::{TestHelper, lower_test};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Operand {
    Slot(usize),
    Product(usize),
    Function(usize),
    TakeCount(usize),
}

impl Operand {
    fn slot(self, line: usize) -> Result<usize, String> {
        match self {
            Self::Slot(slot) => Ok(slot),
            Self::Product(_) => Err(format!("line {line}: operation does not accept a product")),
            Self::Function(_) => Err(format!(
                "line {line}: expected data, got a function with missing arguments"
            )),
            Self::TakeCount(_) => unreachable!("take count is consumed by its primitive"),
        }
    }
}

struct Definition<'a> {
    body: usize,
    parameters: Option<Vec<&'a str>>,
}

type Actual = (Operand, SourceSpan);

#[derive(Clone)]
struct Application<'a> {
    name: &'a str,
    actuals: Vec<Actual>,
    site: SourceSpan,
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
    match_depth: usize,
    names: HashMap<&'a str, Operand>,
    graph: Graph,
    defs: HashMap<&'a str, Definition<'a>>,
    functions: Vec<Application<'a>>,
    argument_depth: usize,
    active: Vec<&'a str>,
    calls: HashMap<(usize, &'a str, Operand), (Operand, Option<usize>)>,
    scope: usize,
    scope_parents: Vec<usize>,
    sites: Vec<Call<'a>>,
    implicit: Option<Operand>,
    composite: bool,
    products: Vec<Product<'a, Operand>>,
    layout_budget: usize,
    options: HashMap<&'a str, Option<usize>>,
    arrays: Option<usize>,
    array_ops: Vec<ArrayOp>,
    reshape_owners: HashMap<usize, &'a str>,
    array_signatures: BTreeMap<&'a str, (usize, &'a SourceSpan)>,
    array_events: Vec<(usize, ArrayCallEvent<'a>)>,
    array_parameters: HashMap<&'a str, Vec<&'a str>>,
    array_expansions: usize,
    array_failure: Option<crate::ExecutionFailure>,
    scalars: Option<usize>,
    scalar_ops: Vec<ScalarOp>,
    scalar_propagates: bool,
    scalar_scoped: bool,
    scalar_bindings: Vec<ScalarBinding>,
    hosts: Option<&'a BTreeMap<String, HostOp>>,
    linked_types: Option<&'a LinkedTypes>,
    test: Option<testing::Lowering<'a>>,
    integration_calls_left: Option<usize>,
}

pub(crate) struct Call<'a> {
    pub name: &'a str,
    pub line: usize,
    pub input: Layout<usize>,
    pub output: Layout<usize>,
    pub start: usize,
    pub end: usize,
}

pub(crate) struct ModuleCall {
    pub name: String,
    pub input: Layout<usize>,
    pub output: Layout<usize>,
    pub line: usize,
}

pub(crate) struct ScalarBinding {
    pub slot: usize,
    pub line: usize,
    pub name: String,
}

pub(crate) struct ScalarLowering {
    pub graph: Graph,
    pub ops: Vec<ScalarOp>,
    pub bindings: Vec<ScalarBinding>,
}

pub(crate) enum ArrayCallEvent<'a> {
    Enter {
        name: &'a str,
        site: SourceSpan,
        args: Vec<(usize, SourceSpan)>,
    },
    Return(Layout<usize>),
}

pub(crate) struct ArrayLowering<'a> {
    pub graph: Graph,
    pub ops: Vec<ArrayOp>,
    pub calls: Vec<(usize, ArrayCallEvent<'a>)>,
    pub parameters: HashMap<&'a str, Vec<&'a str>>,
    pub reshape_owners: HashMap<usize, &'a str>,
}

pub(crate) fn lower(
    source: &str,
    composite: bool,
    calls: Option<&mut Vec<ModuleCall>>,
) -> Result<Graph, String> {
    Ok(lower_with_calls(source, composite, None, None, calls, None, None)?.graph)
}

pub(crate) fn lower_integer(
    source: &str,
    calls: Option<&mut Vec<ModuleCall>>,
    origins: Option<crate::observe::Origins>,
) -> Result<Graph, String> {
    Ok(lower_with_calls(source, false, None, None, calls, origins, None)?.graph)
}

pub(crate) fn lower_arrays<'a>(
    source: &'a str,
    arity: usize,
    signatures: BTreeMap<&'a str, (usize, &'a SourceSpan)>,
) -> Result<ArrayLowering<'a>, crate::ExecutionFailure> {
    let (mut parser, header) = tokens(source, true, Some(arity), None)?;
    if !header.is_empty() {
        return Err("contracts are not supported for composite programs".into());
    }
    parser.array_signatures = signatures;
    if let Err(message) = parser.program() {
        return Err(parser.array_failure.unwrap_or_else(|| message.into()));
    }
    Ok(ArrayLowering {
        graph: parser.graph,
        ops: parser.array_ops,
        calls: parser.array_events,
        parameters: parser.array_parameters,
        reshape_owners: parser.reshape_owners,
    })
}

pub(crate) fn lower_scalars(
    source: &str,
    arity: usize,
    hosts: Option<&BTreeMap<String, HostOp>>,
    linked: &LinkedTypes,
    integration: bool,
) -> Result<ScalarLowering, String> {
    let (mut parser, header) = tokens(source, true, None, Some(arity))?;
    if !header.is_empty() {
        return Err("contracts are not supported for scalar programs".into());
    }
    parser.hosts = hosts;
    parser.linked_types = Some(linked);
    if integration {
        parser.check_test_token_budget()?;
        parser.integration_calls_left = Some(crate::testing::MAX_NODES);
    }
    parser.scalar_scoped = parser.tokens.iter().any(|(word, _)| *word == "?");
    parser.program()?;
    Ok(ScalarLowering {
        graph: parser.graph,
        ops: parser.scalar_ops,
        bindings: parser.scalar_bindings,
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
) -> Result<Parser<'a>, String> {
    let (mut parser, header) = tokens(source, composite, arrays, scalars)?;
    parser.hosts = hosts;
    parser.graph.observation_origins = origins;
    if composite && !header.is_empty() {
        return Err("contracts are not supported for composite programs".into());
    }
    parser.program()?;
    parser.graph.set_source_spans(source);
    if let Some(calls) = calls {
        calls.extend(parser.sites.iter().map(|site| ModuleCall {
            name: site.name.to_string(),
            input: site.input.clone(),
            output: site.output.clone(),
            line: site.line,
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

fn tokens(
    source: &str,
    composite: bool,
    arrays: Option<usize>,
    scalars: Option<usize>,
) -> Result<(Parser<'_>, Headers<'_>), String> {
    let scanned = crate::syntax_tree::compound_symbols(
        source,
        source::execution_tokens(source, scalars.is_some())?,
    );
    let mut remaining = scanned.as_slice();
    let mut tokens = Vec::with_capacity(scanned.len());
    let mut token_columns = Vec::with_capacity(scanned.len());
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
            tokens.push(("", i));
            token_columns.push(0..0);
        }
        tokens.extend(row.iter().map(|t| (text(t), i + 1)));
        token_columns.extend(row.iter().map(|t| t.column..t.column + t.span.len()));
    }
    tokens.push(("", source.lines().count().max(1)));
    token_columns.push(0..0);
    let parser = Parser {
        tokens,
        token_columns,
        pos: 0,
        limit: usize::MAX,
        match_depth: 0,
        names: HashMap::new(),
        graph: Graph::default(),
        defs: HashMap::new(),
        functions: vec![],
        argument_depth: 0,
        active: Vec::new(),
        calls: HashMap::new(),
        scope: 0,
        scope_parents: vec![0],
        sites: vec![],
        implicit: None,
        composite,
        products: vec![],
        layout_budget: 65_536,
        options: HashMap::new(),
        arrays,
        array_ops: vec![],
        reshape_owners: HashMap::new(),
        array_signatures: BTreeMap::new(),
        array_events: vec![],
        array_parameters: HashMap::new(),
        array_expansions: 0,
        array_failure: None,
        scalars,
        scalar_ops: vec![],
        scalar_propagates: false,
        scalar_scoped: false,
        scalar_bindings: vec![],
        hosts: None,
        linked_types: None,
        test: None,
        integration_calls_left: None,
    };
    Ok((parser, header))
}

impl<'a> Parser<'a> {
    fn scalar(&mut self, src: Operand, op: ScalarOp, span: SourceSpan) -> Result<Operand, String> {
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
        if self.scalars.is_some() {
            if let Some(op) = TextOp::named(name) {
                return Some(op.arity());
            }
            if Unary::named(name).is_some() || Sum::unary(name).is_some() {
                return Some(1);
            }
        }
        if name == "take" {
            return Some(2);
        }
        primitive(name).map(|_| 1)
    }

    fn starts_argument(&self) -> bool {
        let (word, line) = self.current();
        let next = self.tokens.get(self.pos + 1);
        let signed_literal = self.implicit.is_none()
            && (self.scalars.is_some() || self.arrays.is_some())
            && matches!(word, "-" | "−")
            && next.is_some_and(|&(word, next_line)| {
                next_line == line
                    && self.token_columns[self.pos].end == self.token_columns[self.pos + 1].start
                    && word.starts_with(|c: char| c.is_ascii_digit())
            });
        self.on_callee_line()
            && !matches!(word, "then" | "else" | "and" | "or")
            && next.is_none_or(|&(next, _)| !matches!(next, ":" | "←"))
            && (identifier(word)
                || word.starts_with(|c: char| c.is_ascii_digit())
                || word.starts_with(['"', '\''])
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
            self.argument_depth += 1;
            let result = if parenthesized {
                self.pipeline()
            } else {
                self.atom()
            };
            self.argument_depth -= 1;
            result?
        };
        Ok((value, self.expression_span(start)))
    }

    fn application(
        &mut self,
        name: &'a str,
        mut actuals: Vec<Actual>,
        flowing: Option<Actual>,
        start: usize,
    ) -> Result<Operand, String> {
        let arity = self.arity(name).expect("resolved callee");
        let reserve = usize::from(flowing.is_some());
        let explicit = self.on_callee_line() && self.eat("(");
        if explicit {
            while !self.eat(")") {
                let at = self.pos;
                if actuals.len() + reserve >= arity {
                    return self.extra_argument(name, arity, start, self.token_span(at));
                }
                actuals.push(self.actual(name, actuals.len(), true)?);
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
        } else if actuals.len() + reserve < arity && self.starts_argument() {
            actuals.push(self.actual(name, actuals.len(), false)?);
        } else if arity - actuals.len() == 1
            && flowing.is_none()
            && let Some(input) = self.implicit
        {
            if self.argument_depth > 0 {
                return Err(format!(
                    "line {}: ambiguous implicit input to {name}; write explicit parameters",
                    self.token_span(start).line
                ));
            }
            actuals.push((input, self.token_span(start)));
        }

        if let Some(input) = flowing {
            if actuals.len() == arity {
                return self.extra_argument(name, arity, start, input.1);
            }
            if actuals.len() + 1 < arity {
                return Err(self.missing_arguments(name, arity, actuals.len() + 1, input.1.line));
            }
            actuals.push(input);
        }
        let site = self.expression_span(start);
        if actuals.len() == arity && (arity != 0 || explicit) {
            self.invoke(name, actuals, site, start)
        } else if explicit && actuals.is_empty() {
            Err(self.missing_arguments(name, arity, 0, site.line))
        } else {
            let result = Operand::Function(self.functions.len());
            self.functions.push(Application {
                name,
                actuals,
                site,
            });
            Ok(result)
        }
    }

    fn missing_arguments(&self, name: &str, arity: usize, supplied: usize, line: usize) -> String {
        if arity == 0 {
            format!("line {line}: {name} is nullary; call {name}() explicitly")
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
        name: &str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let ctor = self.linked_types.unwrap().constructors[name].clone();
        let arity = ctor.payload.len();
        let explicit = arity
            .checked_sub(usize::from(flowing.is_some()))
            .ok_or_else(|| format!("line {}: {} takes no arguments", span.line, ctor.case))?;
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
        let args = self.ascribe_arguments(args, &ctor.payload, &span)?;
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
        self.scalar(value, ScalarOp::Ascribe(ty.into()), span.clone())
    }

    fn is_constructor(&self, name: &str) -> bool {
        self.linked_types
            .is_some_and(|linked| linked.constructors.contains_key(name))
    }

    fn is_special_sum_call(&self, name: &str) -> bool {
        self.scalars.is_some()
            && !self.defs.contains_key(name)
            && matches!(name, "None" | "none" | "getOr" | "mapErr" | "tryFold")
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
        if matches!(name, "mapErr" | "tryFold") {
            return self.sum_callback_call(name, flowing, span);
        }
        self.expect("(")?;
        let value = match flowing {
            Some(input) => input,
            None => {
                let input = self.pipeline()?;
                self.expect(",")?;
                input
            }
        };
        let value = self.scalar_value(value, &span)?;
        let fallback = self.pipeline()?;
        self.expect(")")?;
        let fallback = self.scalar_value(fallback, &span)?.slot(span.line)?;
        self.scalar(value, ScalarOp::Sum(Sum::GetOr(fallback)), span)
    }

    fn sum_callback_call(
        &mut self,
        name: &str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        self.expect("(")?;
        let callback_start = self.pos;
        // The first argument is a named callable or a lambda. Locate its end
        // before lowering the remaining arguments in the enclosing scope.
        let mut depth = 0;
        let end = self
            .tokens
            .iter()
            .enumerate()
            .skip(callback_start)
            .find_map(|(i, (word, _))| {
                match *word {
                    "," | ")" if depth == 0 => return Some(i),
                    "(" | "[" | "⟨" => depth += 1,
                    ")" | "]" | "⟩" => depth -= 1,
                    "" => return Some(i),
                    _ => {}
                }
                None
            })
            .ok_or_else(|| format!("line {}: expected callback", span.line))?;
        self.pos = end;
        let seed = if name == "tryFold" {
            self.expect(",")?;
            let seed = self.pipeline()?;
            Some(self.scalar_value(seed, &span)?)
        } else {
            None
        };
        let input = if let Some(input) = flowing {
            input
        } else {
            self.expect(",")?;
            self.pipeline()?
        };
        self.expect(")")?;
        let input = self.scalar_value(input, &span)?;
        let resume = self.pos;
        self.pos = callback_start;
        let mut arguments = vec![];
        let body = self.lazy_block(|p| {
            if let Some(seed) = seed {
                arguments.push(p.scalar(seed, ScalarOp::FoldState, span.clone())?);
                arguments.push(p.scalar(input, ScalarOp::FoldItem, span.clone())?);
            } else {
                arguments.push(p.scalar(input, ScalarOp::MapErrInput, span.clone())?);
            }
            p.invoke_sum_callback(&arguments, &span)
        })?;
        if self.pos != end {
            return Err(format!(
                "line {}: expected the end of the {name} callback",
                span.line
            ));
        }
        self.pos = resume;
        let op = if let Some(seed) = seed {
            ScalarOp::TryFold {
                seed: seed.slot(span.line)?,
                arguments: [arguments[0].slot(span.line)?, arguments[1].slot(span.line)?],
                body,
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
        args: &[Operand],
        span: &SourceSpan,
    ) -> Result<Operand, String> {
        let mut params = vec![];
        if self.eat("(") {
            params.push(self.name()?);
            while self.eat(",") {
                params.push(self.name()?);
            }
            self.expect(")")?;
            self.expect("↦")?;
        } else {
            let start = self.pos;
            let name = self.name()?;
            if self.eat("↦") {
                params.push(name);
            } else {
                let site = self.token_span(start);
                if let [arg] = args
                    && !self.names.contains_key(name)
                    && self.is_constructor(name)
                {
                    return self.constructor_call(name, Some(*arg), site);
                }
                let (name, mut actuals) = match self.names.get(name) {
                    Some(&Operand::Function(index)) => {
                        let function = self.functions[index].clone();
                        (function.name, function.actuals)
                    }
                    Some(_) => return Err(format!("line {}: {name} is not a function", site.line)),
                    None => (name, vec![]),
                };
                if self.arity(name) != Some(actuals.len() + args.len()) {
                    return Err(format!(
                        "line {}: expected a callback accepting {} arguments, got {name}",
                        site.line,
                        args.len()
                    ));
                }
                actuals.extend(args.iter().map(|&arg| (arg, site.clone())));
                let result = self.invoke(name, actuals, site.clone(), start)?;
                return self.scalar_value(result, &site);
            }
        }
        if params.len() != args.len() {
            return Err(format!(
                "line {}: callback expects {} parameters",
                span.line,
                args.len()
            ));
        }
        let saved = (self.names.clone(), self.implicit.take());
        for (i, (&name, &arg)) in params.iter().zip(args).enumerate() {
            if params[..i].contains(&name) {
                return Err(format!(
                    "line {}: duplicate lambda parameter {name}",
                    span.line
                ));
            }
            self.names.insert(name, arg);
        }
        let outer = std::mem::take(&mut self.scalar_propagates);
        let start = self.graph.nodes.len();
        let result = self.pipeline()?;
        let result = self.finish_scalar_boundary(start, result, span, outer)?;
        (self.names, self.implicit) = saved;
        self.scalar_value(result, span)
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
        self.scalar(
            value,
            ScalarOp::Sum(Sum::Propagate),
            self.token_span(postfix),
        )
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

    fn array(&mut self, a: Operand, op: ArrayOp, line: usize) -> Result<Operand, String> {
        let a = a.slot(line)?;
        let i = self.array_ops.len();
        if matches!(op, ArrayOp::Reshape(_)) {
            self.reshape_owners.insert(i, *self.active.last().unwrap());
        }
        self.array_ops.push(op);
        self.graph
            .push(a, Op::Stage(Stage::Array(i)), line)
            .map(Operand::Slot)
    }

    fn axis(&mut self) -> Result<usize, String> {
        self.array_natural("zero-based axis")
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
            self.graph.nodes[id - 1].helper_depth = self.active.len().saturating_sub(1);
        }
        Ok(Operand::Slot(id))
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
            Err(format!("line {line}: expected {token}, found '{found}'"))
        }
    }

    fn name(&mut self) -> Result<&'a str, String> {
        let (name, line) = self.current();
        if !identifier(name) {
            return Err(format!("line {line}: expected a name, found '{name}'"));
        }
        self.pos += 1;
        Ok(name)
    }

    fn product(&mut self, product: Product<'a, Operand>) -> Operand {
        let id = Operand::Product(self.products.len());
        self.products.push(product);
        id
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
            Operand::Slot(_) | Operand::Function(_) | Operand::TakeCount(_) => None,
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
        let mut lowered = Vec::with_capacity(parts.len());
        for part in parts {
            lowered.push(match part {
                source::TextPart::Text(text) => Interpolation::Text(text),
                source::TextPart::Path { fields, span: path } => {
                    let mut site = span.clone();
                    site.start += path.start;
                    site.end = span.start + path.end;
                    let name = fields[0];
                    let mut value = *self.names.get(name).ok_or_else(|| {
                        format!("line {line}: interpolation requires a local binding, got {name}")
                    })?;
                    for field in &fields[1..] {
                        value = self.project(value, field, site.clone())?;
                    }
                    Interpolation::Value(self.scalar_value(value, &site)?.slot(line)?)
                }
            });
        }
        self.scalar(Operand::Slot(0), ScalarOp::Interpolate(lowered), span)
    }

    fn record<T>(
        &mut self,
        mut field: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<Product<'a, T>, String> {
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
        Ok(Product::Record(fields))
    }

    fn atom(&mut self) -> Result<Operand, String> {
        let start = self.pos;
        let (name, line) = self.current();
        if self.test.is_some() {
            self.mark_test_coverage(line, false);
        }
        let numeric = |word: &str| word.starts_with(|c: char| c.is_ascii_digit());
        let mut id = if self.eat("match") {
            self.match_expression(start)?
        } else if self.eat("if") {
            if self.scalars.is_none() {
                return Err(format!(
                    "line {line}: if needs a scalar entry signature and a scalar Bool condition"
                ));
            }
            let condition = self.pipeline()?;
            self.expect("then")?;
            let yes = self.lazy_block(Self::pipeline)?;
            self.expect("else")?;
            let no = self.lazy_block(Self::pipeline)?;
            self.scalar(
                condition,
                ScalarOp::Select {
                    arms: [yes, no],
                    lazy: true,
                },
                self.token_span(start),
            )?
        } else if self.test.is_some() && self.test_literal_start(name) {
            self.test_literal()?
        } else if self.scalars.is_some() && self.eat("[") {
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
            )?
        } else if self.scalars.is_some() && name.starts_with("f\"") {
            self.pos += 1;
            self.interpolate(name, self.token_span(start))?
        } else if self.scalars.is_some() && name.starts_with(['"', '\'']) {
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
            let x = source::real(self.current().0, negative)
                .map_err(|e| format!("line {line}: {e}"))?;
            self.pos += 1;
            self.array(Operand::Slot(0), ArrayOp::Literal(x), line)?
        } else if name == "∑" {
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
            )?
        } else if self.eat("⟨") {
            let fields = self.record(Self::pipeline)?;
            self.product(fields)
        } else if self.eat("(") {
            if self.eat(")") {
                if self.scalars.is_some() {
                    self.scalar(Operand::Slot(0), ScalarOp::unit(), self.token_span(start))?
                } else if self.test.is_some() {
                    self.test_node(crate::testing::Node::Tuple(vec![]), self.token_span(start))?
                } else {
                    self.product(Product::Tuple(vec![]))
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
                        self.test_node(crate::testing::Node::Tuple(slots), self.token_span(start))?
                    } else {
                        self.product(Product::Tuple(values))
                    }
                } else {
                    self.expect(")")?;
                    first
                }
            }
        } else {
            self.name()?;
            if let Some(&id) = self.names.get(name) {
                if let Operand::Function(index) = id
                    && ((self.on_callee_line() && self.current().0 == "(")
                        || self.starts_argument())
                {
                    let function = self.functions[index].clone();
                    self.application(function.name, function.actuals, None, start)?
                } else {
                    id
                }
            } else if name == "where" && !self.defs.contains_key(name) {
                if self.scalars.is_none() {
                    return Err(format!(
                        "line {line}: where currently needs a scalar entry signature"
                    ));
                }
                self.expect("(")?;
                let condition = self.pipeline()?;
                self.expect(",")?;
                let yes = self.pipeline()?.slot(line)?;
                self.expect(",")?;
                let no = self.pipeline()?.slot(line)?;
                self.expect(")")?;
                let end = self.graph.nodes.len();
                self.scalar(
                    condition,
                    ScalarOp::Select {
                        arms: [yes, no].map(|result| Block {
                            steps: end..end,
                            result,
                        }),
                        lazy: false,
                    },
                    self.token_span(start),
                )?
            } else if self.scalars.is_some() && name == "toInt" && self.eat("[") {
                let op = self.range_conversion()?;
                self.expect("(")?;
                let input = self.pipeline()?;
                self.expect(")")?;
                self.scalar(input, ScalarOp::Unary(op), self.token_span(start))?
            } else if self.scalars.is_some() && name == "quotient" {
                self.expect("(")?;
                let left = self.pipeline()?;
                self.expect(",")?;
                let right = self.pipeline()?;
                self.expect(")")?;
                self.scalar(
                    left,
                    ScalarOp::quotient(right.slot(line)?),
                    self.token_span(start),
                )?
            } else if self.arrays.is_some() && name == "grad" && self.eat("(") {
                let loss = self.pipeline()?;
                self.expect(",")?;
                let target = self.pipeline()?;
                self.expect(")")?;
                self.array(target, ArrayOp::Grad(loss.slot(line)?), line)?
            } else if self.arrays.is_some()
                && matches!(name, "embedding" | "crossEntropy" | "causalSoftmax")
                && self.eat("(")
            {
                let x = self.pipeline()?;
                let op = if name == "causalSoftmax" {
                    ArrayOp::Causal
                } else {
                    self.expect(",")?;
                    let ids = self.pipeline()?;
                    if name == "embedding" {
                        ArrayOp::Embedding(ids.slot(line)?)
                    } else {
                        ArrayOp::CrossEntropy(ids.slot(line)?)
                    }
                };
                self.expect(")")?;
                self.array(x, op, line)?
            } else if self.arrays.is_some() && name == "attention" && self.eat("(") {
                let q = self.pipeline()?;
                self.expect(",")?;
                let k = self.pipeline()?;
                self.expect(",")?;
                let v = self.pipeline()?;
                self.expect(")")?;
                self.array(q, ArrayOp::Attention(k.slot(line)?, v.slot(line)?), line)?
            } else if self.arrays.is_some() && name == "einsum" && self.eat("[") {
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
                self.array(a, ArrayOp::Contract(labels, output, b), line)?
            } else if self.composite && name == "pair" && !self.defs.contains_key(name) {
                self.expect("(")?;
                let first = self.pipeline()?;
                self.expect(",")?;
                let second = self.pipeline()?;
                self.expect(")")?;
                self.product(Product::Record(vec![("first", first), ("second", second)]))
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
            } else if self.test.is_some() && self.test_callable(name) {
                self.test_atom_call(name, self.token_span(start))?
            } else if self.is_constructor(name) {
                self.constructor_call(name, None, self.token_span(start))?
            } else if self.is_special_sum_call(name) {
                self.sum_call(name, None, self.token_span(start))?
            } else if self.arity(name).is_some() {
                self.application(name, vec![], None, start)?
            } else {
                return Err(format!("line {line}: unknown binding {name}"));
            }
        };
        loop {
            let postfix = self.pos;
            if let Operand::Function(index) = id
                && self.on_callee_line()
                && self.current().0 == "("
            {
                let function = self.functions[index].clone();
                id = self.application(function.name, function.actuals, None, start)?;
                continue;
            }
            if self.scalars.is_some() && self.eat("?") {
                id = self.propagate(id, postfix)?;
                continue;
            }
            if self.scalars.is_some() && self.eat("[") {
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
            let arg = self.arithmetic(3)?;
            self.scalar(arg, ScalarOp::Unary(Unary::Neg), self.token_span(start))?
        } else {
            self.atom()?
        };
        loop {
            let (token, line) = self.current();
            if self.arrays.is_some() && token == "@" && min <= 2 {
                self.pos += 1;
                let b = self.arithmetic(3)?;
                id = self.array(id, ArrayOp::Matmul(b.slot(line)?), line)?;
                continue;
            }
            let (op, prec) = match token {
                "+" => (Binary::Add, 1),
                "-" | "−" => (Binary::Sub, 1),
                "*" | "×" => (Binary::Mul, 2),
                "/" | "÷" => (Binary::Div, 2),
                _ => break,
            };
            if prec < min {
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

    fn comparison_link(&mut self, lhs: Operand) -> Result<(Operand, Operand), String> {
        let token = self.current().0;
        let span = self.token_span(self.pos);
        self.pos += 1;
        let lhs = self.scalar_value(lhs, &span)?;
        let rhs = self.arithmetic(1)?;
        let rhs = self.scalar_value(rhs, &span)?;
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
                "toInt" if self.scalars.is_some() && self.eat("[") => {
                    let op = self.range_conversion()?;
                    id = self.scalar(id, ScalarOp::Unary(op), self.token_span(start))?;
                    continue;
                }
                name @ ("exp" | "sqrt" | "softmax" | "layerNorm") if self.arrays.is_some() => {
                    let op = match name {
                        "exp" => ArrayOp::Unary("exp"),
                        "sqrt" => ArrayOp::Unary("sqrt"),
                        "softmax" => ArrayOp::Normalize(self.axis()?, false),
                        _ => ArrayOp::Normalize(self.axis()?, true),
                    };
                    id = self.array(id, op, line)?;
                    continue;
                }
                name @ ("transpose" | "swapAxes" | "sliceAxis" | "compact" | "sumAxis"
                | "reshape" | "flatten")
                    if self.arrays.is_some() =>
                {
                    let op = match name {
                        "transpose" => ArrayOp::Transpose,
                        "swapAxes" => ArrayOp::Swap(self.axis()?, self.axis()?),
                        "sliceAxis" => ArrayOp::Slice(
                            self.axis()?,
                            self.array_natural("slice start")?,
                            self.array_natural("slice end")?,
                        ),
                        "compact" => ArrayOp::Compact,
                        "sumAxis" => ArrayOp::Reduce(self.axis()?),
                        "flatten" => ArrayOp::Flatten,
                        _ => {
                            self.expect("[")?;
                            let mut dims = vec![];
                            loop {
                                let dim = self.current().0;
                                if dim == "_" || identifier(dim) {
                                    dims.push(dim.to_string());
                                } else if let Ok(n) = source::natural(dim) {
                                    dims.push(n.to_string());
                                } else {
                                    return Err(format!("line {line}: expected dimension"));
                                }
                                self.pos += 1;
                                if self.eat("]") {
                                    break;
                                }
                                self.expect(",")?;
                            }
                            ArrayOp::Reshape(dims)
                        }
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
                        k = source::natural(self.current().0)
                            .ok()
                            .filter(|&n| n > 0)
                            .ok_or_else(|| {
                                format!("line {line}: {name} expects a positive width")
                            })?;
                        self.pos += 1;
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

    // Read glyphs in source order, then connect each chain right to left.
    fn glyph_chain(&mut self) -> Result<Vec<(Op, SourceSpan)>, String> {
        let mut chain = Vec::new();
        loop {
            let start = self.pos;
            let (token, line) = self.current();
            let op = match token {
                "∏" => Op::Product,
                "⍖" | "⍏" => Op::KeysByCount {
                    descending: token == "⍖",
                },
                "↑" => {
                    self.pos += 1;
                    Op::Take(
                        source::natural(self.current().0)
                            .map_err(|_| format!("line {line}: ↑ expects a nonnegative integer"))?,
                    )
                }
                "⊕" => {
                    self.pos += 1;
                    self.expect("⧻")?;
                    let span = self.observed_span(start, self.token_span(start));
                    chain.push((Op::Frequencies, span));
                    continue;
                }
                _ => break,
            };
            self.pos += 1;
            chain.push((op, self.observed_span(start, self.token_span(start))));
        }
        if chain.is_empty() {
            return Err(format!(
                "line {}: expected a glyph operation",
                self.current().1
            ));
        }
        Ok(chain)
    }

    fn lower_chain(&mut self, input: usize, chain: Vec<(Op, SourceSpan)>) -> Result<usize, String> {
        let line = self.current().1;
        chain
            .into_iter()
            .rev()
            .try_fold(Operand::Slot(input), |id, (op, span)| {
                self.push_at(id, op, span)
            })?
            .slot(line)
    }

    fn glyph_body(&mut self) -> Result<(), String> {
        if !self.eat("⟨") {
            let chain = self.glyph_chain()?;
            let id = self.lower_chain(0, chain)?;
            self.graph.outputs.push(("result".into(), id));
            return Ok(());
        }
        let mut branches = Vec::new();
        loop {
            let line = self.current().1;
            let field = self.name()?;
            if branches.iter().any(|(name, _)| *name == field) {
                return Err(format!("line {line}: duplicate field {field}"));
            }
            self.expect(":")?;
            branches.push((field, self.glyph_chain()?));
            if self.eat("⟩") {
                break;
            }
            self.expect("∥")?;
        }
        let shared = if self.current().0.is_empty() {
            0
        } else {
            let chain = self.glyph_chain()?;
            self.lower_chain(0, chain)?
        };
        for (field, chain) in branches {
            let id = self.lower_chain(shared, chain)?;
            self.graph.outputs.push((field.into(), id));
        }
        self.graph.record_result = true;
        Ok(())
    }

    fn apply_stage(
        &mut self,
        name: &'a str,
        input: Operand,
        start: usize,
        input_start: usize,
    ) -> Result<Operand, String> {
        let stage = self.token_span(start);
        let (name, actuals) = match self.names.get(name) {
            Some(&Operand::Function(index)) => {
                let function = self.functions[index].clone();
                (function.name, function.actuals)
            }
            Some(_) => return Err(format!("line {}: {name} is not a function", stage.line)),
            None if self.test.is_some()
                && self.test_callable(name)
                && primitive(name).is_none() =>
            {
                return self.test_call(name, vec![input], stage);
            }
            None if self.arity(name).is_some() => (name, vec![]),
            None if name == "sqrt" && self.arrays.is_none() => {
                return Err(format!(
                    "line {}: sqrt requires an F32 or Real array entry signature",
                    stage.line
                ));
            }
            None => return Err(format!("line {}: unknown stage {name}", stage.line)),
        };
        let mut span = self.token_span(input_start);
        let end = self.token_span(start - 2);
        if span.line == end.line {
            span.end = end.end;
        }
        self.application(name, actuals, Some((input, span)), start)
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
        if self.defs.contains_key(name) {
            return self.expand(name, args, site);
        }
        if let Some(&op) = self.hosts.and_then(|hosts| hosts.get(name)) {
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
        if self.scalars.is_some() {
            if let Some(op) = Sum::unary(name) {
                let value = self.scalar_value(args[0].0, &site)?;
                return self.scalar(value, ScalarOp::Sum(op), site);
            }
            if let Some(op) = TextOp::named(name) {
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
        self.push_at(
            args[0].0,
            primitive(name).expect("resolved primitive"),
            site,
        )
    }

    fn expand(
        &mut self,
        name: &'a str,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let line = site.line;
        if self.active.contains(&name) {
            let chain = self
                .active
                .iter()
                .copied()
                .chain([name])
                .collect::<Vec<_>>()
                .join(" → ");
            return Err(format!("line {line}: recursive call to {name} ({chain})"));
        }
        if self.arrays.is_some() && self.active.len() >= 64 {
            return Err(format!(
                "line {line}: array helper expansion exceeds 64 nested calls"
            ));
        }
        if self.array_signatures.len() > 1 {
            self.array_expansions += 1;
            if self.array_expansions > 4096 {
                return Err(format!(
                    "line {line}: typed array program exceeds 4096 expanded helper calls"
                ));
            }
        }
        if let Some(left) = &mut self.integration_calls_left {
            *left = left
                .checked_sub(1)
                .filter(|_| self.active.len() < 64)
                .ok_or_else(|| format!("line {line}: integration test exceeds its call budget"))?;
        }
        let def = &self.defs[name];
        let start = def.body;
        let params = def.parameters.clone();
        let values: Vec<_> = args.into_iter().map(|(arg, _)| arg).collect();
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
            && self.array_signatures.len() <= 1;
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
        let before = self.graph.nodes.len();
        let typed = self
            .linked_types
            .and_then(|linked| linked.helpers.get(name))
            .cloned();
        let bound = if let Some((types, _)) = &typed {
            self.ascribe_arguments(values, types, &site)?
        } else {
            values
        };
        let saved = (
            self.pos,
            std::mem::take(&mut self.names),
            self.implicit,
            self.limit,
        );
        let options = std::mem::take(&mut self.options);
        let argument_depth = std::mem::take(&mut self.argument_depth);
        let outer_propagation = std::mem::take(&mut self.scalar_propagates);
        let body_start = self.graph.nodes.len();
        self.pos = start;
        self.limit = usize::MAX;
        self.active.push(name);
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
        self.implicit = None;
        if let Some(params) = params {
            for (param, arg) in params.into_iter().zip(bound) {
                self.names.insert(param, arg);
                if let Operand::Slot(slot) = arg {
                    self.graph.names.push((param.into(), header, slot));
                }
            }
        } else {
            self.implicit = Some(bound[0]);
        }
        while self.binding_head() {
            self.binding()?;
        }
        let mut result = self.pipeline()?;
        if let Some((_, ty)) = &typed {
            result = self.ascribe(result, ty, &site)?;
        }
        result = self.finish_scalar_boundary(body_start, result, &site, outer_propagation)?;
        if let (Some(origins), Some(expansion)) = (&mut self.graph.observation_origins, expansion) {
            origins.parent = origins.calls[expansion].parent;
        }
        self.graph.call_span = previous_call;
        self.end()?;
        if let Operand::Slot(result) = result {
            self.graph.names.push((name.into(), header, result));
        }
        self.active.pop();
        (self.pos, self.names, self.implicit, self.limit) = saved;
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
            line,
            input,
            output,
            start: before,
            end: self.graph.nodes.len(),
        });
        Ok(result)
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
                let mut p = self.name()?;
                while self.composite && self.eat(",") {
                    params.push(p);
                    let value = self.name()?;
                    if params.contains(&value) {
                        return Err(format!("line {line}: duplicate parameter {value}"));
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
            let definition = Definition {
                body: self.pos,
                parameters: has_parens.then(|| explicit.clone()),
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
                let actual = if has_parens { explicit } else { vec!["_"] };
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
        self.active.push(entry);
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
                for (i, p) in params.into_iter().enumerate() {
                    self.names.insert(p, slot);
                    self.graph.names.push((p.into(), header, slot.slot(line)?));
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
                if let Some(p) = param {
                    self.graph.names.push((p.into(), header, slot.slot(line)?));
                }
                self.bind(param, slot)?;
                self.named_body()?;
                self.end()?;
                return Ok(());
            }
        } else if self.arity(entry) != Some(1) {
            return Err("entry must take one vector".into());
        }
        if self.integration_calls_left.is_some() {
            self.integration_body()?;
            return self.end();
        }
        let first = if self.current().0 == "⟨" {
            self.tokens.get(self.pos + 3).map_or("", |t| t.0)
        } else {
            self.current().0
        };
        if param.is_none() && matches!(first, "∏" | "↑" | "⍖" | "⍏" | "⊕") {
            self.glyph_body()?;
        } else {
            if let Some(p) = param {
                self.graph.names.push((p.into(), header, 0));
            }
            self.bind(param, Operand::Slot(0))?;
            self.named_body()?;
        }
        self.end()?;
        Ok(())
    }

    fn end(&self) -> Result<(), String> {
        let (extra, line) = self.current();
        if !extra.is_empty() {
            return Err(format!("line {line}: unexpected '{extra}'"));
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
            Pattern::Product(self.record(Self::pattern)?)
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
        line: usize,
    ) -> Result<(), String> {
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
                if let Operand::Slot(slot) = value {
                    self.graph.names.push((name.into(), line, slot));
                }
                if let Some(origins) = &mut self.graph.observation_origins
                    && origins.bindings_only
                {
                    origins.bindings.push(crate::observe::values::Binding {
                        owner: self.active.last().unwrap().to_string(),
                        name: name.into(),
                        slot: match value {
                            Operand::Slot(slot) => Some(slot),
                            Operand::Product(_) | Operand::Function(_) | Operand::TakeCount(_) => {
                                None
                            }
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
                let Some(parts) = self.product_parts(value) else {
                    return Err(mismatch());
                };
                match (pattern, parts) {
                    (Product::Tuple(patterns), Product::Tuple(values))
                        if patterns.len() == values.len() =>
                    {
                        patterns
                            .into_iter()
                            .zip(values)
                            .try_for_each(|(p, v)| self.bind_pattern(p, v, line))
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
                            .try_for_each(|((_, p), (_, v))| self.bind_pattern(p, v, line))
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

    fn bind(&mut self, param: Option<&'a str>, arg: Operand) -> Result<(), String> {
        self.implicit = if let Some(p) = param {
            self.names.insert(p, arg);
            None
        } else if self.scalars == Some(0) && self.active.len() == 1 {
            None
        } else {
            Some(arg)
        };
        while self.binding_head() {
            self.binding()?;
        }
        Ok(())
    }

    fn binding(&mut self) -> Result<(), String> {
        let line = self.current().1;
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
        let id = self.pipeline()?;
        self.bind_pattern(pattern, id, line)
    }

    fn named_body(&mut self) -> Result<(), String> {
        let value = self.pipeline()?;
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

    fn integration_body(&mut self) -> Result<(), String> {
        let mut last_assertion = None;
        while !self.current().0.is_empty() {
            let span = self.token_span(self.pos);
            if self.eat("assert") {
                let condition = self.pipeline()?;
                let condition = self.scalar_value(condition, &span)?;
                last_assertion =
                    Some(self.scalar(condition, ScalarOp::Unary(Unary::Assert), span)?);
            } else if self.binding_head() {
                self.binding()?;
            } else {
                return Err(format!("line {}: expected a binding or assert", span.line));
            }
        }
        let assertion =
            last_assertion.ok_or("an integration test must contain an explicit assertion")?;
        self.graph
            .outputs
            .push(("result".into(), assertion.slot(1)?));
        Ok(())
    }

    // Shared bindings can describe exponentially many output paths. Charge
    // the expanded layout across all call sites, including empty products.
    fn layout(&mut self, value: Operand) -> Result<Layout<usize>, String> {
        self.expand_layout(value, 0, false)
    }

    fn call_layout(&mut self, value: Operand) -> Result<Layout<usize>, String> {
        self.expand_layout(value, 0, true)
    }

    fn expand_layout(
        &mut self,
        value: Operand,
        depth: usize,
        metadata: bool,
    ) -> Result<Layout<usize>, String> {
        if depth >= 96 {
            return Err("product layout nesting is too deep".into());
        }
        self.layout_budget = self
            .layout_budget
            .checked_sub(1)
            .ok_or("expanded product layout exceeds 65536 members")?;
        Ok(match value {
            Operand::Slot(slot) => Layout::Leaf(slot),
            Operand::TakeCount(_) => unreachable!("take count is consumed by its primitive"),
            // Calls may pass static functions, which have no runtime slots.
            Operand::Function(_) if metadata => Layout::Tuple(vec![]),
            Operand::Function(index) => {
                let function = &self.functions[index];
                let arity = self.arity(function.name).unwrap();
                if self.implicit.is_some() && arity == function.actuals.len() + 1 {
                    return Err(format!(
                        "line {}: ambiguous implicit input to {}; write explicit parameters",
                        function.site.line, function.name
                    ));
                }
                let message = self.missing_arguments(
                    function.name,
                    arity,
                    function.actuals.len(),
                    function.site.line,
                );
                return Err(message);
            }
            Operand::Product(id) => {
                let parts = self.products[id].clone();
                let mut child = |field| self.expand_layout(field, depth + 1, metadata);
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
fn same_graph_across_views() {
    let named = parse(include_str!("../examples/day1.tes")).unwrap();
    let compact = parse(include_str!("../examples/day1-glyph.tes")).unwrap();
    assert_eq!(named.outputs, compact.outputs);
    assert_eq!(named.nodes.len(), compact.nodes.len());
    for (a, b) in named.nodes.iter().zip(&compact.nodes) {
        assert_eq!((&a.op, a.source), (&b.op, b.source));
    }
    for xs in [vec![5, 5, 2, 3, 3, 3, 1, 7], vec![2, 3, 5, 7]] {
        assert_eq!(
            named.run(xs.clone(), true).unwrap(),
            compact.run(xs, true).unwrap()
        );
    }
    for (graph, line) in [(named, 3), (compact, 1)] {
        let err = graph.run(vec![2, 2, 3], false).unwrap_err();
        assert!(err.contains(&format!("line {line}: take 3 requires length ≥ 3, got 2")));
    }
}

#[test]
fn glyph_edits() {
    let graph = parse("f ← ⟨a: ↑2 ⍏ ∥ b: ↑1 ⍖⟩ ⊕⧻").unwrap();
    assert_eq!(
        graph.run(vec![4, 2, 3, 4], false).unwrap(),
        "⟨a: [2, 3], b: [4]⟩"
    );
    assert_eq!(
        parse("f ← ∏↑2").unwrap().run(vec![2, 3, 5], false).unwrap(),
        "⟨result: 6⟩"
    );
    for bad in ["↑", "⊕", "∏ ⊕⧻", "∏ junk", "⟨a:∏ ∥ a:∏⟩", "⟨a:∏ ∥⟩"]
    {
        let err = parse(&format!("f ←\n{bad}")).err().unwrap();
        assert!(err.contains("line 2"), "{err}");
    }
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
