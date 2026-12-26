// structured conflict at src/composite/scalars/runtime.rs
// base blob: 9c9382974977bfbb7f08e22071a57139dcf7a5fe
// side epoch blob: e781ae0dc6691648bbd86f5af48c65218b37c155
// side large-ints blob: c49d79babbf8d9831ed8bbc52587a6aa3dc7d6a1

// structured conflict at src/composite/scalars/runtime.rs
// base blob: db9a364335a8455bef27bcbf65911ded1782f149
// side epoch blob: 9c9382974977bfbb7f08e22071a57139dcf7a5fe
// side exact-float blob: 46643535b8192636ce88b4cae1aa39e8c0720965

//! Scalar operations shared by the evaluator and standalone Rust kernels.
use super::IoDiagnostic;
use super::items::Items;
use super::random::KeyValue;
use super::streams::Stream;
use super::table_storage::{Key, Table};
use super::texts::Text;
use super::time_values::{Duration, Instant, Timestamp};
#[allow(unused_imports)]
use crate::integer::prelude::*;
use crate::integer::{self, Integer};
use crate::crypto::{EntropyError, SecretBytes, SigningKey};
use crate::random::RandomError;
use crate::shared::Arc;
use std::{cmp::Ordering, ffi::OsStr, fmt};

/// Expected operation errors. No OS diagnostics or target data escape here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IoError {
    Denied,
    NotFound,
    Unavailable,
    InvalidLimit,
    LimitExceeded,
    InvalidUtf8(usize),
    NoProgress,
    Interrupted,
    CommitDurabilityUnknown,
    BrokenPipe,
    InvalidText,
    InvalidName,
    RootedChild,
    DiskFull,
    Closed,
    Protocol,
    TimedOut,
}

impl IoError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::NotFound => "not_found",
            Self::Unavailable => "unavailable",
            Self::InvalidLimit => "invalid_limit",
            Self::LimitExceeded => "limit_exceeded",
            Self::InvalidUtf8(_) => "invalid_utf8",
            Self::NoProgress => "no_progress",
            Self::Interrupted => "interrupted",
            Self::CommitDurabilityUnknown => "commit_durability_unknown",
            Self::BrokenPipe => "broken_pipe",
            Self::InvalidText => "invalid_text",
            Self::InvalidName => "invalid_name",
            Self::RootedChild => "rooted_child",
            Self::DiskFull => "disk_full",
            Self::Closed => "closed",
            Self::Protocol => "protocol",
            Self::TimedOut => "timed_out",
        }
    }
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8(offset) => write!(f, "InvalidUtf8(byteOffset: {offset})"),
            _ => write!(f, "{self:?}"),
        }
    }
}

/// Preserve operation provenance without making it observable by equality or
/// serialization of the Tessera error value.
#[derive(Clone, Debug)]
pub(crate) struct IoFailure {
    pub error: IoError,
    pub diagnostic: Option<Arc<IoDiagnostic>>,
    // Scoped failures already report their full diagnostic at a bare entry.
    // Other provider failures keep the entry's existing presentation.
    pub report_at_entry: bool,
}

impl PartialEq for IoFailure {
    fn eq(&self, other: &Self) -> bool {
        self.error == other.error
    }
}

/// The module path identifies the resolved package instance, including the
/// locked checkout for Git packages; the snapshot distinguishes overlays.
///
/// Every variant value carries its identity, so copying one must stay cheap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Nominal(Arc<NominalInfo>);

impl PartialOrd for Nominal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Nominal {
    fn cmp(&self, other: &Self) -> Ordering {
        // Finding a type in a map mostly meets the same allocation, and
        // comparing its path would be slow.
        if Arc::ptr_eq(&self.0, &other.0) {
            return Ordering::Equal;
        }
        self.0.cmp(&other.0)
    }
}

impl std::ops::Deref for Nominal {
    type Target = NominalInfo;

    fn deref(&self) -> &NominalInfo {
        &self.0
    }
}

impl Nominal {
    pub(crate) fn mark_secret(&mut self) {
        Arc::make_mut(&mut self.0).secret = true;
    }

    pub(crate) fn mark_not_key(&mut self) {
        Arc::make_mut(&mut self.0).key = false;
    }
}

// The name is enough: a table holds keys of one type.
impl std::hash::Hash for Nominal {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl From<NominalInfo> for Nominal {
    fn from(info: NominalInfo) -> Self {
        Self(info.into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NominalInfo {
    pub module: std::path::PathBuf,
    pub name: String,
    pub snapshot: [u8; 32],
    pub opaque: bool,
    pub secret: bool,
    /// Every payload can be a table key if the type arguments can.
    pub key: bool,
    pub arity: usize,
}

impl fmt::Display for Nominal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.module.display())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Brand {
    pub scope: usize,
    pub file: Option<std::path::PathBuf>,
    pub line: usize,
}

impl fmt::Display for Brand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}:", file.display())?;
        }
        write!(f, "{} (scope {})", self.line, self.scope)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrandRole {
    Rows,
    Mask,
    Parameters,
    State,
    Tenant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Int(Option<(i64, i64)>),
    /// Checked 64-bit numbers. Values are `Scalar::Int`, so only the type
    /// check keeps them apart from Int.
    I64,
    /// A whole number from 0 to 255. Arithmetic stays in the type.
    U8,
    Real,
    F32,
    Bool,
    Unit,
    Rune,
    String,
    Bytes,
    Seq(Arc<Kind>),
    Map(Arc<Kind>, Arc<Kind>),
    Set(Arc<Kind>),
    Dense(Arc<Kind>, Arc<[Option<usize>]>),
    Tuple(Arc<[Kind]>),
    Record(Arc<[(String, Kind)]>),
    Bottom,
    Option(Arc<Kind>),
    Result(Arc<Kind>, Arc<Kind>),
    Stream(Arc<Kind>, Arc<Kind>),
    Utf8Error,
    IoError,
    ErrorSet(Arc<[Nominal]>),
    Nominal(Nominal),
    Applied(Nominal, Arc<[Kind]>),
    Branded(BrandRole, Brand, Arc<Kind>),
    RandomKey,
    RandomSeedError,
    EntropyError,
    SigningKey,
    Secret(Arc<Kind>),
    Duration,
    Instant,
    Timestamp,
    Task(Arc<Kind>),
    Sender(Arc<Kind>),
    Receiver(Arc<Kind>),
    OwnedFile,
    /// What a loop's step returns: the type in `Continue`, and that in `Stop`.
    Transition(Arc<Kind>, Arc<Kind>),
    NativeString,
    Path,
    NetHandle,
}

impl Kind {
    pub(super) const INT: Self = Self::Int(None);

    /// Whether this is an Int. A place that also takes an I64 asks for `whole`.
    pub(super) fn integer(&self) -> bool {
        matches!(self, Self::Int(_))
    }

    /// Whether this is an Int or a sized integer.
    pub(super) fn whole(&self) -> bool {
        self.integer() || self.sized()
    }

    /// Whether this is an integer type of a fixed size, not an Int.
    pub(super) fn sized(&self) -> bool {
        matches!(self, Self::I64 | Self::U8)
    }

    /// The bounds of a whole number that its type gives.
    pub(super) fn interval(&self) -> Option<(i64, i64)> {
        match self {
            Self::Int(bounds) => *bounds,
            Self::U8 => Some(U8_RANGE),
            _ => None,
        }
    }

    /// Whether values are whole numbers with no bounds of their own.
    pub(super) fn unbounded(&self) -> bool {
        matches!(self, Self::Int(None) | Self::I64)
    }

    pub(super) fn numeric(&self) -> bool {
        self.whole() || matches!(self, Self::Real | Self::F32)
    }

    /// Whether a value of this kind can hold an array whose shape
    /// check_value must compare. Other kinds need no visit.
    pub(super) fn has_shape(&self) -> bool {
        match self {
            Self::Dense(..) => true,
            Self::Seq(kind) | Self::Map(_, kind) | Self::Option(kind) => kind.has_shape(),
            Self::Result(ok, error) | Self::Transition(ok, error) => ok.has_shape() || error.has_shape(),
            Self::Tuple(kinds) => kinds.iter().any(Self::has_shape),
            Self::Record(fields) => fields.iter().any(|(_, kind)| kind.has_shape()),
            _ => false,
        }
    }

    /// The type of a successful value, or this type if it cannot fail.
    pub(super) fn ok_or_self(&self) -> &Self {
        match self {
            Self::Result(ok, _) => ok,
            kind => kind,
        }
    }

    pub(super) fn needs_interpreter(&self) -> bool {
        matches!(
            self,
            Self::Rune
                | Self::String
                | Self::Bytes
                | Self::Seq(_)
                | Self::Map(..)
                | Self::Set(_)
                | Self::Dense(..)
                | Self::Tuple(_)
                | Self::Record(_)
                | Self::Bottom
                | Self::Option(_)
                | Self::Result(..)
                | Self::Stream(..)
                | Self::Utf8Error
                | Self::IoError
                | Self::ErrorSet(_)
                | Self::Nominal(_)
                | Self::Applied(..)
                | Self::Branded(..)
                | Self::RandomKey
                | Self::RandomSeedError
                | Self::EntropyError
                | Self::SigningKey
                | Self::Secret(_)
                | Self::Duration
                | Self::Instant
                | Self::Timestamp
                | Self::Task(_)
                | Self::Sender(_)
                | Self::Receiver(_)
                | Self::OwnedFile
                | Self::Transition(..)
                | Self::NativeString
                | Self::Path
                | Self::NetHandle
        )
    }

    pub(super) fn native_value(&self, ordered: bool, random: bool) -> bool {
        let supported = |kind: &Kind| kind.native_value(ordered, random);
        match self {
            Self::Tuple(items) => items.iter().all(supported),
            Self::Record(fields) => fields.iter().all(|(_, kind)| supported(kind)),
            Self::Dense(el, _)
            | Self::Seq(el)
            | Self::Set(el)
            | Self::Option(el) => supported(el),
            Self::Map(a, b) | Self::Result(a, b) | Self::Transition(a, b) => supported(a) && supported(b),
            Self::Stream(item, error) => {
                ordered && matches!((&**item, &**error), (Self::Bytes, Self::IoError))
            }
            Self::Applied(_, args) => args.iter().all(supported),
            Self::Branded(BrandRole::Rows | BrandRole::Mask, _, payload) => supported(payload),
            Self::Task(item) | Self::Sender(item) | Self::Receiver(item) => {
                ordered && supported(item)
            }
            Self::Duration | Self::Instant | Self::Timestamp | Self::NetHandle => ordered,
            Self::IoError | Self::Path | Self::NativeString => ordered,
            Self::RandomKey => random,
            Self::Nominal(_)
            | Self::ErrorSet(_)
            | Self::String
            | Self::Rune
            | Self::Bytes
            | Self::Bottom
            | Self::Utf8Error => true,
            _ => !self.needs_interpreter(),
        }
    }

    /// Whether text can show a value of this kind. Handles, clocks and native
    /// text have no useful spelling. Secrets are refused separately.
    pub(super) fn formats(&self) -> bool {
        match self {
            Self::Int(_)
            | Self::I64
            | Self::U8
            | Self::Real
            | Self::F32
            | Self::Bool
            | Self::Unit
            | Self::Rune
            | Self::String
            | Self::Bytes
            | Self::Bottom
            | Self::Utf8Error
            | Self::IoError
            | Self::RandomSeedError
            | Self::EntropyError
            | Self::ErrorSet(_)
            | Self::Nominal(_)
            | Self::Duration
            | Self::Timestamp => true,
            Self::Seq(item) | Self::Set(item) | Self::Dense(item, _) | Self::Option(item) => {
                item.formats()
            }
            Self::Map(a, b) | Self::Result(a, b) => a.formats() && b.formats(),
            Self::Tuple(items) | Self::Applied(_, items) => items.iter().all(Self::formats),
            Self::Record(fields) => fields.iter().all(|(_, kind)| kind.formats()),
            Self::Stream(..)
            | Self::Branded(..)
            | Self::RandomKey
            | Self::SigningKey
            | Self::Secret(_)
            | Self::Instant
            | Self::Task(_)
            | Self::Sender(_)
            | Self::Receiver(_)
            | Self::OwnedFile
            | Self::Transition(..)
            | Self::NativeString
            | Self::Path
            | Self::NetHandle => false,
        }
    }

    pub(super) fn is_secret(&self) -> bool {
        match self {
            Self::Secret(_) | Self::SigningKey => true,
            Self::Nominal(id) => id.secret,
            Self::Applied(id, args) => id.secret || args.iter().any(Self::is_secret),
            Self::Branded(_, _, payload) => payload.is_secret(),
            Self::Seq(element)
            | Self::Set(element)
            | Self::Dense(element, _)
            | Self::Option(element)
            | Self::Task(element)
            | Self::Sender(element)
            | Self::Receiver(element) => element.is_secret(),
            Self::Map(key, value)
            | Self::Result(key, value)
            | Self::Transition(key, value)
            | Self::Stream(key, value) => {
                key.is_secret() || value.is_secret()
            }
            Self::Tuple(items) => items.iter().any(Self::is_secret),
            Self::Record(fields) => fields.iter().any(|(_, kind)| kind.is_secret()),
            _ => false,
        }
    }

    fn type_argument(&self) -> String {
        match self {
            Self::Seq(_)
            | Self::Map(..)
            | Self::Set(_)
            | Self::Dense(..)
            | Self::Secret(_)
            | Self::Transition(..)
            | Self::Option(_)
            | Self::Result(..)
            | Self::Stream(..) => {
                format!("({self})")
            }
            _ => self.to_string(),
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            &Self::INT => f.write_str("Int"),
            Self::Int(Some((lo, hi))) => write!(f, "Int[{lo}..{hi}]"),
            Self::I64 => f.write_str("I64"),
            Self::U8 => f.write_str("U8"),
            Self::Real => f.write_str("F64"),
            Self::F32 => f.write_str("F32"),
            Self::Bool => f.write_str("Bool"),
            Self::Unit => f.write_str("Unit"),
            Self::Rune => f.write_str("Rune"),
            Self::String => f.write_str("String"),
            Self::Bytes => f.write_str("Bytes"),
            Self::Seq(el) => write!(f, "Seq {}", el.type_argument()),
            Self::Map(key, value) => {
                write!(f, "Map {} {}", key.type_argument(), value.type_argument())
            }
            Self::Set(key) => write!(f, "Set {}", key.type_argument()),
            Self::Dense(el, shape) => {
                let extent = |n: &Option<usize>| n.map_or_else(|| "_".into(), |n| n.to_string());
                match shape.as_ref() {
                    [n] => write!(f, "Vec {el} {}", extent(n)),
                    [m, n] => write!(f, "Matrix {el} {} {}", extent(m), extent(n)),
                    dims => write!(
                        f,
                        "Array {el} [{}]",
                        dims.iter().map(extent).collect::<Vec<_>>().join(",")
                    ),
                }
            }
            Self::Bottom => f.write_str("Never"),
            Self::Option(el) => write!(f, "Option {}", el.type_argument()),
            Self::Result(ok, err) => {
                write!(f, "Result {} {}", ok.type_argument(), err.type_argument())
            }
            Self::Stream(item, err) => {
                write!(f, "Stream {} {}", item.type_argument(), err.type_argument())
            }
            Self::Utf8Error => f.write_str("Utf8Error"),
            Self::IoError => f.write_str("IOError"),
            Self::ErrorSet(members) => {
                f.write_str("ErrorSet (")?;
                for (index, member) in members.iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    member.fmt(f)?;
                }
                f.write_str(")")
            }
            Self::Nominal(id) => id.fmt(f),
            Self::Applied(id, args) => {
                write!(f, "{}[", id.name)?;
                for (index, arg) in args.iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    arg.fmt(f)?;
                }
                write!(f, "]@{}", id.module.display())
            }
            Self::RandomKey => f.write_str("RandomKey"),
            Self::RandomSeedError => f.write_str("RandomSeedError"),
            Self::EntropyError => f.write_str("CryptoEntropyError"),
            Self::SigningKey => f.write_str("Ed25519SigningKey"),
            Self::Secret(inner) => write!(f, "Secret {}", inner.type_argument()),
            Self::Duration => f.write_str("Duration"),
            Self::Instant => f.write_str("Instant"),
            Self::Timestamp => f.write_str("Timestamp"),
            Self::Task(result) => write!(f, "Task {}", result.type_argument()),
            Self::Sender(item) => write!(f, "Sender {}", item.type_argument()),
            Self::Receiver(item) => write!(f, "Receiver {}", item.type_argument()),
            Self::OwnedFile => f.write_str("OwnedFile"),
            Self::Transition(state, stop) => match (&**state, &**stop) {
                (a, b) if a == b || *b == Self::Bottom => {
                    write!(f, "Transition {}", a.type_argument())
                }
                (Self::Bottom, b) => write!(f, "Transition {}", b.type_argument()),
                (a, b) => write!(f, "Transition {} {}", a.type_argument(), b.type_argument()),
            },
            Self::NativeString => f.write_str("NativeString"),
            Self::Path => f.write_str("Path"),
            Self::NetHandle => f.write_str("NetHandle"),
            Self::Branded(role, brand, payload) => write!(f, "{role:?}[{brand}, {payload}]"),
            Self::Tuple(items) => write_tuple(f, items.iter()),
            Self::Record(fields) => write_record(f, fields.iter().map(|(k, v)| (&**k, v))),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Scalar {
    Int(Integer),
    Real(f64),
    F32(f32),
    Bool(bool),
    Unit,
    Rune(char),
    String(Text),
    Bytes(Items<u8>),
    Seq(Items<Scalar>),
    Map(Arc<Table<Scalar>>),
    Set(Arc<Table<()>>),
    Dense {
        shape: Arc<[usize]>,
        cells: Arc<[Scalar]>,
    },
    Option(Option<Arc<Scalar>>),
    Result(Result<Arc<Scalar>, Arc<Scalar>>),
    Stream(Stream),
    Utf8Error(usize),
    IoError(IoFailure),
    RandomKey(KeyValue),
    RandomSeedError(RandomError),
    EntropyError(EntropyError),
    SecretBytes(Opaque<SecretBytes>),
    SigningKey(Opaque<SigningKey>),
    Duration(Duration),
    Instant(Instant),
    Timestamp(Timestamp),
    Task(u64, usize),
    Sender(u64),
    Receiver(u64),
    OwnedFile(u64, u64),
    NativeString(Arc<OsStr>),
    Path(Arc<OsStr>),
    NetHandle((u64, u64)),
    Tuple(Arc<[Scalar]>),
    Record(Arc<[(Arc<str>, Scalar)]>),
    Variant(Nominal, Arc<str>, Arc<[Scalar]>),
    Branded(Opaque<()>, Arc<Scalar>),
    Fragments(Chunks),
    Transition {
        stop: bool,
        state: Arc<Scalar>,
    },
}

/// The chunks of a `std.bytes` builder. How the bytes were divided is not
/// part of the value.
#[derive(Clone, Debug)]
pub(crate) struct Chunks(pub(super) Items<Scalar>);

impl Chunks {
    fn bytes(&self) -> impl Iterator<Item = &u8> {
        self.0.iter().flat_map(|chunk| match chunk {
            Scalar::Bytes(chunk) => chunk.iter(),
            _ => unreachable!("checked byte chunk"),
        })
    }
}

impl PartialEq for Chunks {
    fn eq(&self, other: &Self) -> bool {
        self.bytes().eq(other.bytes())
    }
}

// Runtime bookkeeping uses pointer identity. Tessera has no equality
// operation for either opaque type, and the Rust handles expose none.
#[derive(Debug)]
pub(crate) struct Opaque<T>(Arc<T>);

impl<T> Opaque<T> {
    pub(super) fn new(value: T) -> Self {
        Self(Arc::new(value))
    }

    pub(super) fn get(&self) -> &T {
        &self.0
    }
}

impl<T> Clone for Opaque<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Opaque<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Scalar {
    /// An Int, or a value of a sized integer type.
    #[inline(always)]
    pub(crate) fn int(value: i64) -> Self {
        Self::Int(value.into())
    }

    pub(super) fn length(&self) -> Self {
        let length = match self {
            Self::String(text) => text.chars().count(),
            Self::Bytes(bytes) => bytes.len(),
            Self::Seq(items) => items.len(),
            Self::Dense { shape, .. } => shape[0],
            Self::Map(entries) => entries.len(),
            Self::Set(items) => items.len(),
            _ => unreachable!("checked length operand"),
        };
        Self::int(length as i64)
    }

    pub(super) fn words(&self, whitespace: impl FnMut(char) -> bool) -> Self {
        let Self::String(text) = self else {
            unreachable!("checked words operand")
        };
        Self::Seq(
            text.split(whitespace)
                .filter(|word| !word.is_empty())
                .map(|word| Self::String(word.into()))
                .collect(),
        )
    }

    pub(super) fn field(&self, index: usize) -> &Self {
        match self {
            Self::Tuple(items) | Self::Variant(_, _, items) => &items[index],
            Self::Record(fields) => &fields[index].1,
            Self::Option(Some(item)) | Self::Result(Ok(item) | Err(item)) if index == 0 => item,
            _ => unreachable!("checked product or variant field"),
        }
    }

    pub(crate) fn record(fields: Vec<(String, Self)>) -> Self {
        Self::Record(
            fields
                .into_iter()
                .map(|(name, value)| (name.into(), value))
                .collect(),
        )
    }

    pub(super) fn ok(value: Self) -> Self {
        Self::Result(Ok(value.into()))
    }

    pub(super) fn order(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Int(x), Self::Int(y)) => x.cmp(y),
            (Self::Real(x), Self::Real(y)) => x.partial_cmp(y).expect("finite F64"),
            (Self::F32(x), Self::F32(y)) => x.partial_cmp(y).expect("finite F32"),
            (Self::Rune(x), Self::Rune(y)) => x.cmp(y),
            (Self::String(x), Self::String(y)) => x.cmp(y),
            (Self::Tuple(x), Self::Tuple(y)) => x
                .iter()
                .zip(y.iter())
                .map(|(a, b)| a.order(b))
                .find(|order| !order.is_eq())
                .unwrap_or(Ordering::Equal),
            _ => unreachable!("checked ordering operands"),
        }
    }

    pub(super) fn boolean(&self) -> bool {
        let &Self::Bool(value) = self else {
            unreachable!("checked scalar Bool")
        };
        value
    }
}

impl From<&Key> for Scalar {
    fn from(key: &Key) -> Self {
        match key {
            Key::Int(x) => Self::Int(x.clone()),
            Key::Bool(x) => Self::Bool(*x),
            Key::Rune(x) => Self::Rune(*x),
            Key::String(x) => Self::String(x.clone().into()),
            Key::Bytes(x) => Self::Bytes(x.clone().into()),
            Key::Tuple(items) => Self::Tuple(items.iter().map(Self::from).collect()),
            Key::Seq(items) => Self::Seq(items.iter().map(Self::from).collect()),
            Key::Variant(id, case, items) => Self::Variant(
                id.clone(),
                case.clone(),
                items.iter().map(Self::from).collect(),
            ),
            Key::Record(fields) => Self::Record(
                fields
                    .iter()
                    .map(|(name, key)| (name.clone(), Self::from(key)))
                    .collect(),
            ),
        }
    }
}

impl fmt::Display for Scalar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(x) => x.fmt(f),
            Self::Real(x) => x.fmt(f),
            Self::F32(x) => x.fmt(f),
            Self::Bool(x) => x.fmt(f),
            Self::Unit => f.write_str("()"),
            Self::Rune(x) => write!(f, "{x:?}"),
            Self::String(x) => write!(f, "{x:?}"),
            Self::Bytes(x) => write!(f, "{x:?}"),
            Self::Seq(xs) => match xs.as_range() {
                Some((start, len)) => write_range(f, start, len),
                None => write_list(f, xs.iter(), |f, v| v.fmt(f)),
            },
            Self::Map(entries) => {
                f.write_str("Map ")?;
                write_list(f, entries.iter(), |f, (key, value)| {
                    write!(f, "({}, ", Self::from(key))?;
                    value.fmt(f)?;
                    f.write_str(")")
                })
            }
            Self::Set(items) => {
                f.write_str("Set ")?;
                write_list(f, items.iter(), |f, (key, ())| Self::from(key).fmt(f))
            }
            Self::Dense { shape, cells } => write_dense(f, shape, &mut cells.iter()),
            Self::Option(None) => f.write_str("None"),
            Self::Option(Some(value)) => write_case(f, "Some", value),
            Self::Result(Ok(value)) => write_case(f, "Ok", value),
            Self::Result(Err(error)) => write_case(f, "Err", error),
            Self::Stream(_) => f.write_str("<stream>"),
            Self::Utf8Error(offset) => write!(f, "Utf8Error(byteOffset: {offset})"),
            Self::IoError(failure) => failure.error.fmt(f),
            Self::RandomKey(key) => key.fmt(f),
            Self::RandomSeedError(error) => write!(f, "{error:?}"),
            Self::EntropyError(error) => write!(f, "{error:?}"),
            Self::SecretBytes(_) | Self::SigningKey(_) => f.write_str("<opaque Secret>"),
            Self::Duration(duration) => write!(f, "Duration({}ns)", duration.as_nanos()),
            Self::Instant(_) => f.write_str("Instant"),
            Self::Timestamp(timestamp) => write!(f, "Timestamp({}ns)", timestamp.unix_nanos()),
            Self::Task(..) => f.write_str("<task>"),
            Self::Sender(_) => f.write_str("<sender>"),
            Self::Receiver(_) => f.write_str("<receiver>"),
            Self::OwnedFile(..) => f.write_str("<owned file>"),
            Self::NativeString(_) => f.write_str("<native string>"),
            Self::Path(_) => f.write_str("<path>"),
            Self::NetHandle(_) => f.write_str("<network handle>"),
            Self::Branded(..) => f.write_str("<scoped origin value>"),
            Self::Tuple(items) => write_tuple(f, items.iter()),
            Self::Record(fields) => write_record(f, fields.iter().map(|(k, v)| (&**k, v))),
            Self::Transition { stop, state } => {
                write_case(f, if *stop { "Stop" } else { "Continue" }, state)
            }
            Self::Variant(id, _, _) if id.opaque => {
                write!(f, "<opaque {}>", id.name)
            }
            Self::Fragments(_) => f.write_str("<append buffer>"),
            Self::Variant(_, case, items) => {
                f.write_str(case)?;
                f.write_str("(")?;
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        f.write_str(", ")?;
                    }
                    item.fmt(f)?;
                }
                f.write_str(")")
            }
        }
    }
}

fn write_tuple<'a, T: fmt::Display + 'a>(
    f: &mut fmt::Formatter<'_>,
    items: impl ExactSizeIterator<Item = &'a T>,
) -> fmt::Result {
    let singleton = items.len() == 1;
    f.write_str("(")?;
    for (i, item) in items.enumerate() {
        if i != 0 {
            f.write_str(", ")?;
        }
        item.fmt(f)?;
    }
    if singleton {
        f.write_str(",")?;
    }
    f.write_str(")")
}

fn write_record<'a, T: fmt::Display + 'a>(
    f: &mut fmt::Formatter<'_>,
    fields: impl Iterator<Item = (&'a str, &'a T)>,
) -> fmt::Result {
    f.write_str("⟨")?;
    for (i, (name, value)) in fields.enumerate() {
        if i != 0 {
            f.write_str(" ∥ ")?;
        }
        write!(f, "{name}: ")?;
        value.fmt(f)?;
    }
    f.write_str("⟩")
}

fn write_case(f: &mut fmt::Formatter<'_>, case: &str, value: &Scalar) -> fmt::Result {
    write!(f, "{case}(")?;
    fmt::Display::fmt(value, f)?;
    f.write_str(")")
}

/// `{:#}` leaves out the middle of a long range.
fn write_range(f: &mut fmt::Formatter<'_>, start: i64, len: usize) -> fmt::Result {
    if f.alternate() && len > super::items::SHOWN {
        let last = start + (len - 1) as i64;
        return write!(f, "[{start}, {}, …, {last}] ({len} numbers)", start + 1);
    }
    write_list(f, 0..len, |f, index| {
        fmt::Display::fmt(&(start + index as i64), f)
    })
}

fn write_list<T>(
    f: &mut fmt::Formatter<'_>,
    items: impl IntoIterator<Item = T>,
    mut write_item: impl FnMut(&mut fmt::Formatter<'_>, T) -> fmt::Result,
) -> fmt::Result {
    f.write_str("[")?;
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        write_item(f, item)?;
    }
    f.write_str("]")
}

fn write_dense<'a>(
    f: &mut fmt::Formatter<'_>,
    shape: &[usize],
    cells: &mut impl Iterator<Item = &'a Scalar>,
) -> fmt::Result {
    if let Some((&n, tail)) = shape.split_first() {
        write_list(f, 0..n, |f, _| write_dense(f, tail, cells))
    } else {
        fmt::Display::fmt(cells.next().expect("dense shape matches storage"), f)
    }
}

fn finite_real(x: f64) -> Result<Scalar, String> {
    if x.is_finite() {
        Ok(Scalar::Real(x))
    } else {
        Err("non-finite F64 value".into())
    }
}

fn finite_f32(x: f32) -> Result<Scalar, String> {
    if x.is_finite() {
        Ok(Scalar::F32(x))
    } else {
        Err("non-finite F32 value".into())
    }
}

pub(super) fn input(kind: Kind, word: &str) -> Result<Scalar, String> {
    let expected = || format!("expected {kind}, got '{word}'");
    match kind {
        Kind::Int(range) => {
            let value = word.parse::<i64>().map_err(|_| expected())?;
            if let Some((lo, hi)) = range
                && !(lo..=hi).contains(&value)
            {
                return Err(expected());
            }
            Ok(Scalar::int(value))
        }
        Kind::I64 => word.parse().map(Scalar::int).map_err(|_| expected()),
        Kind::U8 => word.parse::<u8>().map(|x| Scalar::int(x.into())).map_err(|_| expected()),
        Kind::Real => finite_real(word.parse().map_err(|_| expected())?),
        Kind::F32 => finite_f32(word.parse().map_err(|_| expected())?),
        Kind::Bool => word
            .parse::<bool>()
            .map(Scalar::Bool)
            .map_err(|_| expected()),
        Kind::Unit if word == "()" => Ok(Scalar::Unit),
        _ => Err(expected()),
    }
}

/// Unicode scalar numbers, which also exclude the surrogates between them.
pub(super) const SCALARS: (i64, i64) = (0, 0x10FFFF);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Unary {
    Neg,
    Not,
    Assert,
    Require,
    /// Ends a benchmark's measured expression.
    Measure,
    ToInt,
    ToI64,
    ToU8,
    /// The scalar with a number. `std.text` checks for surrogates first.
    ToRune,
    ToRange(i64, i64),
    ToReal,
    ToF32,
    Sqrt,
}

impl Unary {
    pub(super) fn apply(self, value: Scalar) -> Result<Scalar, String> {
        use Scalar::*;
        match (self, value) {
            (Self::Neg, Int(x)) => integer::negated(&x).map(Int).ok_or_else(overflow),
            (Self::Neg, Real(x)) => Ok(Real(-x)),
            (Self::Neg, F32(x)) => Ok(F32(-x)),
            (Self::Not, Bool(x)) => Ok(Bool(!x)),
            (Self::Assert, Bool(true)) => Ok(Unit),
            (Self::Assert, Bool(false)) => Err("assertion was false".into()),
            (Self::Require, Bool(true)) => Ok(Unit),
            (Self::Require, Bool(false)) => Err("requirement was false".into()),
            (Self::Measure, _) => Ok(Unit),
            (Self::ToInt, Int(x)) => Ok(Int(x)),
            (Self::ToI64, Int(x)) => match x.word_or_error() {
                Ok(x) => Ok(Scalar::int(x)),
                Err(_) => Err(OUTSIDE_I64.into()),
            },
            (Self::ToInt | Self::ToI64, Real(x)) => float_to_int(x).map(Scalar::int),
            (Self::ToInt | Self::ToI64, F32(x)) => float_to_int(f64::from(x)).map(Scalar::int),
            (Self::ToRune, Int(x)) => (x.word_or_error().ok())
                .and_then(|x| u32::try_from(x).ok())
                .and_then(char::from_u32)
                .map(Rune)
                .ok_or_else(|| range_message(SCALARS)),
            (Self::ToU8, value) => match Self::ToInt.apply(value)? {
                Int(x) if x.word_or_error().is_ok_and(|x| x == x & 255) => Ok(Int(x)),
                _ => Err(OUTSIDE_U8.into()),
            },
            (Self::ToRange(lo, hi), value) => {
                let Int(x) = Self::ToInt.apply(value)? else {
                    unreachable!()
                };
                if x.word_or_error().is_ok_and(|x| (lo..=hi).contains(&x)) {
                    Ok(Int(x))
                } else {
                    Err(range_message((lo, hi)))
                }
            }
            (Self::ToReal, Int(x)) => Ok(Real(x.word_or_error()? as f64)),
            (Self::ToReal, Real(x)) => Ok(Real(x)),
            (Self::ToReal, F32(x)) => Ok(Real(f64::from(x))),
            (Self::ToF32, Int(x)) => Ok(F32(x.word_or_error()? as f32)),
            (Self::ToF32, Real(x)) => finite_f32(x as f32),
            (Self::ToF32, F32(x)) => Ok(F32(x)),
            (Self::Sqrt, Real(x)) if x >= 0.0 => Ok(Real(x.sqrt())),
            (Self::Sqrt, F32(x)) if x >= 0.0 => Ok(F32(x.sqrt())),
            (Self::Sqrt, _) => Err(NEGATIVE_ROOT.into()),
            _ => unreachable!("checked scalar operand"),
        }
    }
}

pub(super) fn range_message((lo, hi): (i64, i64)) -> String {
    format!("value outside Int range {lo}..{hi}")
}

pub(super) const U8_RANGE: (i64, i64) = (0, 255);
pub(super) const OUTSIDE_U8: &str = "value outside U8 range 0..255";
const OUTSIDE_I64: &str =
    "value outside I64 range -9223372036854775808..9223372036854775807";

pub(super) const NOT_INTEGRAL: &str = "expected an integral value in Int range";
pub(super) const NEGATIVE_ROOT: &str = "sqrt of a negative number";

fn float_to_int(x: f64) -> Result<i64, String> {
    // i64::MAX rounds up to 2^63 as f64. Use an exclusive upper bound.
    let bound = -(i64::MIN as f64);
    if !(-bound..bound).contains(&x) || x.trunc() != x {
        return Err(NOT_INTEGRAL.into());
    }
    Ok(x as i64)
}

fn overflow() -> String {
    "integer overflow".into()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Quotient,
    QuotientResult,
    Equal,
    Unequal,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

pub(super) const DIVISION_BY_ZERO: &str = "DivisionByZero";
pub(super) const OVERFLOW: &str = "Overflow";

impl Binary {
    #[inline(always)]
    pub(super) fn checked_int(self, left: i64, right: i64) -> Result<i64, String> {
        match self {
            Self::Add => left.checked_add(right),
            Self::Sub => left.checked_sub(right),
            Self::Mul => left.checked_mul(right),
            Self::Quotient if right == 0 => return Err("division by zero".into()),
            Self::Quotient => left.checked_div(right),
            _ => unreachable!("integer result"),
        }
        .ok_or_else(overflow)
    }

    /// What arithmetic on two U8 values reports if the result is not one.
    pub(super) fn u8_overflow(self) -> &'static str {
        match self {
            Self::Sub => "U8 overflow: the result is below 0 (toInt(a) - toInt(b) gives an Int)",
            Self::Mul => "U8 overflow: the result is above 255 (toInt(a) × toInt(b) gives an Int)",
            _ => "U8 overflow: the result is above 255 (toInt(a) + toInt(b) gives an Int)",
        }
    }

    /// Arithmetic on two values of a U8, which stops outside 0..255.
    #[inline(always)]
    pub(super) fn checked_u8(self, left: i64, right: i64) -> Result<i64, String> {
        let value = self.checked_int(left, right)?;
        if value & !255 == 0 { Ok(value) } else { Err(self.u8_overflow().into()) }
    }

    #[inline(always)]
    pub(super) fn test_order(self, order: Ordering) -> bool {
        match self {
            Self::Less => order.is_lt(),
            Self::LessEqual => order.is_le(),
            Self::Greater => order.is_gt(),
            Self::GreaterEqual => order.is_ge(),
            _ => unreachable!("checked comparison operator"),
        }
    }

    pub(super) fn apply(
        self,
        left: Scalar,
        right: Scalar,
        result: Kind,
    ) -> Result<Scalar, String> {
        use Scalar::*;
        match self {
            Self::Equal => return Ok(Bool(left == right)),
            Self::Unequal => return Ok(Bool(left != right)),
            Self::Less | Self::LessEqual | Self::Greater | Self::GreaterEqual => {
                return Ok(Bool(self.test_order(left.order(&right))));
            }
            _ => {}
        }
        let zero = || "division by zero".into();
        match (result, left, right) {
            (Kind::Result(..), Int(x), Int(y)) if matches!(self, Self::QuotientResult) => {
                let (x, y) = (x.word_or_error()?, y.word_or_error()?);
                Ok(match x.checked_div(y) {
                    Some(value) => Scalar::ok(Scalar::int(value)),
                    None if y == 0 => Scalar::Result(Err(String(DIVISION_BY_ZERO.into()).into())),
                    None => Scalar::Result(Err(String(OVERFLOW.into()).into())),
                })
            }
            (Kind::INT, Int(x), Int(y)) => integer::arithmetic(self, &x, &y).map(Int),
            (Kind::I64, Int(x), Int(y)) => {
                let (x, y) = (x.word_or_error()?, y.word_or_error()?);
                self.checked_int(x, y).map(Scalar::int)
            }
            (Kind::U8, Int(x), Int(y)) => {
                let (x, y) = (x.word_or_error()?, y.word_or_error()?);
                self.checked_u8(x, y).map(Scalar::int)
            }
            (Kind::F32, F32(x), F32(y)) => finite_f32(match self {
                Self::Add => x + y,
                Self::Sub => x - y,
                Self::Mul => x * y,
                Self::Div if y == 0.0 => return Err(zero()),
                Self::Div => x / y,
                _ => unreachable!("F32 result"),
            }),
<<<<<<< epoch (current)
            (Kind::Real, Int(x), Int(y)) => match (x.word_or_error()?, y.word_or_error()?) {
                (_, 0) => Err(zero()),
                (x, y) => Ok(Real(crate::ratio::quotient(x, y))),
            },
||||||| base
=======
            (Kind::Real, Int(_), Int(0)) => Err(zero()),
            (Kind::Real, Int(x), Int(y)) => Ok(Real(crate::ratio::quotient(x, y))),
>>>>>>> large-ints (workspace changes)
            (Kind::Real, left, right) => {
<<<<<<< epoch (current)
                // The type check proved that an Int is exact here, except for the
                // length of a range that is too long for a list.
                let real = |v| match v {
||||||| base
                let mut real = |v| match v {
=======
<<<<<<< epoch (current)
                let mut real = |v| match v {
>>>>>>> large-ints (workspace changes)
                    Real(x) => Ok(x),
                    Int(x) => {
                        let x = x.word_or_error()?;
                        if x.unsigned_abs() > 1 << 53 && x as f64 as i128 != i128::from(x) {
                            return Err(format!("no F64 is exactly {x}; write toF64 for the nearest one"));
                        }
                        Ok::<_, std::string::String>(x as f64)
||||||| base
                let mut real = |v| match v {
                    Real(x) => x,
                    Int(x) => {
                        if x.unsigned_abs() > 1_u64 << 53 {
                            warning(x);
                        }
                        x as f64
=======
                // The type check proved that an Int is exact here, except for the
                // length of a range that is too long for a list.
                let real = |v| match v {
                    Real(x) => Ok(x),
                    Int(x) if x.unsigned_abs() > 1 << 53 && x as f64 as i128 != i128::from(x) => {
                        Err(format!("no F64 is exactly {x}; write toF64 for the nearest one"))
>>>>>>> exact-float (workspace changes)
                    }
                    Int(x) => Ok(x as f64),
                    _ => unreachable!("F64 arithmetic operands"),
                };
                let (x, y) = (real(left)?, real(right)?);
                finite_real(match self {
                    Self::Add => x + y,
                    Self::Sub => x - y,
                    Self::Mul => x * y,
                    Self::Div if y == 0.0 => return Err(zero()),
                    Self::Div => x / y,
                    _ => unreachable!("F64 result"),
                })
            }
            _ => unreachable!("checked scalar operands"),
        }
    }
}
