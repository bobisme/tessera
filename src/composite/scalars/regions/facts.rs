//! Everything that a step says, as a list. Each type is taken apart with all its
//! fields, so a new field or operation does not compile until it is listed.
use super::super::{
    Block, Interpolation, Kind, Repeat, Scalar, ScalarOp, Step, StreamOp, StreamRegion, Sum,
    TaskGroup, TaskPair, origins, patterns, runtime::Brand,
};
use crate::{SourceSpan, products::Layout};
use std::{any::Any, ops::Range};

/// A value that is equal in both bodies, or they differ.
pub(in crate::composite::scalars) trait Fact: Any {
    fn same(&self, other: &dyn Fact) -> bool;
}

impl<T: PartialEq + 'static> Fact for T {
    fn same(&self, other: &dyn Fact) -> bool {
        (other as &dyn Any).downcast_ref::<T>() == Some(self)
    }
}

/// Numbers that only tell things apart. Two bodies can number them differently.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Space {
    Slot,
    Scope,
    /// A call whose arguments and result share type symbols.
    Call,
}

pub(super) enum Part<'a> {
    Name(&'static str),
    Fact(&'a dyn Fact),
    Bits(u64),
    Literal(&'a Scalar),
    /// One of several shared values, equal only to itself.
    Pointer(*const ()),
    Number(Space, usize),
    Steps(&'a Range<usize>),
    Place(&'a SourceSpan),
    /// The names and nesting of a product. Its slots are listed as well.
    Shape(&'a Layout<usize>),
    /// The calls that a step is in, innermost first.
    Calls(&'a [usize]),
}

pub(super) type Parts<'a> = Vec<(&'static str, Part<'a>)>;

pub(super) fn step<'a>(step: &'a Step, kind: &'a Kind) -> Parts<'a> {
    let Step {
        src,
        op,
        line,
        origin,
        call,
        call_lines,
        helper_depth,
    } = step;
    let mut list = List(vec![]);
    list.op(op);
    // A value that needs no input still names one.
    if !matches!(
        op,
        ScalarOp::Argument(_) | ScalarOp::Constant(..) | ScalarOp::Sum(Sum::None)
    ) {
        list.slot("source slot", *src);
    }
    list.fact("type", kind);
    match origin {
        // A result is checked at the line of the call.
        Some(origin) if origin.line == *line => list.push("origin", Part::Place(origin)),
        _ => {
            list.fact("line", line);
            list.optional("origin", origin.as_ref(), Part::Place);
        }
    }
    list.optional("call", call.as_ref(), Part::Place);
    list.push("call lines", Part::Calls(call_lines));
    // The parser sets both together.
    assert_eq!(*helper_depth, call_lines.len());
    list.0
}

struct List<'a>(Parts<'a>);

impl<'a> List<'a> {
    fn push(&mut self, field: &'static str, part: Part<'a>) {
        self.0.push((field, part));
    }

    fn name(&mut self, field: &'static str, name: &'static str) {
        self.push(field, Part::Name(name));
    }

    fn fact(&mut self, field: &'static str, fact: &'a dyn Fact) {
        self.push(field, Part::Fact(fact));
    }

    fn slot(&mut self, field: &'static str, slot: usize) {
        self.push(field, Part::Number(Space::Slot, slot));
    }

    fn slots(&mut self, field: &'static str, slots: &[usize]) {
        self.push(field, Part::Bits(slots.len() as u64));
        for &slot in slots {
            self.slot(field, slot);
        }
    }

    fn optional<T>(&mut self, field: &'static str, value: Option<T>, part: fn(T) -> Part<'a>) {
        self.push(field, Part::Bits(value.is_some().into()));
        if let Some(value) = value {
            self.push(field, part(value));
        }
    }

    fn optional_slot(&mut self, field: &'static str, slot: Option<usize>) {
        self.optional(field, slot, |slot| Part::Number(Space::Slot, slot));
    }

    fn block(&mut self, field: &'static str, block: &'a Block) {
        let Block { steps, result } = block;
        self.push(field, Part::Steps(steps));
        self.slot(field, *result);
    }

    fn blocks(&mut self, field: &'static str, blocks: &'a [Block]) {
        self.push(field, Part::Bits(blocks.len() as u64));
        for block in blocks {
            self.block(field, block);
        }
    }

    fn op(&mut self, op: &'a ScalarOp) {
        let operation = "operation";
        match op {
            ScalarOp::Argument(index) => {
                self.name(operation, "Argument");
                self.fact("argument", index);
            }
            ScalarOp::Constant(value, single) => {
                self.name(operation, "Constant");
                self.push("literal", Part::Literal(value));
                self.optional("literal", *single, |x| Part::Bits(x.to_bits().into()));
            }
            ScalarOp::Collection(items) => {
                self.name(operation, "Collection");
                self.slots("items", items);
            }
            ScalarOp::Product(layout, slots) => {
                self.name(operation, "Product");
                self.push("product", Part::Shape(layout));
                self.slots("product", slots);
            }
            ScalarOp::Construct(constructor, slots) => {
                self.name(operation, "Construct");
                self.fact("constructor", constructor);
                self.slots("payload", slots);
            }
            ScalarOp::Ascribe(ty, boundary) => {
                self.name(operation, "Ascribe");
                self.fact("declared type", ty);
                self.push("boundary", Part::Bits(boundary.is_some().into()));
                if let Some(boundary) = boundary {
                    let (call, facts) = boundary.facts();
                    self.push("boundary call", Part::Number(Space::Call, call));
                    for (field, fact) in facts {
                        self.fact(field, fact);
                    }
                }
            }
            ScalarOp::ToSeq => self.name(operation, "ToSeq"),
            ScalarOp::Field(name) => {
                self.name(operation, "Field");
                self.fact("field name", name);
            }
            ScalarOp::RecordUpdate(updates) => {
                self.name(operation, "RecordUpdate");
                self.push("updates", Part::Bits(updates.len() as u64));
                for (name, slot) in updates {
                    self.fact("updates", name);
                    self.slot("updates", *slot);
                }
            }
            ScalarOp::MatchProject(projection) => {
                self.name(operation, "MatchProject");
                self.fact("projection", projection);
            }
            ScalarOp::Match(branch) => {
                self.name(operation, "Match");
                self.branch(branch);
            }
            ScalarOp::Unary(op) => {
                self.name(operation, "Unary");
                self.fact("unary", op);
            }
            ScalarOp::Binary(op, rhs) => {
                self.name(operation, "Binary");
                self.fact("binary", op);
                self.slot("right slot", *rhs);
            }
            ScalarOp::Elementwise(op, rhs) => {
                self.name(operation, "Elementwise");
                self.fact("binary", op);
                self.slot("right slot", *rhs);
            }
            ScalarOp::Text(op, args) => {
                self.name(operation, "Text");
                self.fact("text operation", op);
                for arg in args {
                    self.optional_slot("argument slot", *arg);
                }
            }
            ScalarOp::Interpolate(parts) => {
                self.name(operation, "Interpolate");
                self.push("interpolation", Part::Bits(parts.len() as u64));
                for part in parts {
                    match part {
                        Interpolation::Text(text) => {
                            self.name("interpolation", "Text");
                            self.fact("interpolation", text);
                        }
                        Interpolation::Value(slot) => {
                            self.name("interpolation", "Value");
                            self.slot("interpolation", *slot);
                        }
                    }
                }
            }
            ScalarOp::Host(op, args) => {
                self.name(operation, "Host");
                self.fact("host operation", op);
                for arg in args {
                    self.optional_slot("argument slot", *arg);
                }
            }
            ScalarOp::Task(op, body) => {
                self.name(operation, "Task");
                self.fact("task operation", op);
                self.blocks("task body", body.as_slice());
            }
            ScalarOp::TaskGroup(TaskGroup {
                op,
                bodies,
                rights,
                limit,
                item,
                deadline,
            }) => {
                self.name(operation, "TaskGroup");
                self.fact("task operation", op);
                self.blocks("task body", bodies);
                self.slot("rights", *rights);
                self.optional_slot("limit", *limit);
                self.optional_slot("item", *item);
                self.optional_slot("deadline", *deadline);
            }
            ScalarOp::TaskPair(TaskPair { op, blocks, input }) => {
                self.name(operation, "TaskPair");
                self.fact("task operation", op);
                self.blocks("task body", blocks);
                self.slot("input", *input);
            }
            ScalarOp::PairInput(op) => {
                self.name(operation, "PairInput");
                self.fact("task operation", op);
            }
            ScalarOp::Channel(op, arg) => {
                self.name(operation, "Channel");
                self.fact("channel operation", op);
                self.optional_slot("argument slot", *arg);
            }
            ScalarOp::Origin(op) => {
                self.name(operation, "Origin");
                self.origin(op);
            }
            ScalarOp::WithFile { scope, body } => {
                self.name(operation, "WithFile");
                self.push("file scope", Part::Number(Space::Scope, *scope));
                self.block("body", body);
            }
            ScalarOp::ReadUpTo { scope } => {
                self.name(operation, "ReadUpTo");
                self.push("file scope", Part::Number(Space::Scope, *scope));
            }
            ScalarOp::ArrayStep(..) => unreachable!("an ArrayCall after type inference"),
            ScalarOp::ArrayCall(call, slots) => {
                self.name(operation, "ArrayCall");
                let call = std::sync::Arc::as_ptr(call).cast();
                self.push("array function", Part::Pointer(call));
                self.slots("argument slot", slots);
            }
            ScalarOp::Recurse(callee, slots) => {
                self.name(operation, "Recurse");
                let (name, result, function) = callee.facts();
                self.fact("recursive function", name);
                self.fact("recursive function", result);
                self.push("recursive function", Part::Pointer(function));
                self.slots("argument slot", slots);
            }
            ScalarOp::Sum(op) => {
                self.name(operation, "Sum");
                match op {
                    Sum::None => self.name("sum operation", "None"),
                    Sum::Some => self.name("sum operation", "Some"),
                    Sum::Ok => self.name("sum operation", "Ok"),
                    Sum::Err => self.name("sum operation", "Err"),
                    Sum::GetOr(fallback) => {
                        self.name("sum operation", "GetOr");
                        self.slot("fallback", *fallback);
                    }
                    Sum::Discard => self.name("sum operation", "Discard"),
                    Sum::Propagate => self.name("sum operation", "Propagate"),
                }
            }
            ScalarOp::Stream(op) => {
                self.name(operation, "Stream");
                self.stream(op);
            }
            ScalarOp::Boundary(body) => {
                self.name(operation, "Boundary");
                self.block("body", body);
            }
            ScalarOp::Near {
                expected,
                absolute,
                relative,
            } => {
                self.name(operation, "Near");
                self.slot("expected", *expected);
                self.push("absolute", Part::Bits(absolute.to_bits()));
                self.push("relative", Part::Bits(relative.to_bits()));
            }
            ScalarOp::ExpectFailure {
                class,
                origin,
                body,
            } => {
                self.name(operation, "ExpectFailure");
                self.fact("failure class", class);
                self.fact("failure origin", origin);
                self.block("body", body);
            }
            ScalarOp::Contract { predicate, result } => {
                self.name(operation, "Contract");
                self.block("predicate", predicate);
                self.optional_slot("result", *result);
            }
            ScalarOp::MapErrInput => self.name(operation, "MapErrInput"),
            ScalarOp::MapErr { input, mapper } => {
                self.name(operation, "MapErr");
                self.slot("input", *input);
                self.block("body", mapper);
            }
            ScalarOp::Map {
                item,
                body,
                parallel,
            } => {
                self.name(operation, "Map");
                self.slot("item", *item);
                self.block("body", body);
                self.fact("parallel", parallel);
            }
            ScalarOp::ParSum => self.name(operation, "ParSum"),
            ScalarOp::MapItem => self.name(operation, "MapItem"),
            ScalarOp::FoldItem => self.name(operation, "FoldItem"),
            ScalarOp::FoldState => self.name(operation, "FoldState"),
            ScalarOp::TryFold {
                seed,
                arguments,
                body,
            } => {
                self.name(operation, "TryFold");
                self.slot("seed", *seed);
                self.slots("argument slot", arguments);
                self.block("body", body);
            }
            ScalarOp::Select { arms } => {
                self.name(operation, "Select");
                self.blocks("arms", arms);
            }
            ScalarOp::Logical { rhs, and } => {
                self.name(operation, "Logical");
                self.block("body", rhs);
                self.fact("and", and);
            }
            ScalarOp::Chain(links) => {
                self.name(operation, "Chain");
                self.blocks("links", links);
            }
            ScalarOp::Repeat(Repeat {
                kind,
                seed,
                offsets,
                state,
                item,
                body,
            }) => {
                self.name(operation, "Repeat");
                self.fact("repetition", kind);
                self.optional_slot("seed", *seed);
                self.optional_slot("offsets", *offsets);
                self.optional_slot("state", *state);
                self.optional_slot("item", *item);
                self.block("body", body);
            }
            ScalarOp::LoopInput { item } => {
                self.name(operation, "LoopInput");
                self.fact("item", item);
            }
            ScalarOp::Transition { stop } => {
                self.name(operation, "Transition");
                self.fact("stop", stop);
            }
        }
    }

    fn branch(&mut self, branch: &'a patterns::Match) {
        let patterns::Match {
            arms,
            blocks,
            generated,
            owner,
        } = branch;
        self.fact("generated", generated);
        self.fact("match owner", owner);
        self.blocks("arms", blocks);
        self.push("arms", Part::Bits(arms.len() as u64));
        for arm in arms {
            let patterns::Arm {
                pattern,
                complete,
                site,
                guarded,
                given_guard,
                generated,
            } = arm;
            self.fact("pattern", pattern);
            self.fact("pattern", complete);
            self.push("arm site", Part::Place(site));
            self.fact("guard", guarded);
            self.fact("guard", given_guard);
            self.push("generated", Part::Bits(generated.len() as u64));
            for steps in generated {
                self.push("generated", Part::Steps(steps));
            }
        }
    }

    fn origin(&mut self, op: &'a origins::Op) {
        let operation = "origin operation";
        match op {
            origins::Op::Scope {
                intrinsic,
                brand,
                body,
            } => {
                self.name(operation, "Scope");
                self.fact("intrinsic", intrinsic);
                self.brand(brand);
                self.block("body", body);
            }
            origins::Op::Mint(role, brand) => {
                self.name(operation, "Mint");
                self.fact("role", role);
                self.brand(brand);
            }
            origins::Op::Payload(role) => {
                self.name(operation, "Payload");
                self.fact("role", role);
            }
            origins::Op::Derive(role, slot) => {
                self.name(operation, "Derive");
                self.fact("role", role);
                self.slot("argument slot", *slot);
            }
            origins::Op::Select(slot) => {
                self.name(operation, "Select");
                self.slot("argument slot", *slot);
            }
            origins::Op::Join(kind, slot) => {
                self.name(operation, "Join");
                self.fact("join", kind);
                self.slot("argument slot", *slot);
            }
            origins::Op::ZipAligned(slot) => {
                self.name(operation, "ZipAligned");
                self.slot("argument slot", *slot);
            }
            origins::Op::Pair(slot) => {
                self.name(operation, "Pair");
                self.slot("argument slot", *slot);
            }
        }
    }

    fn brand(&mut self, brand: &'a Brand) {
        let Brand { scope, file, line } = brand;
        self.push("brand scope", Part::Number(Space::Scope, *scope));
        self.fact("brand", file);
        self.fact("brand", line);
    }

    fn stream(&mut self, op: &'a StreamOp) {
        let operation = "stream operation";
        match op {
            StreamOp::From => self.name(operation, "From"),
            StreamOp::File { count } => {
                self.name(operation, "File");
                self.slot("count", *count);
            }
            StreamOp::Unfold(region) => {
                self.name(operation, "Unfold");
                self.region(region);
            }
            StreamOp::Map(region) => {
                self.name(operation, "Map");
                self.region(region);
            }
            StreamOp::Item => self.name(operation, "Item"),
            StreamOp::State => self.name(operation, "State"),
            StreamOp::Take(count) => {
                self.name(operation, "Take");
                self.slot("count", *count);
            }
            StreamOp::WordFrequencies(slot) => {
                self.name(operation, "WordFrequencies");
                self.slot("argument slot", *slot);
            }
            StreamOp::Cancel => self.name(operation, "Cancel"),
        }
    }

    fn region(&mut self, region: &'a StreamRegion) {
        let StreamRegion {
            argument,
            body,
            captures,
        } = region;
        self.slot("item", *argument);
        self.block("body", body);
        self.slots("captures", captures);
    }
}
