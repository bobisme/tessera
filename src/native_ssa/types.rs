use crate::{FailureClass, SourceSpan};
use std::{collections::BTreeSet, fmt, sync::Arc};

pub(crate) use super::launcher::flat::{FAILURE_LANES, FAILURE_WORDS, HOLE};

macro_rules! arena_ids {
    ($($name:ident => $prefix:literal),+ $(,)?) => {$(
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub(crate) struct $name(pub(crate) usize);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    )+};
}

arena_ids!(FunctionId => "fn", OriginId => "origin", SiteId => "site");

macro_rules! local_ids {
    ($($name:ident => $prefix:literal),+ $(,)?) => {$(
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub(crate) struct $name(pub(crate) FunctionId, pub(crate) usize);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.1)
            }
        }
    )+};
}

local_ids!(BlockId => "bb", ValueId => "%");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scalar {
    I64,
    F32,
    F64,
    Bool,
    /// Opaque UTF-8 byte storage; valid only as a buffer element marker.
    Utf8,
    /// Opaque rows of String, Rune and Int fields with their own text arena;
    /// valid only as a buffer element marker. The length is the row count.
    Rows,
    /// Opaque bytes with no encoding; valid only as a buffer element marker.
    Byte,
}

impl Scalar {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Bool => "bool",
            Self::Utf8 => "utf8",
            Self::Rows => "rows",
            Self::Byte => "byte",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Type {
    Scalar(Scalar),
    Buffer(Scalar),
}

impl Type {
    pub(crate) const I64: Self = Self::Scalar(Scalar::I64);
    pub(crate) const F32: Self = Self::Scalar(Scalar::F32);
    pub(crate) const F64: Self = Self::Scalar(Scalar::F64);
    pub(crate) const BOOL: Self = Self::Scalar(Scalar::Bool);
    pub(crate) const TEXT: Self = Self::Buffer(Scalar::Utf8);
    pub(crate) const ROWS: Self = Self::Buffer(Scalar::Rows);
    pub(crate) const BYTES: Self = Self::Buffer(Scalar::Byte);

    pub(super) fn numeric(self) -> bool {
        matches!(self, Self::I64 | Self::F32 | Self::F64)
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scalar(scalar) => f.write_str(scalar.name()),
            Self::Buffer(element) => write!(f, "buffer<{}>", element.name()),
        }
    }
}

/// Float constants preserve source rounding and the sign of zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Constant {
    I64(i64),
    F32(u32),
    F64(u64),
    Bool(bool),
}

impl Constant {
    pub(crate) fn zero(scalar: Scalar) -> Self {
        match scalar {
            Scalar::I64 => Self::I64(0),
            Scalar::F32 => Self::F32(0),
            Scalar::F64 => Self::F64(0),
            Scalar::Bool => Self::Bool(false),
            Scalar::Utf8 | Scalar::Rows | Scalar::Byte => unreachable!("opaque storage"),
        }
    }

    pub(crate) fn ty(self) -> Type {
        match self {
            Self::I64(_) => Type::I64,
            Self::F32(_) => Type::F32,
            Self::F64(_) => Type::F64,
            Self::Bool(_) => Type::BOOL,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Math {
    Add,
    Sub,
    Mul,
    Div,
}

impl Math {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compare {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Compare {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Le => "le",
            Self::Gt => "gt",
            Self::Ge => "ge",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Effect {
    ReadMemory,
    WriteMemory,
    Host,
}

impl Effect {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ReadMemory => "read-memory",
            Self::WriteMemory => "write-memory",
            Self::Host => "host",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Signature {
    pub(crate) params: Vec<Type>,
    pub(crate) results: Vec<Type>,
    pub(crate) effects: BTreeSet<Effect>,
    pub(crate) can_fail: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Origin {
    pub(crate) graph_slot: Option<usize>,
    pub(crate) operation: Option<SourceSpan>,
    pub(crate) inlined_at: Vec<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailureSite {
    pub(crate) class: FailureClass,
    pub(crate) operation: String,
    /// The oracle message for sites without dynamic diagnostic data. The
    /// lanes of a failure replace each [`HOLE`] in it, in order.
    pub(crate) message: Option<String>,
    pub(crate) origin: Option<OriginId>,
}

impl FailureSite {
    /// Whether both report the same failure, apart from the place.
    pub(crate) fn same_meaning(&self, other: &Self) -> bool {
        let Self {
            class,
            operation,
            message,
            origin: _,
        } = self;
        (class, operation, message) == (&other.class, &other.operation, &other.message)
    }

    /// Whether `other` reports this failure with the place of a call before its
    /// words, as in `a.tes:line 3: matmul sum overflow`.
    pub(crate) fn placed_in(&self, other: &Self) -> bool {
        let place = |message: &String| {
            let place = other.message.as_ref()?.strip_suffix(message)?;
            let (file, line) = place.strip_suffix(": ")?.rsplit_once("line ")?;
            let line = !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit());
            Some(line && !file.contains(HOLE))
        };
        (&self.class, &self.operation) == (&other.class, &other.operation)
            && self.message.as_ref().and_then(place) == Some(true)
    }

    /// How many lanes complete the message.
    pub(crate) fn holes(&self) -> usize {
        let message = self.message.as_deref().unwrap_or_default();
        message.matches(HOLE).count()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Metadata {
    pub(crate) origin: Option<OriginId>,
    pub(crate) reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Const(Constant),
    /// Zero, for a scalar lane of an alternative that is not selected.
    Padding(Scalar),
    EmptyText,
    /// Inert, non-owning padding for an inactive i64 span lane.
    EmptySpan,
    /// Inert, non-owning padding for an inactive rows lane.
    EmptyRows,
    /// An owner of an empty collection or text, which holds no storage. It
    /// stands where an owner was before its value moved elsewhere.
    EmptyOwner(Type),
    /// Inert, non-owning padding for an inactive bytes lane.
    EmptyBytes,
    /// Immutable static text, valid for the whole program and never owned.
    Text(Arc<str>),
    /// Immutable static bytes, on the terms of `Text`.
    Bytes(Arc<[u8]>),
    Checked(Math, ValueId, ValueId),
    /// Natural exponential at the operand's width through the C library's
    /// `exp` or `expf`, the functions bound by the reference `f64::exp` and
    /// `f32::exp`. Results are `(value, failed)`; a non-finite result sets
    /// `failed` with a zero payload, as for `Checked`.
    CheckedExp(ValueId),
    /// Correctly rounded IEEE square root at the operand's width, as the
    /// reference `sqrt`. A negative nonzero operand sets `failed`.
    CheckedSqrt(ValueId),
    /// Binary64 `hypot` through the C library, the function bound by the
    /// reference `f64::hypot`, with the same result convention.
    CheckedHypot(ValueId, ValueId),
    /// Whether a float's sign bit is set. Unlike a comparison with zero, this
    /// separates the two signed zeros.
    SignBit(ValueId),
    I64ToF64(ValueId),
    I64ToF32(ValueId),
    /// Exact, since every binary32 value is also a binary64 value.
    F32ToF64(ValueId),
    /// Round binary64 to binary32, ties to even. Results are `(value, failed)`;
    /// a result beyond the largest finite value sets `failed` with a zero
    /// payload. A small one becomes subnormal or a zero of the same sign.
    CheckedF64ToF32(ValueId),
    /// Exact conversion of a binary32 or binary64 value to `i64`. Results are
    /// `(value, failed)`; a fractional, non-finite or unrepresentable input
    /// sets `failed` with a zero payload. Either signed zero converts to 0.
    CheckedFloatToI64(ValueId),
    WrapAdd(ValueId, ValueId),
    WrapSub(ValueId, ValueId),
    WrapMul(ValueId, ValueId),
    /// The bits that are set in both words. It cannot fail.
    BitAnd(ValueId, ValueId),
    Compare(Compare, ValueId, ValueId),
    Select(ValueId, ValueId, ValueId),
    Len(ValueId),
    Load(ValueId, ValueId),
    Store(ValueId, ValueId, ValueId),
    Call(FunctionId, Vec<ValueId>),
}

impl Op {
    pub(crate) fn memory_effect(&self) -> Option<Effect> {
        match self {
            Self::Load(..) => Some(Effect::ReadMemory),
            Self::Store(..) => Some(Effect::WriteMemory),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Instruction {
    pub(crate) op: Op,
    pub(crate) results: Vec<ValueId>,
    pub(crate) metadata: Metadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    pub(crate) target: BlockId,
    pub(crate) args: Vec<ValueId>,
}

impl Edge {
    pub(crate) fn new(target: BlockId, args: impl Into<Vec<ValueId>>) -> Self {
        Self {
            target,
            args: args.into(),
        }
    }
}

/// How a call renames the failure sites of its callee, so that a body that
/// several calls share still reports the place of each call.
///
/// This is the whole rule for which call a failure names. The sites of a module
/// are of three kinds, in this order:
///
/// 1. Its own ([`Module::own_sites`]), which belong to no step. No call renames
///    them, and no call renames another site to one of them.
/// 2. The named ones ([`Module::named_sites`]), which already say which call
///    they mean. No call renames them, but a call can rename others to them.
/// 3. All others. A function returns those that it fails at, and those that its
///    calls return or rename to. A call with a shift renames all of them.
///
/// The first two are the common sites. The target of a shift lies wholly in the
/// second or wholly in the third kind. In the second, the call that renames is
/// the last one that decides: the caller returns nothing for it. In the third,
/// a call further out decides again. A call that a recursive function makes of
/// itself has no shift, so the outermost call decides, as in the interpreter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SiteShift {
    /// The first site that the callee can return.
    pub(crate) from: SiteId,
    /// What the caller calls that site. The others follow in the same order.
    pub(crate) to: SiteId,
    pub(crate) count: usize,
}

impl SiteShift {
    pub(crate) fn delta(self) -> i64 {
        self.to.0 as i64 - self.from.0 as i64
    }

    pub(crate) fn apply(self, site: SiteId) -> SiteId {
        // A common site comes before the range.
        if site < self.from {
            return site;
        }
        let at = site.0 - self.from.0;
        assert!(at < self.count, "verified site range");
        SiteId(self.to.0 + at)
    }

    pub(crate) fn source(self) -> std::ops::Range<usize> {
        self.from.0..self.from.0 + self.count
    }

    pub(crate) fn target(self) -> std::ops::Range<usize> {
        self.to.0..self.to.0 + self.count
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Terminator {
    Jump(Edge),
    Branch(ValueId, Edge, Edge),
    /// Bind the callee's results as the success parameters, or return its
    /// failure unchanged. The failure path publishes no results. If owners are
    /// live, it first enters a chain of cleanup blocks, as `Unwind` does; only
    /// cleanup insertion adds that edge.
    TryCall {
        callee: FunctionId,
        args: Vec<ValueId>,
        success: BlockId,
        cleanup: Option<Edge>,
        sites: Option<SiteShift>,
    },
    Return(Vec<ValueId>),
    Fail {
        site: SiteId,
        lane: Option<ValueId>,
    },
    /// A checked failure whose diagnostic needs several integers. Two fit
    /// the record of every caller. More need a site with a hole for each and
    /// [`Module::wide_failures`].
    FailLanes {
        site: SiteId,
        lanes: Vec<ValueId>,
    },
    /// Record a failure and release owners before returning it. The edge
    /// enters a chain of cleanup blocks that failures share; it ends in
    /// `Resume`. Only cleanup insertion creates this and `Resume`.
    Unwind {
        site: SiteId,
        lanes: Vec<ValueId>,
        cleanup: Edge,
    },
    /// Return the failure that `Unwind` or a callee recorded.
    Resume,
}

impl Terminator {
    /// The site and lanes of a failure that starts here.
    pub(crate) fn failure(&self) -> Option<(SiteId, &[ValueId])> {
        match self {
            Self::Fail { site, lane } => Some((*site, lane.as_slice())),
            Self::FailLanes { site, lanes } => Some((*site, lanes)),
            Self::Unwind { site, lanes, .. } => Some((*site, lanes)),
            _ => None,
        }
    }

    pub(crate) fn edges(&self) -> impl DoubleEndedIterator<Item = &Edge> {
        let edges = match self {
            Self::Jump(edge) => [Some(edge), None],
            Self::Branch(_, yes, no) => [Some(yes), Some(no)],
            Self::Unwind { cleanup, .. } => [Some(cleanup), None],
            Self::TryCall { cleanup, .. } => [cleanup.as_ref(), None],
            Self::Return(_) | Self::Fail { .. } | Self::FailLanes { .. } | Self::Resume => {
                [None, None]
            }
        };
        edges.into_iter().flatten()
    }

    pub(crate) fn successors(&self) -> impl DoubleEndedIterator<Item = BlockId> {
        self.edges().map(|edge| edge.target).chain(match self {
            Self::TryCall { success, .. } => Some(*success),
            _ => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Exit {
    pub(crate) term: Terminator,
    pub(crate) metadata: Metadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) params: Vec<ValueId>,
    pub(crate) instructions: Vec<Instruction>,
    pub(crate) exit: Option<Exit>,
    pub(crate) metadata: Metadata,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Body {
    pub(crate) blocks: Vec<Block>,
    pub(crate) value_types: Vec<Type>,
}

impl Op {
    /// The C library function that the operation calls, and its operands. All
    /// of them have the type `ty` of the first result.
    pub(crate) fn libm(&self, ty: Type) -> Option<(&'static str, Vec<ValueId>)> {
        Some(match *self {
            Self::CheckedExp(x) if ty == Type::F32 => ("expf", vec![x]),
            Self::CheckedExp(x) => ("exp", vec![x]),
            Self::CheckedHypot(x, y) => ("hypot", vec![x, y]),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Function {
    pub(crate) name: String,
    pub(crate) signature: Signature,
    /// Absent for a declared external function.
    pub(crate) body: Option<Body>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Module {
    pub(crate) functions: Vec<Function>,
    pub(crate) origins: Vec<Origin>,
    pub(crate) failure_sites: Vec<FailureSite>,
    /// No call renames the sites before this one, so a failure there is the same
    /// from every caller. [`SiteShift`] has the rule.
    pub(crate) common_sites: usize,
    /// How many of them, the last ones, name a call already. The others belong
    /// to the module and to no step.
    pub(crate) named_sites: usize,
    /// Contract clauses, innermost first, whose predicate contains a site.
    pub(crate) clauses: std::collections::BTreeMap<SiteId, Vec<SourceSpan>>,
    /// Whether every caller reserves [`FAILURE_WORDS`] for a failure. The
    /// others keep a record of four words, so only a module that sets this may
    /// have a site with holes.
    pub(crate) wide_failures: bool,
    /// Some rows hold values that may have several owners. Only a runtime with
    /// `rows-boxed` has them.
    pub(crate) shared_rows: bool,
    /// Whether an error set holds the box of a member. A package with
    /// `boxed-members` prints it.
    pub(crate) boxed_members: bool,
    /// Functions that may call each other in a cycle. See `groups.rs`.
    pub(crate) recursive: Vec<BTreeSet<FunctionId>>,
}

impl Module {
    /// How many sites belong to the module and to no step. They come first.
    pub(crate) fn own_sites(&self) -> usize {
        self.common_sites - self.named_sites
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Location {
    pub(crate) function: Option<FunctionId>,
    pub(crate) block: Option<BlockId>,
    pub(crate) instruction: Option<usize>,
}

impl Location {
    pub(super) fn function(function: FunctionId) -> Self {
        Self {
            function: Some(function),
            ..Self::default()
        }
    }

    pub(crate) fn block(block: BlockId) -> Self {
        Self {
            function: Some(block.0),
            block: Some(block),
            instruction: None,
        }
    }

    pub(super) fn instruction(block: BlockId, instruction: usize) -> Self {
        Self {
            instruction: Some(instruction),
            ..Self::block(block)
        }
    }

    pub(crate) fn error(self, kind: Problem) -> Error {
        Error {
            location: self,
            kind,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    MissingFunction(FunctionId),
    DuplicateFunction(FunctionId),
    AlreadyDefined,
    MissingBlock(BlockId),
    MissingEntry,
    EntryPredecessor,
    MissingValue(ValueId),
    DuplicateValue(ValueId),
    UndefinedValue(ValueId),
    DoesNotDominate(ValueId),
    MissingOrigin(OriginId),
    MissingSite(SiteId),
    /// A call renames other sites than its callee can return.
    ShiftRange(SiteId),
    /// A call renames a site to one that says something else.
    ShiftMeaning(SiteId),
    MissingTerminator,
    AfterTerminator,
    /// A cleanup block that does more than release, or that ordinary control
    /// can enter or leave.
    InvalidCleanup,
    /// A failure whose lanes do not fill the holes of its site.
    FailureLanes(SiteId),
    /// A site with more holes than its callers reserve words for.
    WideFailure(SiteId),
    Unreachable,
    Arity {
        role: &'static str,
        expected: usize,
        actual: usize,
    },
    Type {
        value: ValueId,
        expected: Type,
        actual: Type,
    },
    ExpectedNumeric(ValueId),
    ExpectedComparable(ValueId),
    ExpectedBuffer(ValueId),
    NonFiniteConstant,
    TextScalar,
    UndeclaredEffect(Effect),
    FallibleCall(FunctionId),
    ExternalTryCall(FunctionId),
    RecursiveCall,
    /// A declared recursive group that is none.
    RecursiveGroup(&'static str),
    /// A call of a recursive function that could make calls endless.
    RecursiveDepth(&'static str),
    UndeclaredFailure,
    /// A sound program that the backend does not lower.
    Unsupported(&'static str),
    /// A mistake of the compiler, not of the program.
    Internal(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Error {
    pub(crate) location: Location,
    pub(crate) kind: Problem,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(function) = self.location.function {
            write!(f, "{function}: ")?;
        }
        if let Some(block) = self.location.block {
            write!(f, "{block}: ")?;
        }
        if let Some(instruction) = self.location.instruction {
            write!(f, "instruction {instruction}: ")?;
        }
        match self.kind {
            Problem::MissingFunction(id) => write!(f, "unknown function {id}"),
            Problem::DuplicateFunction(id) => write!(f, "name already used by {id}"),
            Problem::AlreadyDefined => f.write_str("function already has a body"),
            Problem::MissingBlock(id) => write!(f, "unknown block {id} in {}", id.0),
            Problem::MissingEntry => f.write_str("missing entry block"),
            Problem::EntryPredecessor => f.write_str("branch to entry block"),
            Problem::InvalidCleanup => f.write_str("invalid failure cleanup block"),
            Problem::MissingValue(id) => write!(f, "unknown value {id} in {}", id.0),
            Problem::DuplicateValue(id) => write!(f, "{id} has more than one definition"),
            Problem::UndefinedValue(id) => write!(f, "{id} has no definition"),
            Problem::DoesNotDominate(id) => write!(f, "{id} does not dominate its use"),
            Problem::MissingOrigin(id) => write!(f, "unknown origin {id}"),
            Problem::MissingSite(id) => write!(f, "unknown failure site {id}"),
            Problem::ShiftRange(id) => {
                write!(
                    f,
                    "call renames other failure sites than its callee returns, from {id}"
                )
            }
            Problem::ShiftMeaning(id) => {
                write!(
                    f,
                    "call renames {id} to a failure site that says something else"
                )
            }
            Problem::FailureLanes(id) => {
                write!(f, "the lanes of a failure do not match failure {id}")
            }
            Problem::WideFailure(id) => {
                write!(f, "the callers have no room for the lanes of failure {id}")
            }
            Problem::MissingTerminator => f.write_str("missing terminator"),
            Problem::AfterTerminator => f.write_str("block already terminated"),
            Problem::Unreachable => f.write_str("block is unreachable"),
            Problem::Arity {
                role,
                expected,
                actual,
            } => {
                write!(f, "{role}: expected {expected} values, got {actual}")
            }
            Problem::Type {
                value,
                expected,
                actual,
            } => {
                write!(f, "{value}: expected {expected}, got {actual}")
            }
            Problem::ExpectedNumeric(id) => write!(f, "{id}: expected a numeric scalar"),
            Problem::ExpectedComparable(id) => write!(f, "{id}: expected comparable scalars"),
            Problem::ExpectedBuffer(id) => write!(f, "{id}: expected a buffer"),
            Problem::NonFiniteConstant => f.write_str("non-finite float constant"),
            Problem::TextScalar => f.write_str("UTF-8 storage has no scalar element type"),
            Problem::UndeclaredEffect(effect) => write!(f, "undeclared effect {}", effect.name()),
            Problem::FallibleCall(id) => write!(f, "call to fallible {id} requires a failure edge"),
            Problem::ExternalTryCall(id) => {
                write!(f, "checked call to external {id} is unsupported")
            }
            Problem::RecursiveCall => f.write_str("recursive native call cycle is unsupported"),
            Problem::RecursiveGroup(why) => write!(f, "invalid recursive group: {why}"),
            Problem::RecursiveDepth(why) => write!(f, "unbounded recursion: {why}"),
            Problem::UndeclaredFailure => f.write_str("failure not declared by signature"),
            Problem::Unsupported(why) => f.write_str(why),
            Problem::Internal(why) => write!(
                f,
                "internal error in the Tessera compiler, not in this program: {why}; please report it"
            ),
        }
    }
}

impl std::error::Error for Error {}
