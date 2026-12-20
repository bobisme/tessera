use super::composite::scalars::{Block, ScalarOp, TextOp, Unary};
use super::composite::{arrays::ArrayOp, stages::Stage};
use super::{Binary, Graph, Op, SourceSpan};
use crate::modules::HostOp;
use crate::modules::variants::LinkedTypes;
#[cfg(test)]
use crate::parse;
use crate::products::Layout;
use crate::source::{self, Kind, identifier};
use std::collections::{BTreeMap, HashMap};

mod testing;
pub(crate) use testing::{TestHelper, lower_test};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Operand {
    Slot(usize),
    Product(usize),
}

impl Operand {
    fn slot(self, line: usize) -> Result<usize, String> {
        match self {
            Self::Slot(slot) => Ok(slot),
            Self::Product(_) => Err(format!("line {line}: operation does not accept a product")),
        }
    }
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
    names: HashMap<&'a str, Operand>,
    graph: Graph,
    defs: HashMap<&'a str, (usize, Option<&'a str>)>,
    scalar_parameters: HashMap<&'a str, Vec<&'a str>>,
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
    functional: HashMap<&'a str, &'a str>,
    function: Option<(&'a str, &'a str)>,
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
) -> Result<(Graph, Vec<ScalarOp>), String> {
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
    parser.program()?;
    Ok((parser.graph, parser.scalar_ops))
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
        names: HashMap::new(),
        graph: Graph::default(),
        defs: HashMap::new(),
        scalar_parameters: HashMap::new(),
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
        functional: HashMap::new(),
        function: None,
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

    fn host_call(
        &mut self,
        op: HostOp,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let remaining = op.arity() - usize::from(flowing.is_some());
        let mut args = [None; 2];
        if remaining > 0 {
            self.expect("(")?;
            for (i, slot) in args.iter_mut().take(remaining).enumerate() {
                if i > 0 {
                    self.expect(",")?;
                }
                *slot = Some(self.pipeline()?);
            }
            self.expect(")")?;
        }
        // Flowing input was evaluated first, but binds the last parameter.
        if let Some(input) = flowing {
            args[remaining] = Some(input);
        }
        let [Some(first), second] = args else {
            unreachable!("host operation has an argument")
        };
        let second = second.map(|arg| arg.slot(span.line)).transpose()?;
        self.scalar(first, ScalarOp::Host(op, second), span)
    }

    fn text_call(
        &mut self,
        op: TextOp,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let explicit = op.arity() - usize::from(flowing.is_some());
        let mut args = [None; 2];
        if self.eat("(") {
            for (i, arg) in args.iter_mut().take(op.arity() - 1).enumerate() {
                let value = self.pipeline()?;
                *arg = Some(self.scalar_value(value, &span)?.slot(span.line)?);
                if i + 1 < explicit {
                    self.expect(",")?;
                }
            }
            let value = if let Some(value) = flowing {
                value
            } else {
                self.pipeline()?
            };
            self.expect(")")?;
            let value = self.scalar_value(value, &span)?;
            return self.scalar(value, ScalarOp::Text(op, args), span);
        }
        match (explicit, flowing) {
            (0, Some(value)) => self.scalar(value, ScalarOp::Text(op, args), span),
            (1, None) => {
                let value = if let Some(input) = self.implicit {
                    input
                } else {
                    self.atom()?
                };
                self.scalar(value, ScalarOp::Text(op, args), span)
            }
            _ => Err(format!(
                "line {}: expected {explicit} arguments in parentheses",
                span.line
            )),
        }
    }

    fn scalar_helper_call(
        &mut self,
        name: &'a str,
        flowing: Option<Operand>,
        span: SourceSpan,
    ) -> Result<Operand, String> {
        let arity = self.scalar_parameters[name].len();
        // Preserve the existing `value → apply(callback)` form when the
        // parenthesized name denotes a function rather than a local value.
        if arity == 2
            && let Some(input) = flowing
            && let [("(", _), (callback, _), (")", _), ..] = &self.tokens[self.pos..]
            && !self.names.contains_key(callback)
        {
            let callback = self.resolve(callback);
            if self.defs.contains_key(callback) || primitive(callback).is_some() {
                return self.call(name, input, span);
            }
        }
        let explicit = arity
            .checked_sub(usize::from(flowing.is_some()))
            .ok_or_else(|| format!("line {}: {name} takes no arguments", span.line))?;
        if !self.eat("(") {
            return Err(format!(
                "line {}: expected {explicit} arguments in parentheses",
                span.line
            ));
        }
        let mut args = Vec::with_capacity(arity);
        for i in 0..explicit {
            if i > 0 {
                self.expect(",")?;
            }
            args.push(self.pipeline()?);
        }
        self.expect(")")?;
        args.extend(flowing);
        let input = self.product(Product::Tuple(args));
        self.call_with_arguments(name, input, span, true)
    }

    fn array_helper_call(
        &mut self,
        name: &'a str,
        flowing: Option<(Operand, SourceSpan)>,
        start: usize,
    ) -> Result<Operand, String> {
        let (arity, _) = self.array_signatures[name];
        let explicit = arity - usize::from(flowing.is_some());
        let mut args = Vec::with_capacity(arity);
        if self.eat("(") {
            while !self.eat(")") {
                let at = self.pos;
                if args.len() == explicit {
                    let span = self.token_span(at);
                    return self.array_call_error(
                        name,
                        self.expression_span(start),
                        format!("extra argument {}", arity + 1),
                        vec![span],
                    );
                }
                let value = self.pipeline()?;
                args.push((value, self.expression_span(at)));
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
        } else if explicit == 1 && flowing.is_none() {
            let at = self.pos;
            if let Some(input) = self.implicit {
                args.push((input, self.token_span(start)));
            } else if !matches!(self.current().0, "" | ")" | "," | "∥" | "⟩") {
                let value = self.atom()?;
                args.push((value, self.expression_span(at)));
            }
        }
        args.extend(flowing);
        let site = self.expression_span(start);
        self.invoke_array_helper(name, args, site)
    }

    fn invoke_array_helper(
        &mut self,
        name: &'a str,
        args: Vec<(Operand, SourceSpan)>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let (arity, _) = self.array_signatures[name];
        if args.len() != arity {
            return self.array_call_error(
                name,
                site,
                format!("helper expects {arity} arguments, got {}", args.len()),
                vec![],
            );
        }
        if let Some((index, (_, span))) = args
            .iter()
            .enumerate()
            .find(|(_, (arg, _))| matches!(arg, Operand::Product(_)))
        {
            return self.array_call_error(
                name,
                site,
                format!("argument {} expects an array, got a product", index + 1),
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
        let input = self.product(Product::Tuple(
            args.into_iter().map(|(arg, _)| arg).collect(),
        ));
        let result = self.call_with_arguments(name, input, site, true)?;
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
        let (n, line) = self.current();
        let axis =
            source::natural(n).map_err(|_| format!("line {line}: expected zero-based axis"))?;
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
        self.tokens[self.pos]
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
            Operand::Slot(_) => None,
        }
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
        let mut id = if self.eat("if") {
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
                id
            } else if let Some(&op) = self.hosts.and_then(|hosts| hosts.get(name)) {
                self.host_call(op, None, self.token_span(start))?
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
            } else if self.array_parameters.contains_key(name) {
                self.array_helper_call(name, None, start)?
            } else if self.is_constructor(name) {
                self.constructor_call(name, None, self.token_span(start))?
            } else if self.scalar_parameters.contains_key(name) {
                self.scalar_helper_call(name, None, self.token_span(start))?
            } else if self.scalars.is_some()
                && !self.defs.contains_key(name)
                && let Some(op) = TextOp::named(name)
            {
                self.text_call(op, None, self.token_span(start))?
            } else if primitive(name).is_some()
                || (self.scalars.is_some() && Unary::named(name).is_some())
                || self.defs.contains_key(name)
                || self.function.is_some_and(|(param, _)| name == param)
            {
                let arg = if self.eat("(") {
                    if self.current().0 == ")" {
                        return Err(format!("line {line}: {name} expects one argument"));
                    }
                    let arg = self.pipeline()?;
                    if self.current().0 == "," {
                        return Err(format!("line {line}: {name} expects one argument"));
                    }
                    self.expect(")")?;
                    arg
                } else if let Some(arg) = self.implicit {
                    arg
                } else {
                    self.atom()?
                };
                self.call(name, arg, self.observed_span(start, self.token_span(start)))?
            } else {
                return Err(format!("line {line}: unknown binding {name}"));
            }
        };
        loop {
            let postfix = self.pos;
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
            let (key, line) = self.current();
            let Some(parts) = self.product_parts(id) else {
                if self.scalars.is_some() && (identifier(key) || source::natural(key).is_ok()) {
                    self.pos += 1;
                    id = self.scalar(id, ScalarOp::Field(key.into()), self.token_span(postfix))?;
                    continue;
                }
                return Err(format!("line {line}: projection requires a product"));
            };
            id = match parts {
                Product::Record(fields) => fields
                    .into_iter()
                    .find_map(|(label, value)| (label == key).then_some(value)),
                Product::Tuple(values) => source::natural(key)
                    .ok()
                    .and_then(|index| values.get(index).copied()),
            }
            .ok_or_else(|| format!("line {line}: product has no field {key}"))?;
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
        while self.eat("→") {
            let start = self.pos;
            let line = self.current().1;
            let op = match self.name()? {
                name if self.array_parameters.contains_key(name) => {
                    let mut input = self.token_span(input_start);
                    if start >= 2 {
                        let end = self.token_span(start - 2);
                        if input.line == end.line {
                            input.end = end.end;
                        }
                    }
                    id = self.array_helper_call(name, Some((id, input)), start)?;
                    continue;
                }
                name if self.is_constructor(name) => {
                    id = self.constructor_call(name, Some(id), self.token_span(start))?;
                    continue;
                }
                name if self.scalar_parameters.contains_key(name) => {
                    id = self.scalar_helper_call(name, Some(id), self.token_span(start))?;
                    continue;
                }
                "toInt" if self.scalars.is_some() && self.eat("[") => {
                    let op = self.range_conversion()?;
                    id = self.scalar(id, ScalarOp::Unary(op), self.token_span(start))?;
                    continue;
                }
                name if self.scalars.is_some()
                    && !self.defs.contains_key(name)
                    && TextOp::named(name).is_some() =>
                {
                    id = self.text_call(
                        TextOp::named(name).unwrap(),
                        Some(id),
                        self.token_span(start),
                    )?;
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
                name @ ("transpose" | "swapAxes" | "sumAxis" | "reshape" | "flatten")
                    if self.arrays.is_some() =>
                {
                    let op = match name {
                        "transpose" => ArrayOp::Transpose,
                        "swapAxes" => ArrayOp::Swap(self.axis()?, self.axis()?),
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
                "take" => {
                    let n = source::natural(self.current().0)
                        .map_err(|_| format!("line {line}: take expects a nonnegative integer"))?;
                    self.pos += 1;
                    Op::Take(n)
                }
                stage => {
                    id = self.call(stage, id, self.token_span(start))?;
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

    fn call(&mut self, name: &'a str, arg: Operand, site: SourceSpan) -> Result<Operand, String> {
        self.call_with_arguments(name, arg, site, false)
    }

    fn call_with_arguments(
        &mut self,
        name: &'a str,
        arg: Operand,
        site: SourceSpan,
        multiple: bool,
    ) -> Result<Operand, String> {
        if self.test.is_some() && self.test_callable(name) && primitive(name).is_none() {
            return self.test_call(name, vec![arg], site);
        }
        let line = site.line;
        let name = self.resolve(name);
        if !multiple && self.array_parameters.contains_key(name) {
            return self.invoke_array_helper(name, vec![(arg, site.clone())], site);
        }
        if let Some(&op) = self.hosts.and_then(|hosts| hosts.get(name)) {
            return self.host_call(op, Some(arg), site);
        }
        if self.scalars.is_some()
            && let Some(op) = Unary::named(name)
        {
            return self.scalar(arg, ScalarOp::Unary(op), site);
        }
        if let Some(op) = primitive(name) {
            return self.push_at(arg, op, site);
        }
        if name == "sqrt" && self.arrays.is_none() && !self.defs.contains_key(name) {
            return Err(format!(
                "line {line}: sqrt requires an F32 or Real array entry signature"
            ));
        }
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
        let function = if !multiple && let Some(&param) = self.functional.get(name) {
            self.expect("(")?;
            let actual = self.name()?;
            let actual = self.resolve(actual);
            if self.functional.contains_key(actual)
                || self.scalar_parameters.contains_key(actual)
                || self
                    .array_signatures
                    .get(actual)
                    .is_some_and(|&(arity, _)| arity != 1)
                || !(self.defs.contains_key(actual) || primitive(actual).is_some())
            {
                return Err(format!(
                    "line {line}: expected unary function, got {actual}"
                ));
            }
            self.expect(")")?;
            Some((param, actual))
        } else {
            None
        };
        // A resolved provider call can be nested anywhere in a scalar helper.
        // Preserve each expansion, including checked work before the effect.
        // Typed calls retain each boundary, in evaluation order, even when
        // operands repeat. Generic helpers in such graphs may contain one.
        let cache = function.is_none() && self.hosts.is_none() && self.array_signatures.len() <= 1;
        if cache {
            let mut scope = self.scope;
            loop {
                if let Some(&(id, expansion)) = self.calls.get(&(scope, name, arg)) {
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
        let &(start, param) = self
            .defs
            .get(name)
            .ok_or_else(|| format!("line {line}: unknown stage {name}"))?;
        let before = self.graph.nodes.len();
        let typed = self
            .linked_types
            .and_then(|linked| linked.helpers.get(name))
            .cloned();
        let bound = if let Some((types, _)) = &typed {
            let args = if multiple {
                let Operand::Product(id) = arg else {
                    unreachable!()
                };
                let Product::Tuple(args) = &self.products[id] else {
                    unreachable!()
                };
                args.clone()
            } else {
                vec![arg]
            };
            Some(self.ascribe_arguments(args, types, &site)?)
        } else {
            None
        };
        let saved = (self.pos, std::mem::take(&mut self.names), self.implicit);
        let scope = (std::mem::take(&mut self.options), self.function);
        self.function = function;
        self.pos = start;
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
        if let (Some(p), Operand::Slot(arg)) = (param, arg) {
            self.graph.names.push((p.into(), header, arg));
        }
        if multiple {
            let Operand::Product(id) = arg else {
                unreachable!("multi-argument calls pack a tuple");
            };
            let Product::Tuple(args) = &self.products[id] else {
                unreachable!("multi-argument calls pack a tuple");
            };
            let params = self
                .array_parameters
                .get(name)
                .unwrap_or_else(|| &self.scalar_parameters[name]);
            self.names.extend(
                params
                    .iter()
                    .copied()
                    .zip(bound.as_deref().unwrap_or(args).iter().copied()),
            );
            self.implicit = None;
            while self.binding_head() {
                self.binding()?;
            }
        } else {
            self.bind(param, bound.as_ref().map_or(arg, |args| args[0]))?;
        }
        let mut result = self.pipeline()?;
        if let Some((_, ty)) = &typed {
            result = self.ascribe(result, ty, &site)?;
        }
        if let (Some(origins), Some(expansion)) = (&mut self.graph.observation_origins, expansion) {
            origins.parent = origins.calls[expansion].parent;
        }
        self.graph.call_span = previous_call;
        self.end()?;
        if let Operand::Slot(result) = result {
            self.graph.names.push((name.into(), header, result));
        }
        self.active.pop();
        (self.pos, self.names, self.implicit) = saved;
        (self.options, self.function) = scope;
        if cache {
            self.calls
                .insert((self.scope, name, arg), (result, expansion));
        }
        let input = self.layout(arg)?;
        let output = self.layout(result)?;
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

    fn resolve(&self, name: &'a str) -> &'a str {
        self.function
            .filter(|(param, _)| *param == name)
            .map_or(name, |(_, actual)| actual)
    }

    fn program(&mut self) -> Result<(), String> {
        // Index definitions first. A call lowers its body for a specific input node.
        let (entry, param, params, header) = loop {
            let line = self.current().1;
            let name = self.name()?;
            let mut params = vec![];
            let has_parens = self.eat("(");
            let nullary = has_parens && self.scalars.is_some() && self.eat(")");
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
            if primitive(name).is_some() || self.defs.insert(name, (self.pos, param)).is_some() {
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
                let actual = params.iter().copied().chain(param).collect::<Vec<_>>();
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
            if nullary {
                if !self
                    .linked_types
                    .is_some_and(|linked| linked.helpers.contains_key(name))
                {
                    return Err(format!("line {line}: nullary helpers are unsupported"));
                }
                self.scalar_parameters.insert(name, vec![]);
            }
            if self.array_parameters.contains_key(name) {
                // Indexed above, separately from untyped higher-order helpers.
            } else if self.scalars.is_some() && !params.is_empty() {
                if params.len() == 1 {
                    self.functional.insert(name, params[0]);
                }
                params.extend(param);
                self.scalar_parameters.insert(name, params);
            } else if params.len() > 1 {
                return Err(format!(
                    "line {line}: helper expects at most two parameters"
                ));
            } else if let Some(&f) = params.first() {
                self.functional.insert(name, f);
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
            if arity != usize::from(param.is_some()) + params.len() {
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
        } else if !params.is_empty() {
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
        self.tokens.get(self.pos + 1).is_some_and(|t| t.0 == "←")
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
            Pattern::Bind("_") => Ok(()),
            Pattern::Bind(name) => {
                if self.names.contains_key(name)
                    || self.options.contains_key(name)
                    || self.function.is_some_and(|(param, _)| param == name)
                {
                    return Err(format!("line {line}: duplicate binding {name}"));
                }
                self.names.insert(name, value);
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
                            Operand::Product(_) => None,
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
            && matches!(ctor, "some" | "none")
            && !self.defs.contains_key(ctor)
            && self.tokens.get(self.pos + 1).is_some_and(|t| t.0 == "(")
        {
            if self.names.contains_key(name)
                || self.options.contains_key(name)
                || self.function.is_some_and(|(param, _)| param == name)
            {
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
        fn expand(
            products: &[Product<'_, Operand>],
            value: Operand,
            depth: usize,
            budget: &mut usize,
        ) -> Result<Layout<usize>, String> {
            if depth >= 96 {
                return Err("product layout nesting is too deep".into());
            }
            *budget = budget
                .checked_sub(1)
                .ok_or("expanded product layout exceeds 65536 members")?;
            let mut child = |field| expand(products, field, depth + 1, budget);
            Ok(match value {
                Operand::Slot(slot) => Layout::Leaf(slot),
                Operand::Product(id) => match &products[id] {
                    Product::Record(fields) => Layout::Record(
                        fields
                            .iter()
                            .map(|&(key, field)| child(field).map(|layout| (key.into(), layout)))
                            .collect::<Result<_, _>>()?,
                    ),
                    Product::Tuple(values) => Layout::Tuple(
                        values
                            .iter()
                            .copied()
                            .map(child)
                            .collect::<Result<_, _>>()?,
                    ),
                },
            })
        }
        expand(&self.products, value, 0, &mut self.layout_budget)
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
