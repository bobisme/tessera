use super::*;
use crate::{
    Ty, Value,
    testing::{Check, Comparison, CoverageMark, Node, Program, Step, failure_class},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
};

mod property;

pub(crate) struct TestHelper {
    pub origin: RangeInclusive<usize>,
    pub contracts: Vec<(usize, String)>,
    pub typed_vector: bool,
    pub unsupported: Option<String>,
}

struct Function<'a> {
    parameters: Option<Vec<super::Parameter<'a>>>,
    body: usize,
}

pub(super) struct Lowering<'a> {
    functions: HashMap<&'a str, Function<'a>>,
    metadata: &'a BTreeMap<String, TestHelper>,
    calls_left: usize,
    marks: Option<Vec<CoverageMark>>,
    marks_left: usize,
    coverage_lost: bool,
}

pub(crate) fn lower_test(
    source: &str,
    metadata: &BTreeMap<String, TestHelper>,
    property: Option<&crate::testing::property::Generators<'_>>,
    coverage: bool,
) -> Result<Program, String> {
    let (mut parser, header) = tokens(source, false, None, None)?;
    if !header.is_empty() {
        return Err("unexpected test program header".into());
    }
    parser.check_test_token_budget()?;
    let mut functions = HashMap::new();
    loop {
        let name = parser.name()?;
        let parameters = parser
            .eat("(")
            .then(|| parser.test_list(")", Parser::parameter))
            .transpose()?;
        parser.expect("←")?;
        let body = parser.pos;
        let len = parser.tokens[body..]
            .iter()
            .position(|t| t.0.is_empty())
            .unwrap();
        if body + len + 1 == parser.tokens.len() {
            if parameters.is_some() {
                return Err("a unit test cannot receive ambient inputs".into());
            }
            break;
        }
        functions.insert(name, Function { parameters, body });
        parser.pos += len + 1;
    }
    parser.test = Some(Lowering {
        functions,
        metadata,
        calls_left: crate::testing::MAX_NODES,
        marks: coverage.then(Vec::new),
        marks_left: crate::testing::coverage::MARKS_PER_CASE,
        coverage_lost: false,
    });
    if let Some(generators) = property {
        parser.property_inputs(generators)?;
    }
    let mut steps = Vec::new();
    let mut assertions = 0;
    let mut in_body = false;
    while !parser.current().0.is_empty() {
        let (head, line) = parser.current();
        if head == "requires" && property.is_some() {
            if in_body {
                return Err(format!(
                    "line {line}: requires must precede the property body"
                ));
            }
            parser.property_requirement(&mut steps)?;
            continue;
        }
        in_body = true;
        let check = match head {
            "assert" => {
                parser.pos += 1;
                parser.test_assertion()?
            }
            "expectFailure" => {
                parser.pos += 1;
                parser.test_failure()?
            }
            "assertNear" => {
                parser.pos += 1;
                parser.test_near()?
            }
            _ if parser.binding_head() => {
                parser.binding()?;
                Check::Bind
            }
            _ => {
                return Err(refused_statement(head, line, property.is_some()));
            }
        };
        assertions += usize::from(!matches!(check, Check::Bind));
        steps.push(Step {
            end: parser.graph.nodes.len(),
            line,
            check,
            requirement: false,
            coverage_marks: parser.take_test_coverage_marks(),
        });
    }
    if assertions == 0 {
        return Err(
            "a named test must contain an explicit assertion, such as 'assert f(1) = 2'".into(),
        );
    }
    parser.graph.set_source_spans(source);
    if property.is_some_and(|generators| generators.sized) {
        parser.graph.state_i64_inputs(&Parser::PROPERTY_NUMBERS);
    }
    Ok(Program {
        coverage_lost: parser.test.as_ref().unwrap().coverage_lost,
        graph: parser.graph,
        steps,
    })
}

/// Why `head` cannot start a line of a test or property, and what to write.
pub(super) fn refused_statement(head: &str, line: usize, property: bool) -> String {
    let (kind, allowed) = if property {
        ("property", "requires (first), a binding")
    } else {
        ("test", "a binding")
    };
    let advice = match head {
        "if" | "match" if property => {
            "; to skip inputs, write 'requires CONDITION' as the first line; for a condition that uses a binding, write 'assert not (CONDITION) or …'"
        }
        "if" => {
            "; choose the value first, as in 'ok ← if CONDITION then … else …', and then 'assert ok'"
        }
        "match" => {
            "; choose the value first, as in 'ok ← match VALUE' with a Bool in each arm, and then 'assert ok'"
        }
        "requires" => {
            return format!(
                "line {line}: only a property can have requires; a test states its inputs itself"
            );
        }
        _ => {
            return format!(
                "line {line}: expected {allowed}, assert, assertNear or expectFailure; write 'assert' before a condition"
            );
        }
    };
    format!("line {line}: in a {kind}, '{head}' cannot hold an assert{advice}")
}

impl<'a> Parser<'a> {
    pub(super) fn mark_test_coverage(&mut self, line: usize, function: bool) {
        let lowering = self.test.as_mut().unwrap();
        if let Some(marks) = &mut lowering.marks {
            let Some(left) = lowering.marks_left.checked_sub(1) else {
                lowering.coverage_lost = true;
                return;
            };
            lowering.marks_left = left;
            marks.push(CoverageMark {
                after_nodes: self.graph.nodes.len(),
                line,
                function,
            });
        }
    }

    fn take_test_coverage_marks(&mut self) -> Vec<CoverageMark> {
        self.test
            .as_mut()
            .unwrap()
            .marks
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub(super) fn check_test_token_budget(&self) -> Result<(), String> {
        if self.tokens.len() > 4 * crate::testing::MAX_NODES {
            return Err("test program exceeds its token budget".into());
        }
        let mut depth = 0usize;
        for &(text, line) in &self.tokens {
            match text {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth > 64 {
                return Err(format!("line {line}: test expression nesting exceeds 64"));
            }
        }
        Ok(())
    }

    fn test_list<T>(
        &mut self,
        end: &str,
        item: impl Fn(&mut Self) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let mut values = Vec::new();
        while !self.eat(end) {
            values.push(item(self)?);
            if !self.eat(",") {
                self.expect(end)?;
                break;
            }
        }
        Ok(values)
    }

    pub(super) fn test_literal_start(&self, token: &str) -> bool {
        matches!(token, "[" | "true" | "false" | "-" | "−" | "+")
            || token.starts_with(|c: char| c.is_ascii_digit())
    }

    pub(super) fn test_literal(&mut self) -> Result<Operand, String> {
        let span = self.token_span(self.pos);
        let node = if self.eat("[") {
            let slots = self.test_list("]", |p| p.pipeline()?.slot(span.line))?;
            if slots
                .iter()
                .any(|&slot| !matches!(self.graph.ty(slot), Ty::Int | Ty::Real))
            {
                return Err(format!(
                    "line {}: vector literals require numeric scalars",
                    span.line
                ));
            }
            Node::Vector(slots)
        } else if self.eat("true") {
            Node::Literal(Value::Bool(true))
        } else if self.eat("false") {
            Node::Literal(Value::Bool(false))
        } else {
            Node::Literal(self.test_number()?)
        };
        self.test_node(node, span)
    }

    fn test_number(&mut self) -> Result<Value, String> {
        let negative = self.eat("-") || self.eat("−");
        if !negative {
            self.eat("+");
        }
        let (raw, line) = self.current();
        let value =
            if !raw.starts_with("0x") && !raw.starts_with("0X") && raw.contains(['.', 'e', 'E']) {
                source::real(raw, negative).map(Value::Real)
            } else {
                let spelling = if negative {
                    format!("-{raw}")
                } else {
                    raw.to_owned()
                };
                source::signed_int(&spelling).map(Value::Int)
            };
        let value = value.map_err(|e| format!("line {line}: {e}"))?;
        self.pos += 1;
        Ok(value)
    }

    pub(super) fn test_node(&mut self, node: Node, span: SourceSpan) -> Result<Operand, String> {
        self.push_at(Operand::Slot(0), Op::Test(Box::new(node)), span)
    }

    pub(super) fn test_callable(&self, name: &str) -> bool {
        primitive(name).is_some() || self.test.as_ref().unwrap().functions.contains_key(name)
    }

    pub(super) fn test_atom_call(
        &mut self,
        name: &'a str,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let arguments = if self.eat("(") {
            self.test_list(")", Self::pipeline)?
        } else if let Some(input) = self.unnamed {
            // The body of `total ← sum`, called with that input.
            vec![input]
        } else if self
            .test
            .as_ref()
            .unwrap()
            .functions
            .get(name)
            .is_some_and(|f| f.parameters.is_none())
        {
            Vec::new()
        } else {
            // Bound prefix-call recursion before parsing the operand.
            self.test_charge(site.line)?;
            self.active.push(ExpansionFrame {
                code: Expansion::Named(""),
                specialization: None,
                site: site.clone(),
            });
            let argument = self.atom()?;
            self.active.pop();
            vec![argument]
        };
        self.test_call(name, arguments, site)
    }

    fn test_charge(&mut self, line: usize) -> Result<(), String> {
        let test = self.test.as_mut().unwrap();
        if self.active.len() >= 64 || test.calls_left == 0 {
            return Err(format!(
                "line {line}: test call expansion exceeds its budget"
            ));
        }
        test.calls_left -= 1;
        Ok(())
    }

    pub(super) fn test_call(
        &mut self,
        name: &'a str,
        arguments: Vec<Operand>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let line = site.line;
        let arity = |want| {
            format!(
                "line {line}: {name} expects {want} argument(s), got {}",
                arguments.len()
            )
        };
        self.test_charge(line)?;
        if let Some(op) = primitive(name) {
            let [input] = arguments[..] else {
                return Err(arity(1));
            };
            return self.push_at(input, op, site);
        }
        let test = self.test.as_ref().unwrap();
        let f = &test.functions[name];
        let params = f.parameters.clone();
        let body = f.body;
        let meta = &test.metadata[name];
        if let Some(error) = &meta.unsupported {
            return Err(error.clone());
        }
        let count = params.as_ref().map_or(0, Vec::len);
        let implicit = params.is_none() && arguments.len() == 1;
        if arguments.len() != count && !implicit {
            return Err(arity(count));
        }
        let input = arguments.first().copied().unwrap_or(Operand::Slot(0));
        if (meta.typed_vector || !meta.contracts.is_empty())
            && (arguments.len() != 1
                || !matches!(input, Operand::Slot(slot) if self.graph.ty(slot) == Ty::Vector))
        {
            return Err(format!(
                "line {line}: contracted or typed function requires one Int vector"
            ));
        }
        if self
            .active
            .iter()
            .any(|frame| frame.code == Expansion::Named(name))
        {
            return Err(format!("line {line}: recursive call to {name}"));
        }
        let saved = (self.pos, std::mem::take(&mut self.names), self.unnamed);
        self.active.push(ExpansionFrame {
            code: Expansion::Named(name),
            specialization: None,
            site: site.clone(),
        });
        self.pos = body;
        self.unnamed = implicit.then_some(input);
        let mut tuples = vec![];
        for ((param, at), value) in params.into_iter().flatten().zip(arguments) {
            if param == "(" {
                tuples.push((at, value));
            } else {
                self.names.insert(param, value);
            }
        }
        self.take_apart(tuples)?;
        let previous = self.graph.call_span.replace(site);
        let contracts = &meta.contracts;
        for (line, text) in contracts
            .iter()
            .filter(|(_, text)| text.starts_with("requires "))
        {
            self.test_contract(input.slot(*line)?, &[], *line, text)?;
        }
        self.mark_test_coverage(*meta.origin.start() + contracts.len(), true);
        while self.binding_head() {
            self.mark_test_coverage(self.current().1, false);
            self.binding()?;
        }
        let output = self.pipeline()?;
        self.end()?;
        for (line, text) in contracts
            .iter()
            .filter(|(_, text)| text.starts_with("ensures "))
        {
            self.test_contract(
                input.slot(*line)?,
                &[("result".into(), output.slot(*line)?)],
                *line,
                text,
            )?;
        }
        self.graph.call_span = previous;
        self.active.pop();
        (self.pos, self.names, self.unnamed) = saved;
        Ok(output)
    }

    fn test_contract(
        &mut self,
        input: usize,
        outputs: &[(String, usize)],
        line: usize,
        text: &str,
    ) -> Result<(), String> {
        let clause = self.graph.lower_clause(line, text, input, outputs)?;
        self.test_node(
            Node::Contract {
                input,
                clause: Box::new(clause),
            },
            SourceSpan::line(line, text),
        )?;
        Ok(())
    }

    fn test_assertion(&mut self) -> Result<Check, String> {
        let left = self.pipeline()?;
        let (token, line) = self.current();
        let left = left.slot(line)?;
        let Some(op) = Comparison::parse(token) else {
            if self.graph.ty(left) != Ty::Bool {
                return Err(format!(
                    "line {line}: an assertion requires a Bool or comparison"
                ));
            }
            return Ok(Check::Assert(left));
        };
        self.pos += 1;
        let right = self.pipeline()?.slot(line)?;
        self.test_comparable(left, right, op)?;
        Ok(Check::Compare {
            actual: left,
            expected: right,
            op,
        })
    }

    fn test_comparable(&self, a: usize, b: usize, op: Comparison) -> Result<(), String> {
        let equality = matches!(op, Comparison::Eq | Comparison::Ne);
        let mut pending = vec![(a, b)];
        let mut seen = BTreeSet::new();
        while let Some((a, b)) = pending.pop() {
            if !seen.insert((a, b)) {
                continue;
            }
            let types = (self.graph.ty(a), self.graph.ty(b));
            match types {
                (Ty::Int | Ty::Real, Ty::Int | Ty::Real) => {}
                (Ty::Vector | Ty::Reals, Ty::Vector | Ty::Reals)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Counts, Ty::Counts)
                    if equality => {}
                (Ty::Tuple, Ty::Tuple) if equality => {
                    let tuple = |slot: usize| {
                        let Op::Test(op) = &self.graph.nodes[slot - 1].op else {
                            unreachable!("test tuple producer")
                        };
                        let Node::Tuple(items) = op.as_ref() else {
                            unreachable!("test tuple producer")
                        };
                        items
                    };
                    let (a, b) = (tuple(a), tuple(b));
                    if a.len() != b.len() {
                        return Err(format!(
                            "line {}: tuple lengths differ: {} and {}",
                            self.current().1,
                            a.len(),
                            b.len()
                        ));
                    }
                    pending.extend(a.iter().copied().zip(b.iter().copied()));
                }
                (a, b) => {
                    return Err(format!(
                        "line {}: incompatible comparison types {a:?} and {b:?}",
                        self.current().1
                    ));
                }
            }
        }
        Ok(())
    }

    fn test_tolerance(&mut self, line: usize) -> Result<f64, String> {
        self.expect(",")?;
        match self.test_number()? {
            Value::Int(n) if n >= 0 => Ok(n as f64),
            Value::Real(n) if n >= 0.0 => Ok(n),
            _ => Err(format!("line {line}: tolerance must be nonnegative")),
        }
    }

    /// `assertNear` in a test that the scalar interpreter runs.
    pub(super) fn value_near(&mut self, span: SourceSpan) -> Result<Operand, String> {
        self.expect("(")?;
        let actual = self.pipeline()?;
        let actual = self.scalar_value(actual, &span)?;
        self.expect(",")?;
        let expected = self.pipeline()?;
        let expected = self.scalar_value(expected, &span)?.slot(span.line)?;
        let near = ScalarOp::Near {
            expected,
            absolute: self.test_tolerance(span.line)?,
            relative: self.test_tolerance(span.line)?,
        };
        self.expect(")")?;
        self.scalar(actual, near, span)
    }

    /// `expectFailure` in a test that the scalar interpreter runs.
    pub(super) fn value_failure(&mut self, span: SourceSpan) -> Result<Operand, String> {
        let line = span.line;
        self.expect("(")?;
        let class = failure_class(self.name()?)
            .ok_or_else(|| format!("line {line}: unknown checked failure class"))?;
        self.expect(",")?;
        let origin = if self.current().0 == "(" {
            None
        } else {
            let name = self.name()?;
            let definition = self.defs.get(name).ok_or_else(|| {
                format!("line {line}: expected a resolved declaration as failure origin")
            })?;
            let first = definition.contracts.start.min(definition.body);
            let len = self.tokens[definition.body..]
                .iter()
                .position(|token| token.0.is_empty())
                .unwrap_or(1);
            let last = definition.body + len.max(1) - 1;
            self.expect(",")?;
            Some(self.tokens[first].1..=self.tokens[last].1)
        };
        for token in ["(", ")", "↦"] {
            self.expect(token)?;
        }
        let body = self.lazy_block(|parser| {
            let value = parser.pipeline()?;
            parser.scalar_value(value, &span)
        })?;
        self.expect(")")?;
        self.scalar(
            Operand::Slot(0),
            ScalarOp::ExpectFailure {
                class,
                origin,
                body,
            },
            span,
        )
    }

    fn test_near(&mut self) -> Result<Check, String> {
        let line = self.current().1;
        self.expect("(")?;
        let actual = self.pipeline()?.slot(line)?;
        self.expect(",")?;
        let expected = self.pipeline()?.slot(line)?;
        let absolute = self.test_tolerance(line)?;
        let relative = self.test_tolerance(line)?;
        self.expect(")")?;
        if !matches!(
            (self.graph.ty(actual), self.graph.ty(expected)),
            (Ty::Int | Ty::Real, Ty::Int | Ty::Real)
                | (Ty::Vector | Ty::Reals, Ty::Vector | Ty::Reals)
        ) {
            return Err(format!(
                "line {line}: assertNear requires two numeric scalars or vectors"
            ));
        }
        Ok(Check::Near {
            actual,
            expected,
            absolute,
            relative,
        })
    }

    fn test_failure(&mut self) -> Result<Check, String> {
        let line = self.current().1;
        self.expect("(")?;
        let class = failure_class(self.name()?)
            .ok_or_else(|| format!("line {line}: unknown checked failure class"))?;
        self.expect(",")?;
        let origin = if self.current().0 != "(" {
            let name = self.name()?;
            let origin = self
                .test
                .as_ref()
                .unwrap()
                .metadata
                .get(name)
                .ok_or_else(|| {
                    format!("line {line}: expected a resolved declaration as failure origin")
                })?
                .origin
                .clone();
            self.expect(",")?;
            Some(origin)
        } else {
            None
        };
        self.expect("(")?;
        self.expect(")")?;
        self.expect("↦")?;
        self.pipeline()?;
        self.expect(")")?;
        Ok(Check::Failure { class, origin })
    }
}
