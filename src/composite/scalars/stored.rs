//! A scalar plan as bytes, for the second run of a native program with Ints of any
//! size (bn-ox7c5). A build writes the plan into the program, and the evaluator there
//! reads it.
//!
//! - What follows from the steps is not stored: the reader computes it again with the
//!   functions that the compiler uses ([`Plan::derive`]).
//! - Places are stored as the user sees them, so the reader needs no source text.
//! - The evaluator and the build come from the same source. The head has a digest of it,
//!   in place of a version, and a checksum of the rest. Behind these, the reader still
//!   checks every length, index and number, and it has no unsafe code. It does not check
//!   the types of the steps again: for them it relies on the head.
//!
//! `stored!` makes both directions from one list. A variant or a field that is missing
//! there does not compile, so nothing new can be forgotten.
use super::{
    Block, FoldBudget, Interpolation, Kind, Plan, Scalar, ScalarOp, Step, TaskGroup, TaskPair,
    TextOp,
    folding::Folds,
    recursion::{Callee, Function},
    runtime::{Binary, Brand, BrandRole, Nominal, NominalInfo, Unary},
    symbolic,
};
use crate::{
    SourceSpan,
    modules::{
        ChannelOp, HostOp, Linked, NetworkOp, ProcessOp, TaskOp, TimeOp, variants::Constructor,
    },
    products::Layout,
};
use std::{collections::HashMap, ops::Range, path::PathBuf, sync::Arc};

/// Of all files in `src`, from the build scripts of both packages.
const SOURCE: &str = env!("TESSERA_SOURCE_ID");
const MAGIC: &[u8; 8] = b"TSPLAN01";
const CHECKSUM: usize = 16;

/// Why a program has no second run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refused(pub(crate) String);

/// The bytes are not a plan of this source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damaged;
type Read<T> = Result<T, Damaged>;

fn head() -> Vec<u8> {
    let source = blake3::hash(SOURCE.as_bytes());
    [&MAGIC[..], &source.as_bytes()[..CHECKSUM]].concat()
}

fn checksum(body: &[u8]) -> [u8; CHECKSUM] {
    let sum = blake3::hash(body);
    sum.as_bytes()[..CHECKSUM].try_into().unwrap()
}

/// Entries that are stored once, in the order of their first use. The bytes of an
/// entry name what it contains by number, so equal bytes are equal entries.
#[derive(Default)]
struct Entries {
    known: HashMap<Vec<u8>, usize>,
    bytes: Vec<u8>,
}

impl Entries {
    fn number(&mut self, entry: Vec<u8>) -> usize {
        let next = self.known.len();
        if let Some(&known) = self.known.get(&entry) {
            return known;
        }
        self.bytes.extend(&entry);
        self.known.insert(entry, next);
        next
    }
}

pub(super) struct Writer<'a> {
    out: Vec<u8>,
    /// The slot that the current step fills. Its operands are mostly near.
    slot: usize,
    texts: Entries,
    names: Entries,
    kinds: Entries,
    constructors: Entries,
    places: Entries,
    /// Each call that was expanded: how deep it is, and its place.
    calls: Entries,
    /// All that the plan can call.
    functions: &'a [Arc<Function>],
    /// The source of the plan being written, which knows where its text comes from.
    source: &'a Linked,
    refused: Option<Refused>,
}

pub(super) struct Reader<'a> {
    rest: &'a [u8],
    slot: usize,
    /// The slots of the current plan.
    slots: usize,
    texts: Vec<String>,
    names: Vec<Nominal>,
    kinds: Vec<Kind>,
    constructors: Vec<Constructor>,
    places: Vec<SourceSpan>,
    calls: Vec<(usize, Option<SourceSpan>)>,
    functions: Vec<Arc<Function>>,
}

pub(super) trait Stored: Sized {
    fn write(&self, to: &mut Writer<'_>);
    fn read(from: &mut Reader<'_>) -> Read<Self>;
}

/// Numbers of 7 bits, the lowest first.
fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn zigzag(value: i64) -> u64 {
    (value << 1 ^ value >> 63) as u64
}

impl Writer<'_> {
    fn number(&mut self, value: usize) {
        varint(&mut self.out, value as u64);
    }

    pub(super) fn refuse(&mut self, why: &str) {
        self.refused.get_or_insert_with(|| Refused(why.into()));
    }

    /// Write something for a table on its own.
    fn apart(&mut self, write: impl FnOnce(&mut Self)) -> Vec<u8> {
        let around = std::mem::take(&mut self.out);
        write(self);
        std::mem::replace(&mut self.out, around)
    }

    fn all<T: Stored>(&mut self, items: &[T]) {
        self.number(items.len());
        items.iter().for_each(|item| item.write(self));
    }
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Read<u8> {
        let (&byte, rest) = self.rest.split_first().ok_or(Damaged)?;
        self.rest = rest;
        Ok(byte)
    }

    fn take(&mut self, count: usize) -> Read<&'a [u8]> {
        let (part, rest) = self.rest.split_at_checked(count).ok_or(Damaged)?;
        self.rest = rest;
        Ok(part)
    }

    fn varint(&mut self) -> Read<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            let bits = u64::from(byte & 0x7f);
            // Bits that do not fit, and a longer form of a shorter number.
            if bits << shift >> shift != bits || byte == 0 && shift > 0 {
                return Err(Damaged);
            }
            value |= bits << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(Damaged)
    }

    fn number(&mut self) -> Read<usize> {
        self.varint()?.try_into().map_err(|_| Damaged)
    }

    /// How many items follow. Each has a byte at least, so no length can ask for more
    /// memory than the plan is long.
    fn count(&mut self) -> Read<usize> {
        self.number().and_then(|count| match count {
            count if count <= self.rest.len() => Ok(count),
            _ => Err(Damaged),
        })
    }

    fn entry<T: Clone>(&mut self, table: impl Fn(&Self) -> &Vec<T>) -> Read<T> {
        let at = self.number()?;
        table(self).get(at).cloned().ok_or(Damaged)
    }

    fn all<T: Stored>(&mut self) -> Read<Vec<T>> {
        (0..self.count()?).map(|_| T::read(self)).collect()
    }
}

/// Makes `Stored` for enums and structs from their variants and fields. A variant
/// after `refused` has no second run, for the reason given.
macro_rules! stored {
    (enum $name:ident {
        $($variant:ident $(($($item:ident),+))? $({ $($field:ident),+ })?),+ $(,)?
    } $(refused { $($gone:ident: $why:literal),+ $(,)? })?) => {
        impl $crate::composite::scalars::stored::Stored for $name {
            fn write(&self, to: &mut $crate::composite::scalars::stored::Writer<'_>) {
                enum Tag { $($variant),+ }
                match self {
                    $(Self::$variant $(($($item),+))? $({ $($field),+ })? => {
                        to.tag(Tag::$variant as u8);
                        $($($crate::composite::scalars::stored::Stored::write($item, to);)+)?
                        $($($crate::composite::scalars::stored::Stored::write($field, to);)+)?
                    })+
                    $($(Self::$gone { .. } => to.refuse($why),)+)?
                }
            }

            fn read(
                from: &mut $crate::composite::scalars::stored::Reader<'_>,
            ) -> Result<Self, $crate::composite::scalars::stored::Damaged> {
                enum Tag { $($variant),+ }
                let tag = from.tag()?;
                $(if tag == Tag::$variant as u8 {
                    $($(let $item = $crate::composite::scalars::stored::Stored::read(from)?;)+)?
                    $($(let $field = $crate::composite::scalars::stored::Stored::read(from)?;)+)?
                    return Ok(Self::$variant $(($($item),+))? $({ $($field),+ })?);
                })+
                Err($crate::composite::scalars::stored::Damaged)
            }
        }
    };
    (struct $name:ident { $($field:ident),+ $(,)? }) => {
        impl $crate::composite::scalars::stored::Stored for $name {
            fn write(&self, to: &mut $crate::composite::scalars::stored::Writer<'_>) {
                let Self { $($field),+ } = self;
                $($crate::composite::scalars::stored::Stored::write($field, to);)+
            }

            fn read(
                from: &mut $crate::composite::scalars::stored::Reader<'_>,
            ) -> Result<Self, $crate::composite::scalars::stored::Damaged> {
                $(let $field = $crate::composite::scalars::stored::Stored::read(from)?;)+
                Ok(Self { $($field),+ })
            }
        }
    };
}
pub(super) use stored;

impl Writer<'_> {
    pub(super) fn tag(&mut self, tag: u8) {
        self.out.push(tag);
    }
}

impl Reader<'_> {
    pub(super) fn tag(&mut self) -> Read<u8> {
        self.byte()
    }
}

/// Operations by their names, which exist in both directions already. A name that does
/// not lead back to its operation is refused when a program is built.
macro_rules! named {
    ($($name:ident: $from:expr, $why:literal;)+) => {$(
        impl Stored for $name {
            fn write(&self, to: &mut Writer<'_>) {
                let name = self.name();
                if $from(name) != Some(*self) {
                    to.refuse($why);
                }
                to.text(name);
            }

            fn read(from: &mut Reader<'_>) -> Read<Self> {
                $from(&String::read(from)?).ok_or(Damaged)
            }
        }
    )+};
}

/// Some operations have a name that no program can write.
fn text_op(name: &str) -> Option<TextOp> {
    Some(match name {
        "index" => TextOp::Index,
        "reverse" => TextOp::Reverse,
        "sum" => TextOp::Reduce(Binary::Add),
        "product" => TextOp::Reduce(Binary::Mul),
        name => return TextOp::named(name),
    })
}

named! {
    TextOp: text_op, "an operation on texts or tables without a name";
    TaskOp: TaskOp::named, "a task operation without a name";
    ChannelOp: ChannelOp::named, "a channel operation without a name";
    TimeOp: TimeOp::named, "an operation on time without a name";
    ProcessOp: ProcessOp::named, "an operation on the process without a name";
    NetworkOp: NetworkOp::named, "a network operation without a name";
}

stored! {
    enum HostOp {
        ReadText, WithFile, ReadUpTo, StreamFile, WriteText, Rename, Print, PrintOrFail,
        TryReadText, ReadBytes, TryReadBytes, ReadStdinText, ReadStdinBytes, TryWriteText,
        TryRename, ReplaceFileAtomic, TryPrint, PrintError, SystemSeed, Time(op), Task(op),
        Channel(op), Process(op), Network(op),
    } refused {
        Crypto: "std.crypto",
        // A step for these is a `ScalarOp::Origin`.
        Origin: "a scope that is not lowered",
    }
}
stored! {
    enum ScalarOp {
        Argument(at), Constant(value, single), Collection(items), Product(layout, items),
        Construct(constructor, items), Ascribe(ty, boundary), ToSeq, Field(name),
        RecordUpdate(fields), MatchProject(projection), Match(branch), Unary(op),
        Binary(op, right), Elementwise(op, right), Text(op, args), Interpolate(parts),
        Host(op, args), Task(op, body), TaskGroup(group), TaskPair(pair), PairInput(op),
        Channel(op, item), Origin(op), WithFile { scope, body }, ReadUpTo { scope }, Recurse(callee, args),
        Sum(op), Stream(op), Boundary(body), Contract { predicate, result }, MapErrInput,
        MapErr { input, mapper }, Map { item, body, parallel }, ParSum, MapItem, FoldItem,
        FoldState, TryFold { seed, arguments, body }, Select { arms }, Logical { rhs, and },
        Chain(links), Repeat(repeat), LoopInput { item }, Transition { stop },
    } refused {
        ArrayCall: "a helper that the evaluator for arrays runs",
        ArrayStep: "an ArrayCall after type inference",
        Near: "assertNear of a test",
        ExpectFailure: "expectFailure of a test",
    }
}
stored! {
    enum BrandRole { Rows, Mask, Tenant } refused {
        Parameters: "parameters of std.origin",
        State: "parameters of std.origin",
    }
}

/// Its numbers tell scopes apart. They are places in the source, not in the plan.
impl Stored for Brand {
    fn write(&self, to: &mut Writer<'_>) {
        let Self { scope, file, line } = self;
        to.number(*scope);
        file.write(to);
        to.number(*line);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        Ok(Self {
            scope: from.number()?,
            file: Stored::read(from)?,
            line: from.number()?,
        })
    }
}
stored! { struct Block { steps, result } }
stored! { enum Interpolation { Text(text), Value(slot) } }
stored! { struct TaskPair { op, blocks, input } }
stored! { struct TaskGroup { op, bodies, rights, limit, item, deadline } }
stored! {
    enum Unary {
        Neg, Not, Assert, Require, ToInt, ToI64, ToU8, ToRune, ToRange(low, high), ToReal,
        ToF32, Sqrt,
    } refused { Measure: "a bench" }
}
stored! {
    enum Binary {
        Add, Sub, Mul, Div, Quotient, QuotientResult, Equal, Unequal, Less, LessEqual, Greater,
        GreaterEqual,
    }
}

impl Stored for bool {
    fn write(&self, to: &mut Writer<'_>) {
        to.tag((*self).into());
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        match from.tag()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Damaged),
        }
    }
}

/// A slot or a step, as its number or as its distance from the current slot, whichever
/// is shorter. A few other numbers of a plan are stored in the same way.
impl Stored for usize {
    fn write(&self, to: &mut Writer<'_>) {
        let near = zigzag(to.slot as i64 - *self as i64) << 1;
        varint(&mut to.out, near.min((*self as u64) << 1 | 1));
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let value = from.varint()?;
        let number = if value & 1 == 1 {
            value >> 1
        } else {
            let far = value >> 1;
            let distance = (far >> 1) as i64 ^ -((far & 1) as i64);
            (from.slot as i64)
                .checked_sub(distance)
                .and_then(|number| number.try_into().ok())
                .ok_or(Damaged)?
        };
        // Every slot, step and argument of a plan is below this.
        match number.try_into() {
            Ok(number) if number < from.slots => Ok(number),
            _ => Err(Damaged),
        }
    }
}

impl Stored for i64 {
    fn write(&self, to: &mut Writer<'_>) {
        varint(&mut to.out, zigzag(*self));
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let value = from.varint()?;
        Ok((value >> 1) as i64 ^ -((value & 1) as i64))
    }
}

impl Stored for f64 {
    fn write(&self, to: &mut Writer<'_>) {
        to.out.extend(self.to_bits().to_le_bytes());
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let bits = from.take(8)?.try_into().map_err(|_| Damaged)?;
        Ok(Self::from_bits(u64::from_le_bytes(bits)))
    }
}

impl Stored for f32 {
    fn write(&self, to: &mut Writer<'_>) {
        to.out.extend(self.to_bits().to_le_bytes());
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let bits = from.take(4)?.try_into().map_err(|_| Damaged)?;
        Ok(Self::from_bits(u32::from_le_bytes(bits)))
    }
}

impl Stored for char {
    fn write(&self, to: &mut Writer<'_>) {
        to.number(*self as usize);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let code = from.number()?.try_into().map_err(|_| Damaged)?;
        Self::from_u32(code).ok_or(Damaged)
    }
}

impl Writer<'_> {
    fn text(&mut self, text: &str) {
        let mut entry = Vec::with_capacity(text.len() + 2);
        varint(&mut entry, text.len() as u64);
        entry.extend(text.as_bytes());
        let number = self.texts.number(entry);
        self.number(number);
    }
}

impl Stored for String {
    fn write(&self, to: &mut Writer<'_>) {
        to.text(self);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        from.entry(|from| &from.texts)
    }
}

impl Stored for PathBuf {
    fn write(&self, to: &mut Writer<'_>) {
        match self.to_str() {
            Some(path) => to.text(path),
            None => to.refuse("a source whose path is not UTF-8"),
        }
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        String::read(from).map(Self::from)
    }
}

impl<T: Stored> Stored for Option<T> {
    fn write(&self, to: &mut Writer<'_>) {
        self.is_some().write(to);
        if let Some(value) = self {
            value.write(to);
        }
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        bool::read(from)?.then(|| T::read(from)).transpose()
    }
}

impl<T: Stored> Stored for Box<T> {
    fn write(&self, to: &mut Writer<'_>) {
        T::write(self, to);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        T::read(from).map(Self::new)
    }
}

impl<T: Stored> Stored for Vec<T> {
    fn write(&self, to: &mut Writer<'_>) {
        to.all(self);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        from.all()
    }
}

impl<T: Stored, const N: usize> Stored for [T; N] {
    fn write(&self, to: &mut Writer<'_>) {
        self.iter().for_each(|item| item.write(to));
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let items: Vec<_> = (0..N).map(|_| T::read(from)).collect::<Read<_>>()?;
        items.try_into().map_err(|_| Damaged)
    }
}

impl<A: Stored, B: Stored> Stored for (A, B) {
    fn write(&self, to: &mut Writer<'_>) {
        self.0.write(to);
        self.1.write(to);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        Ok((A::read(from)?, B::read(from)?))
    }
}

impl Stored for Range<usize> {
    fn write(&self, to: &mut Writer<'_>) {
        self.start.write(to);
        to.number(self.end - self.start);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        let start = usize::read(from)?;
        let end = start.checked_add(from.number()?).ok_or(Damaged)?;
        // The last slot is that of the last step.
        if end < from.slots {
            Ok(start..end)
        } else {
            Err(Damaged)
        }
    }
}

impl<T: Stored> Stored for Layout<T> {
    fn write(&self, to: &mut Writer<'_>) {
        match self {
            Self::Leaf(leaf) => {
                to.tag(0);
                leaf.write(to);
            }
            Self::Record(fields) => {
                to.tag(1);
                fields.write(to);
            }
            Self::Tuple(items) => {
                to.tag(2);
                items.write(to);
            }
        }
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        Ok(match from.tag()? {
            0 => Self::Leaf(T::read(from)?),
            1 => Self::Record(Stored::read(from)?),
            2 => Self::Tuple(Stored::read(from)?),
            _ => return Err(Damaged),
        })
    }
}

/// The compiler has compared the types of each call by now.
impl Stored for symbolic::Boundary {
    fn write(&self, _: &mut Writer<'_>) {}

    fn read(_: &mut Reader<'_>) -> Read<Self> {
        Err(Damaged)
    }
}

/// What a source text can say, and what a conversion makes of it.
impl Stored for Scalar {
    fn write(&self, to: &mut Writer<'_>) {
        match self {
            Self::Unit => to.tag(0),
            Self::Bool(value) => {
                to.tag(1);
                value.write(to);
            }
            // An Int beyond 64 bits has no spelling, but folding could make one.
            Self::Int(value) => match value.word_or_error() {
                Ok(word) => {
                    to.tag(2);
                    word.write(to);
                }
                Err(_) => to.refuse("a constant beyond 64 bits"),
            },
            Self::Real(value) => {
                to.tag(3);
                value.write(to);
            }
            Self::F32(value) => {
                to.tag(4);
                value.write(to);
            }
            Self::Rune(value) => {
                to.tag(5);
                value.write(to);
            }
            Self::String(value) => {
                to.tag(6);
                to.text(value);
            }
            Self::Bytes(value) => {
                to.tag(7);
                to.number(value.len());
                to.out.extend(value.iter());
            }
            _ => to.refuse("a constant that is no number, text or Bytes"),
        }
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        Ok(match from.tag()? {
            0 => Self::Unit,
            1 => Self::Bool(Stored::read(from)?),
            2 => Self::int(Stored::read(from)?),
            3 => Self::Real(Stored::read(from)?),
            4 => Self::F32(Stored::read(from)?),
            5 => Self::Rune(Stored::read(from)?),
            6 => Self::String(String::read(from)?.into()),
            7 => {
                let length = from.count()?;
                Self::Bytes(from.take(length)?.to_vec().into())
            }
            _ => return Err(Damaged),
        })
    }
}

impl Stored for Nominal {
    fn write(&self, to: &mut Writer<'_>) {
        let NominalInfo {
            module,
            name,
            snapshot,
            opaque,
            secret,
            key,
            arity,
        } = &**self;
        let entry = to.apart(|to| {
            module.write(to);
            name.write(to);
            to.out.extend(snapshot);
            [*opaque, *secret, *key].write(to);
            to.number(*arity);
        });
        let number = to.names.number(entry);
        to.number(number);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        from.entry(|from| &from.names)
    }
}

fn nominal(from: &mut Reader<'_>) -> Read<Nominal> {
    let (module, name) = Stored::read(from)?;
    let snapshot = from.take(32)?.try_into().map_err(|_| Damaged)?;
    let [opaque, secret, key] = Stored::read(from)?;
    Ok(Nominal::from(NominalInfo {
        module,
        name,
        snapshot,
        opaque,
        secret,
        key,
        arity: from.number()?,
    }))
}

impl Stored for Constructor {
    fn write(&self, to: &mut Writer<'_>) {
        let Self {
            nominal,
            case,
            payload,
            parameters,
            checked_payload,
        } = self;
        let entry = to.apart(|to| {
            nominal.write(to);
            case.write(to);
            payload.write(to);
            parameters.write(to);
            checked_payload.write(to);
        });
        let number = to.constructors.number(entry);
        to.number(number);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        from.entry(|from| &from.constructors)
    }
}

fn constructor(from: &mut Reader<'_>) -> Read<Constructor> {
    Ok(Constructor {
        nominal: Stored::read(from)?,
        case: Stored::read(from)?,
        payload: Stored::read(from)?,
        parameters: Stored::read(from)?,
        checked_payload: Stored::read(from)?,
    })
}

/// The entries of the table of types. A type names those inside it, which come before.
macro_rules! kinds {
    (
        plain { $($plain:ident),+ $(,)? }
        of { $($of:ident($($item:ident),+)),+ $(,)? }
        refused { $($gone:ident: $why:literal),+ $(,)? }
    ) => {
        impl Stored for Kind {
            fn write(&self, to: &mut Writer<'_>) {
                enum Tag { Int, Dense, Tuple, Record, ErrorSet, Nominal, Applied, Branded, $($plain,)+ $($of,)+ }
                let entry = to.apart(|to| match self {
                    Self::Int(range) => {
                        to.tag(Tag::Int as u8);
                        range.write(to);
                    }
                    Self::Dense(item, shape) => {
                        to.tag(Tag::Dense as u8);
                        item.as_ref().write(to);
                        to.number(shape.len());
                        for length in shape.iter() {
                            // A length has no place in the plan, and can be large.
                            to.number(length.map_or(0, |length| length + 1));
                        }
                    }
                    Self::Tuple(items) => {
                        to.tag(Tag::Tuple as u8);
                        to.all(items);
                    }
                    Self::Record(fields) => {
                        to.tag(Tag::Record as u8);
                        to.all(fields);
                    }
                    Self::ErrorSet(names) => {
                        to.tag(Tag::ErrorSet as u8);
                        to.all(names);
                    }
                    Self::Nominal(name) => {
                        to.tag(Tag::Nominal as u8);
                        name.write(to);
                    }
                    Self::Applied(name, items) => {
                        to.tag(Tag::Applied as u8);
                        name.write(to);
                        to.all(items);
                    }
                    Self::Branded(role, brand, item) => {
                        to.tag(Tag::Branded as u8);
                        role.write(to);
                        brand.write(to);
                        item.as_ref().write(to);
                    }
                    $(Self::$plain => to.tag(Tag::$plain as u8),)+
                    $(Self::$of($($item),+) => {
                        to.tag(Tag::$of as u8);
                        $($item.as_ref().write(to);)+
                    })+
                    $(Self::$gone { .. } => to.refuse($why),)+
                });
                let number = to.kinds.number(entry);
                to.number(number);
            }

            fn read(from: &mut Reader<'_>) -> Read<Self> {
                from.entry(|from| &from.kinds)
            }
        }

        fn kind(from: &mut Reader<'_>) -> Read<Kind> {
            enum Tag { Int, Dense, Tuple, Record, ErrorSet, Nominal, Applied, Branded, $($plain,)+ $($of,)+ }
            let tag = from.tag()?;
            Ok(match tag {
                tag if tag == Tag::Int as u8 => Kind::Int(Stored::read(from)?),
                tag if tag == Tag::Dense as u8 => {
                    let item = Kind::read(from)?;
                    let shape = (0..from.count()?).map(|_| Ok(from.number()?.checked_sub(1)));
                    Kind::Dense(item.into(), shape.collect::<Read<_>>()?)
                }
                tag if tag == Tag::Tuple as u8 => Kind::Tuple(from.all()?.into()),
                tag if tag == Tag::Record as u8 => Kind::Record(from.all()?.into()),
                tag if tag == Tag::ErrorSet as u8 => Kind::ErrorSet(from.all()?.into()),
                tag if tag == Tag::Nominal as u8 => Kind::Nominal(Stored::read(from)?),
                tag if tag == Tag::Applied as u8 => {
                    Kind::Applied(Stored::read(from)?, from.all()?.into())
                }
                tag if tag == Tag::Branded as u8 => {
                    let (role, brand) = Stored::read(from)?;
                    Kind::Branded(role, brand, Kind::read(from)?.into())
                }
                $(tag if tag == Tag::$plain as u8 => Kind::$plain,)+
                $(tag if tag == Tag::$of as u8 => {
                    $(let $item = Kind::read(from)?.into();)+
                    Kind::$of($($item),+)
                })+
                _ => return Err(Damaged),
            })
        }
    };
}
kinds! {
    plain {
        I64, U8, Real, F32, Bool, Unit, Rune, String, Bytes, Bottom, Utf8Error, IoError,
        RandomKey, RandomSeedError, Duration, Instant, Timestamp, OwnedFile, NativeString, Path,
        NetHandle,
    }
    of {
        Seq(item), Map(key, value), Set(item), Option(item), Result(ok, error),
        Stream(item, error), Task(item), Sender(item), Receiver(item),
        Transition(next, done),
    }
    refused {
        EntropyError: "std.crypto",
        SigningKey: "std.crypto",
        Secret: "Secret values",
    }
}

impl Writer<'_> {
    /// The number of a place that the user can see.
    fn place(&mut self, place: &SourceSpan) -> usize {
        let SourceSpan {
            file,
            line,
            start,
            end,
        } = place;
        let entry = self.apart(|to| {
            file.write(to);
            to.number(*line);
            to.number(*start);
            to.number(end.saturating_sub(*start));
        });
        self.places.number(entry)
    }
}

impl Stored for SourceSpan {
    fn write(&self, to: &mut Writer<'_>) {
        let seen = to.source.original_span(self.clone());
        let number = to.place(seen.as_ref().unwrap_or(self));
        to.number(number);
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        from.entry(|from| &from.places)
    }
}

fn place(from: &mut Reader<'_>) -> Read<SourceSpan> {
    let file = Stored::read(from)?;
    let (line, start) = (from.number()?, from.number()?);
    Ok(SourceSpan {
        file,
        line,
        start,
        end: start.checked_add(from.number()?).ok_or(Damaged)?,
    })
}

impl Stored for Callee {
    fn write(&self, to: &mut Writer<'_>) {
        let function = self.function();
        let at = to
            .functions
            .iter()
            .position(|it| Arc::ptr_eq(it, &function));
        to.number(at.expect("collected before"));
    }

    fn read(from: &mut Reader<'_>) -> Read<Self> {
        Ok(from.entry(|from| &from.functions)?.callee())
    }
}

/// One step: its operation and its places.
fn write_step(step: &Step, to: &mut Writer<'_>, last: &mut (usize, usize)) {
    let Step {
        src,
        op,
        // For errors of the compiler.
        line: _,
        origin,
        call,
        call_lines: _,
        helper_depth,
    } = step;
    src.write(to);
    match op {
        ScalarOp::Ascribe(ty, _) => ScalarOp::Ascribe(ty.clone(), None).write(to),
        op => op.write(to),
    }
    // Without a place that the user can see, a failure has none.
    let seen = |span: &Option<SourceSpan>| to.source.original_span(span.clone()?);
    let (origin, place) = (seen(origin), seen(call));
    let origin = origin.map_or(0, |place| to.place(&place) + 1);
    let call = to.apart(|to| {
        to.number(*helper_depth);
        place.write(to);
    });
    let call = to.calls.number(call);
    // The next step is mostly near in the source too.
    varint(&mut to.out, zigzag(origin as i64 - last.0 as i64));
    varint(&mut to.out, zigzag(call as i64 - last.1 as i64));
    *last = (origin, call);
}

fn read_step(from: &mut Reader<'_>, last: &mut (i64, i64)) -> Read<Step> {
    let src = usize::read(from)?;
    // A step reads what is there already.
    if src >= from.slot {
        return Err(Damaged);
    }
    let op = ScalarOp::read(from)?;
    let mut next = |last: &mut i64| {
        *last = last.checked_add(i64::read(from)?).ok_or(Damaged)?;
        usize::try_from(*last).map_err(|_| Damaged)
    };
    let (origin, call) = (next(&mut last.0)?, next(&mut last.1)?);
    let origin = match origin.checked_sub(1) {
        Some(at) => Some(from.places.get(at).cloned().ok_or(Damaged)?),
        None => None,
    };
    let (helper_depth, call) = from.calls.get(call).cloned().ok_or(Damaged)?;
    Ok(Step {
        src,
        op,
        line: 0,
        origin,
        call,
        call_lines: vec![],
        helper_depth,
    })
}

fn write_plan(plan: &Plan, to: &mut Writer<'_>) {
    // A new field needs a decision here: store it, or compute it in `derive`.
    let Plan {
        inputs,
        extent_signature,
        slots,
        steps,
        outputs,
        output_kinds,
        result_layout,
        structured,
        signature,
        array_reads,
        growing,
        // Computed again.
        has_secret_data: _,
        ordering,
        continuations: _,
        data: _,
        folds: _,
        ranges: _,
        // Settings of a run that native programs do not have.
        strict_optimization: _,
        measured: _,
        // For the compiler. A native program has the lints beside its code, and prints
        // them after a run that succeeds.
        closures: _,
        regions: _,
        durable_names: _,
        durable_output: _,
        lints: _,
        recursive: _,
        #[cfg(debug_assertions)]
            equal_lengths: _,
    } = plan;
    to.number(slots.len());
    to.slot = 0;
    inputs.write(to);
    slots.iter().for_each(|kind| kind.write(to));
    let mut last = (0, 0);
    for (index, step) in steps.iter().enumerate() {
        to.slot = index + 1;
        write_step(step, to, &mut last);
    }
    extent_signature.write(to);
    outputs.write(to);
    output_kinds.write(to);
    result_layout.write(to);
    structured.write(to);
    let signature = (signature.clone()).and_then(|span| to.source.original_span(span));
    signature.write(to);
    array_reads.iter().copied().collect::<Vec<_>>().write(to);
    let growing: Vec<_> = growing
        .iter()
        .map(|(&at, &mark)| (at, mark as i64))
        .collect();
    growing.write(to);
    // These follow from the source: whether it has effects, and its library calls.
    ordering.is_some().write(to);
    plan.made_ranges().write(to);
}

/// A plan as it was stored, and what its derivation needs.
struct Unfinished {
    plan: Plan,
    ordered: bool,
    made: Option<Vec<(usize, (usize, usize))>>,
}

impl Unfinished {
    fn finish(self) -> Plan {
        let Self {
            mut plan,
            ordered,
            made,
        } = self;
        plan.folds = Folds::plan(&plan.steps, &plan.slots, FoldBudget::default());
        plan.derive(ordered, made);
        plan
    }
}

fn read_plan(from: &mut Reader<'_>) -> Read<Unfinished> {
    from.slots = from.count()?;
    from.slot = 0;
    let inputs: Vec<Kind> = Stored::read(from)?;
    let slots: Vec<Kind> = (0..from.slots)
        .map(|_| Kind::read(from))
        .collect::<Read<_>>()?;
    let mut last = (0, 0);
    let mut steps = Vec::with_capacity(from.slots);
    // The first slot is the first input, and each step fills one.
    for slot in 1..from.slots {
        from.slot = slot;
        steps.push(read_step(from, &mut last)?);
    }
    let extent_signature = Stored::read(from)?;
    let outputs: Vec<(String, usize)> = Stored::read(from)?;
    let output_kinds: Vec<Kind> = Stored::read(from)?;
    let result_layout: Layout<usize> = Stored::read(from)?;
    let structured = bool::read(from)?;
    let signature = Stored::read(from)?;
    let array_reads: Vec<usize> = Stored::read(from)?;
    let growing: Vec<(usize, i64)> = Stored::read(from)?;
    let ordered = bool::read(from)?;
    let made: Option<Vec<(usize, (usize, usize))>> = Stored::read(from)?;
    let mut inside = !slots.is_empty() && outputs.len() == output_kinds.len();
    inside &= outputs.iter().all(|&(_, id)| id < slots.len());
    inside &= result_layout.matches_subtrees(&result_layout, &mut |&id, _| id < slots.len());
    inside &= array_reads.iter().all(|&at| at < steps.len());
    inside &= growing.iter().all(|&(at, _)| at < steps.len());
    inside &=
        (made.iter().flatten()).all(|&(start, (_, end))| start < steps.len() && end <= steps.len());
    if !inside {
        return Err(Damaged);
    }
    let plan = Plan {
        inputs,
        extent_signature,
        slots,
        steps,
        outputs,
        output_kinds,
        result_layout,
        structured,
        signature,
        array_reads: array_reads.into_iter().collect(),
        growing: (growing.into_iter())
            .map(|(at, mark)| (at, mark as u64))
            .collect(),
        has_secret_data: false,
        ordering: None,
        continuations: Default::default(),
        data: Default::default(),
        folds: Folds::plan(&[], &[], FoldBudget::default()),
        ranges: vec![],
        strict_optimization: false,
        measured: None,
        closures: Default::default(),
        regions: vec![],
        durable_names: Default::default(),
        durable_output: None,
        lints: vec![],
        recursive: vec![],
        #[cfg(debug_assertions)]
        equal_lengths: Default::default(),
    };
    Ok(Unfinished {
        plan,
        ordered,
        made,
    })
}

/// The functions that a plan can call, in the order of their first call.
fn functions(plan: &Plan) -> Vec<Arc<Function>> {
    fn collect(plan: &Plan, found: &mut Vec<Arc<Function>>) {
        for step in &plan.steps {
            if let ScalarOp::Recurse(callee, _) = &step.op {
                let function = callee.function();
                if !found.iter().any(|it| Arc::ptr_eq(it, &function)) {
                    found.push(function);
                }
            }
        }
    }
    let mut found = vec![];
    collect(plan, &mut found);
    let mut done = 0;
    while let Some(function) = found.get(done).cloned() {
        collect(function.plan(), &mut found);
        done += 1;
    }
    found
}

/// The bytes of a plan, or why there is no second run of its program.
pub(crate) fn write(plan: &Plan, linked: &Linked) -> Result<Vec<u8>, Refused> {
    let functions = functions(plan);
    let mut to = Writer {
        out: vec![],
        slot: 0,
        texts: Default::default(),
        names: Default::default(),
        kinds: Default::default(),
        constructors: Default::default(),
        places: Default::default(),
        calls: Default::default(),
        functions: &functions,
        source: linked,
        refused: None,
    };
    write_plan(plan, &mut to);
    for function in &functions {
        // A part of the caller's source has none of its own.
        to.source = function.linked().unwrap_or(linked);
        write_plan(function.plan(), &mut to);
        function.optimized().write(&mut to);
    }
    let plans = std::mem::take(&mut to.out);
    let shells = to.apart(|to| {
        to.number(functions.len());
        for function in &functions {
            function.name.write(to);
            function.result.write(to);
            [function.recursive, function.offsets].write(to);
        }
    });
    if let Some(refused) = to.refused {
        return Err(refused);
    }
    let mut body = Vec::new();
    for table in [
        &to.texts,
        &to.names,
        &to.kinds,
        &to.constructors,
        &to.places,
        &to.calls,
    ] {
        varint(&mut body, table.known.len() as u64);
        body.extend(&table.bytes);
    }
    body.extend(shells);
    body.extend(plans);
    Ok([head(), checksum(&body).into(), body].concat())
}

/// The plan of [`write`].
pub(crate) fn read(bytes: &[u8]) -> Read<Plan> {
    let body = bytes.strip_prefix(&head()[..]).ok_or(Damaged)?;
    let (sum, body) = body.split_at_checked(CHECKSUM).ok_or(Damaged)?;
    if sum != checksum(body) {
        return Err(Damaged);
    }
    read_body(body).map(Body::finish)
}

/// Everything that is stored, with its lengths and indexes checked.
struct Body {
    main: Unfinished,
    /// Each with whether it is optimized.
    functions: Vec<(Arc<Function>, Unfinished, bool)>,
}

impl Body {
    fn finish(self) -> Plan {
        let mut plan = self.main.finish();
        for (function, inside, optimized) in self.functions {
            function.restore(inside.finish(), optimized);
            plan.recursive.push(function);
        }
        plan
    }
}

fn read_body(body: &[u8]) -> Read<Body> {
    let mut from = Reader {
        rest: body,
        slot: 0,
        slots: 0,
        texts: vec![],
        names: vec![],
        kinds: vec![],
        constructors: vec![],
        places: vec![],
        calls: vec![],
        functions: vec![],
    };
    let from = &mut from;
    // Each entry can name the ones before it, so they are added one by one.
    macro_rules! table {
        ($($table:ident: $read:expr;)+) => {$(
            for _ in 0..from.count()? {
                let entry = $read(from)?;
                from.$table.push(entry);
            }
        )+};
    }
    table! {
        texts: |from: &mut Reader<'_>| {
            let length = from.number()?;
            let text = str::from_utf8(from.take(length)?).map_err(|_| Damaged)?;
            Ok(text.to_owned())
        };
        names: nominal;
        kinds: kind;
        constructors: constructor;
        places: place;
        calls: |from: &mut Reader<'_>| Ok((from.number()?, Stored::read(from)?));
    }
    for _ in 0..from.count()? {
        let (name, result): (String, String) = Stored::read(from)?;
        let [recursive, offsets] = Stored::read(from)?;
        from.functions
            .push(Arc::new(Function::stored(name, result, recursive, offsets)));
    }
    let main = read_plan(from)?;
    let mut functions = vec![];
    for at in 0..from.functions.len() {
        let inside = read_plan(from)?;
        functions.push((from.functions[at].clone(), inside, bool::read(from)?));
    }
    if from.rest.is_empty() {
        Ok(Body { main, functions })
    } else {
        Err(Damaged)
    }
}

#[cfg(test)]
#[path = "stored_tests.rs"]
mod tests;
