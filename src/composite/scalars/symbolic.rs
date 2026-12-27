use super::{Kind, Nominal, TypeNames, lengths::Place, sized};
use crate::{
    modules::variants::Constructor,
    products::{self, Layout},
    source,
    symbols::{self, Scope, Substitution, Term},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod entry;
pub(super) use entry::{Entry, NamedExtent, heterogeneous_inputs, without_names};

type Bindings = Substitution<Kind, usize, Kind, String>;
type Pattern = Layout<Leaf>;

/// What a call binds for [`Leaf::Whole`]. No symbol can have this name.
const WHOLE: &str = "Int";

#[derive(Clone, Debug, PartialEq)]
enum Leaf {
    Concrete(Kind),
    /// Int, or I64 if a call has one. All of them in a signature agree.
    Whole,
    Type(String),
    Nominal(String),
    Dense(Box<Leaf>, Vec<Axis>),
    Applied(Nominal, Vec<Pattern>),
    Collection(String, Vec<Pattern>),
}

#[derive(Clone, Debug, PartialEq)]
enum Axis {
    Fixed(usize),
    Wildcard,
    Symbol(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Annotation {
    pub text: String,
    pattern: Option<Arc<Pattern>>,
    pub function: Option<Arc<Function>>,
}

/// The type of a parameter that is itself a function.
#[derive(Debug)]
pub(crate) struct Function {
    pub arguments: Vec<Annotation>,
    pub result: Annotation,
    /// The declaration, for errors.
    pub origin: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Helper {
    pub arguments: Vec<Annotation>,
    pub result: Annotation,
    pub origin: String,
    /// Whether an I64 may stand for each Int in the signature.
    pub either: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Boundary {
    pattern: Arc<Pattern>,
    call: usize,
    argument: Option<usize>,
    /// Whether this is part of the type of a function that the call was given,
    /// so its result can still introduce a symbol and does not end the call.
    callback: bool,
    declaration: String,
    declares_int: bool,
    /// See [`Helper::either`].
    either: bool,
}

impl Boundary {
    /// Whether the signature itself has an Int without bounds.
    pub(super) fn declares_int(&self) -> bool {
        self.declares_int
    }
}

/// The calls whose result is not checked yet.
#[derive(Default)]
pub(super) struct Calls {
    open: BTreeMap<usize, Open>,
    /// Whether a name met a length that no type knows. `call_lengths` checks
    /// these on the finished plan.
    pub(super) unknown_lengths: bool,
}

#[derive(Default)]
struct Open {
    bindings: Bindings,
    /// Names that met a length that no type knows.
    unknown: BTreeSet<String>,
    /// Names that stand for Int because of arguments with known bounds only.
    /// A later argument can make them an I64.
    known: BTreeMap<String, (i64, i64)>,
}

/// An axis in the type of a value for which the signature has a name.
pub(super) struct NamedLength {
    pub name: String,
    pub place: Place,
    pub length: Option<usize>,
    /// The type around the array, if it is not a tuple or a record.
    pub inside: Option<String>,
}

#[derive(Default)]
struct Names {
    unknown: BTreeSet<String>,
    known: BTreeMap<String, (i64, i64)>,
    /// The bounds of the value being checked, if it is an Int with known ones.
    bounded: Option<(i64, i64)>,
    found: Vec<NamedLength>,
    path: Vec<usize>,
    inside: Option<String>,
}

pub(super) fn application<'a>(
    text: &'a str,
    names: &'a BTreeMap<String, Nominal>,
) -> Option<(&'a Nominal, impl Iterator<Item = &'a str>)> {
    let (head, args) = text.split_once('[')?;
    let head = names.get(head.trim_end())?;
    let args = args.strip_suffix(']')?;
    if head.arity == 0 || products::split(args, ',').count() != head.arity {
        return None;
    }
    Some((head, products::split(args, ',')))
}

/// Explicit symbolic type heads distinguish helper templates from the
/// existing ranked signatures, which already have their own Nat inference.
pub(crate) fn explicit(text: &str) -> bool {
    source::scan(text).tokens.windows(2).any(|pair| {
        matches!(&text[pair[0].span.clone()], "Type" | "Nominal")
            && pair[1].kind == source::Kind::Name
    })
}

impl Helper {
    pub fn parse(
        args: Vec<String>,
        parameters: &[&str],
        result: String,
        origin: String,
        names: &TypeNames,
    ) -> Result<Self, String> {
        let mut scope = Scope::default();
        let arguments = args
            .into_iter()
            .enumerate()
            .map(|(index, ty)| {
                if products::function_type(&ty).is_some() {
                    let name = parameters.get(index).copied().unwrap_or("_");
                    return Annotation::function(ty, name, &origin, &mut scope, names, 0);
                }
                let role = format!("argument {}", index + 1);
                Annotation::value(ty, &role, true, &mut scope, names)
            })
            .collect::<Result<_, _>>()
            .map_err(|error| format!("{origin}: {error}"))?;
        let result = Annotation::value(result, "result", false, &mut scope, names)
            .map_err(|error| format!("{origin}: {error}"))?;
        Ok(Self {
            arguments,
            result,
            origin,
            either: false,
        })
    }

    /// The check of a value at a call of a helper that takes Int or I64.
    pub fn either_boundary(&self, call: usize, argument: Option<usize>) -> Boundary {
        let ty = argument.map_or(&self.result, |index| &self.arguments[index]);
        let pattern = match ty.text.as_str() {
            "Int" => Leaf::Whole,
            "Seq Int" => Leaf::Collection("Seq".into(), vec![Layout::Leaf(Leaf::Whole)]),
            text => unreachable!("'{text}' in the signature of {}", self.origin),
        };
        Boundary {
            pattern: Arc::new(Layout::Leaf(pattern)),
            call,
            argument,
            callback: false,
            declaration: self.origin.clone(),
            // Its bounds follow from the arguments, not from this value.
            declares_int: argument.is_none(),
            either: true,
        }
    }

    /// Whether no type depends on the call: there are no names for types or
    /// lengths, and no functions.
    pub fn is_concrete(&self) -> bool {
        let mut types = self.arguments.iter().chain([&self.result]);
        types.all(|ty| ty.pattern.is_none() && ty.function.is_none())
    }

    /// The signature as an entry has it.
    pub fn signature(&self) -> String {
        let group = |ty: &Annotation| match products::split(&ty.text, '×').count() {
            0 | 1 => ty.text.clone(),
            _ => format!("({})", ty.text),
        };
        let arguments: Vec<_> = self.arguments.iter().map(group).collect();
        let arguments = match &arguments[..] {
            [] => "()".into(),
            _ => arguments.join(" × "),
        };
        format!("{arguments} → {}", self.result.text)
    }

    /// The name in the source, which the origin quotes.
    pub fn name(&self) -> &str {
        self.origin.split('\'').nth(1).unwrap_or(&self.origin)
    }

    /// Whether this is `offsets` of `std.seq`. Only the toolchain sets `either`,
    /// and no other library function with it has this name.
    pub fn offsets(&self) -> bool {
        self.either && self.name() == "offsets"
    }

    /// The same for the functions that `a..<b` and `a..=b` stand for.
    pub fn range(&self) -> bool {
        self.either && matches!(self.name(), "range" | "rangeThrough")
    }

    /// Whether a name stands for the length of an array inside a Seq, an
    /// Option or another type that is not a tuple or a record.
    pub fn names_inner_lengths(&self) -> bool {
        let mut patterns = self.arguments.iter().chain([&self.result]);
        patterns.any(|ty| ty.pattern.iter().any(|ty| names_length(ty, false)))
    }
}

fn names_length(pattern: &Pattern, inside: bool) -> bool {
    match pattern {
        Layout::Tuple(items) => items.iter().any(|item| names_length(item, inside)),
        Layout::Record(items) => items.iter().any(|(_, item)| names_length(item, inside)),
        Layout::Leaf(Leaf::Dense(_, axes)) => {
            inside && axes.iter().any(|axis| matches!(axis, Axis::Symbol(_)))
        }
        Layout::Leaf(Leaf::Applied(_, args) | Leaf::Collection(_, args)) => {
            args.iter().any(|arg| names_length(arg, true))
        }
        Layout::Leaf(_) => false,
    }
}

impl Annotation {
    fn value(
        text: String,
        role: &str,
        input: bool,
        scope: &mut Scope,
        names: &TypeNames,
    ) -> Result<Self, String> {
        if let Some(kind) = Kind::parse_at(&text, names) {
            kind.check_table_keys()?;
            return Ok(Self {
                text,
                pattern: None,
                function: None,
            });
        }
        let pattern = products::parse_type_with_unit(&text, true)?
            .try_map(&mut |ty| Leaf::parse(ty, scope, role, input, names, 0))?;
        Ok(Self {
            text,
            pattern: Some(Arc::new(pattern)),
            function: None,
        })
    }

    /// A function type. Its symbols are those of the helper's signature.
    fn function(
        text: String,
        name: &str,
        origin: &str,
        scope: &mut Scope,
        names: &TypeNames,
        depth: usize,
    ) -> Result<Self, String> {
        if depth >= 96 {
            return Err("function type nesting is too deep".into());
        }
        let origin = format!("{origin}, '{name}: {text}'");
        let (arguments, result) = products::function_type(&text).expect("a function type");
        let part = |ty: &str, scope: &mut Scope| {
            let role = format!("the type of function '{name}'");
            let mut part = Self::value(ty.into(), &role, true, scope, names).map_err(|error| {
                if explicit(ty) {
                    format!("{error} in {role}")
                } else {
                    format!("unsupported or unknown type '{ty}' in {role}")
                }
            })?;
            if part.pattern.is_none() {
                // Always checked at the call, so that an error names the parameter.
                let kind = Kind::parse_at(ty, names).expect("a concrete type");
                part.pattern = Some(Arc::new(Layout::Leaf(Leaf::Concrete(kind))));
            }
            Ok::<_, String>(part)
        };
        if products::function_type(result).is_some() {
            return Err(format!("function '{name}' cannot return a function yet"));
        }
        let arguments = arguments
            .into_iter()
            .map(|ty| {
                if products::function_type(ty).is_some() {
                    Self::function(ty.into(), name, &origin, scope, names, depth + 1)
                } else {
                    part(ty, scope)
                }
            })
            .collect::<Result<_, _>>()?;
        let result = part(result, scope)?;
        let function = Function {
            arguments,
            result,
            origin,
        };
        Ok(Self {
            text,
            pattern: None,
            function: Some(Arc::new(function)),
        })
    }

    pub fn boundary(
        &self,
        call: usize,
        argument: Option<usize>,
        declaration: &str,
    ) -> Option<Boundary> {
        Some(Boundary {
            pattern: self.pattern.clone()?,
            call,
            argument,
            callback: false,
            declaration: declaration.into(),
            declares_int: sized::names_int(&self.text),
            either: false,
        })
    }
}

impl Boundary {
    pub(super) fn call(&self) -> usize {
        self.call
    }

    fn role(&self) -> String {
        self.argument.map_or_else(
            || "result".into(),
            |index| format!("argument {}", index + 1),
        )
    }

    /// Whether the call takes Int or I64: the name of its function, and which
    /// argument this is.
    pub(super) fn either(&self) -> Option<(&str, Option<usize>)> {
        let name = self.declaration.split('\'').nth(1);
        self.either.then_some((name?, self.argument))
    }

    pub(super) fn error(&self, why: String) -> String {
        if self.either {
            // What a signature without names says.
            return why;
        }
        format!("{} ({}): {why}", self.declaration, self.role())
    }

    /// The number of the call, and everything that is equal in each expansion.
    pub(super) fn facts(&self) -> (usize, [(&'static str, &dyn super::regions::Fact); 4]) {
        let Self {
            pattern,
            call,
            argument,
            callback,
            declaration,
            // The pattern says these too.
            declares_int: _,
            either: _,
        } = self;
        let facts: [(_, &dyn super::regions::Fact); 4] = [
            ("boundary pattern", pattern),
            ("boundary argument", argument),
            ("boundary callback", callback),
            ("boundary declaration", declaration),
        ];
        (*call, facts)
    }

    pub fn of_callback(self) -> Self {
        Self {
            callback: true,
            ..self
        }
    }
}

impl Leaf {
    fn parse(
        ty: &str,
        scope: &mut Scope,
        role: &str,
        input: bool,
        names: &TypeNames,
        depth: usize,
    ) -> Result<Self, String> {
        if depth >= 96 {
            return Err("symbolic type nesting is too deep".into());
        }
        let ty = ty.trim();
        if let Some(kind) = Kind::parse_at(ty, names) {
            kind.check_table_keys()?;
            return Ok(Self::Concrete(kind));
        }
        let unsupported = || format!("unsupported or unknown scalar type '{ty}'");
        let mut parse = |ty| {
            products::parse_type_with_unit(ty, true)?
                .try_map(&mut |ty| Self::parse(ty, scope, role, input, names, depth + 1))
        };
        if let Some((head, args)) = application(ty, names) {
            return Ok(Self::Applied(
                head.clone(),
                args.map(parse).collect::<Result<_, _>>()?,
            ));
        }
        let (head, rest) = ty.split_once(char::is_whitespace).ok_or_else(unsupported)?;
        let rest = rest.trim();
        let args = match head {
            "Seq" | "Set" | "Option" | "Secret" => vec![rest],
            "Transition" => match super::transition_parts(rest) {
                Some((state, stop)) if application(rest, names).is_none() => vec![state, stop],
                _ => vec![rest],
            },
            "Map" | "Result" | "Stream" => {
                let key = products::split_where(rest, char::is_whitespace)
                    .next()
                    .unwrap();
                vec![key, rest[key.len()..].trim_start()]
            }
            _ => vec![],
        };
        if !args.is_empty() {
            return Ok(Self::Collection(
                head.into(),
                args.into_iter().map(&mut parse).collect::<Result<_, _>>()?,
            ));
        }
        if matches!(head, "Type" | "Nominal") {
            if !source::identifier(rest) || rest == "_" {
                return Err(format!("expected a symbol after {head}"));
            }
            let kind = if head == "Type" {
                symbols::Kind::Type
            } else {
                symbols::Kind::Identity
            };
            scope.use_symbol(rest, kind, role.into(), input)?;
            return Ok(if head == "Type" {
                Self::Type(rest.into())
            } else {
                Self::Nominal(rest.into())
            });
        }
        if !matches!(head, "Vec" | "Matrix" | "Array") {
            return Err(unsupported());
        }
        let element = products::split_where(rest, char::is_whitespace)
            .next()
            .unwrap();
        let dims = rest[element.len()..].trim();
        let element = element
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(element);
        let element = Self::parse(element, scope, role, input, names, depth + 1)?;
        if !matches!(
            &element,
            Self::Type(_)
                | Self::Concrete(
                    Kind::Int(_)
                        | Kind::I64
                        | Kind::U8
                        | Kind::Real
                        | Kind::F32
                        | Kind::Bool
                        | Kind::Rune
                )
        ) && !matches!((&element, head), (Self::Concrete(Kind::String), "Vec"))
        {
            return Err("a symbolic dense array requires a dense element Type".into());
        }
        let dims = if head == "Array" {
            dims.strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .ok_or("expected Array ELEMENT [d,...]")?
                .split(',')
                .map(str::trim)
                .collect::<Vec<_>>()
        } else {
            dims.split_whitespace().collect()
        };
        if !matches!(dims.len(), 1..=8)
            || (head == "Vec" && dims.len() != 1)
            || (head == "Matrix" && dims.len() != 2)
        {
            return Err(format!("invalid rank for {head}"));
        }
        let axes = dims
            .into_iter()
            .map(|dim| {
                if dim == "_" {
                    return Ok(Axis::Wildcard);
                }
                if let Ok(n) = source::natural(dim) {
                    return Ok(Axis::Fixed(n));
                }
                if !source::identifier(dim) {
                    return Err(format!("invalid extent '{dim}'"));
                }
                scope.use_symbol(dim, symbols::Kind::Nat, role.into(), input)?;
                Ok(Axis::Symbol(dim.into()))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self::Dense(Box::new(element), axes))
    }

    fn check(
        &self,
        actual: &Kind,
        call: &mut Invocation<'_>,
        origin: &str,
    ) -> Result<Kind, String> {
        match (self, actual) {
            (Self::Concrete(expected), actual)
                if expected == actual || !call.invariant && expected.takes(actual) =>
            {
                Ok(expected.clone())
            }
            (Self::Concrete(expected), actual)
                if call.follows_lengths() && expected.takes_measured(actual) =>
            {
                Ok(expected.clone())
            }
            (Self::Concrete(expected), actual) => Err(format!("expected {expected}, got {actual}")),
            (Self::Whole, actual) => {
                // U8 has no version of its own: it needs toInt or toI64.
                if !actual.whole() || *actual == Kind::U8 {
                    let expected = match call.bindings.get(WHOLE) {
                        Some((Term::Type(bound), _)) => bound.clone(),
                        _ => Kind::INT,
                    };
                    return Err(format!("expected {expected}, got {actual}"));
                }
                let inferred = if actual.integer() {
                    Kind::INT
                } else {
                    Kind::I64
                };
                // If only a later argument is an I64, `Sized::retype` checks the
                // call again with an I64 for each of them.
                match call.bindings.get(WHOLE) {
                    Some((Term::Type(bound), _)) if *bound != inferred => {
                        Err(format!("expected {bound}, got {actual}"))
                    }
                    Some(_) => Ok(inferred),
                    None => {
                        call.bindings
                            .bind(WHOLE, Term::Type(inferred.clone()), origin.into());
                        Ok(inferred)
                    }
                }
            }
            (Self::Type(name), actual) => {
                if actual.has_unresolved_component() && !matches!(actual, Kind::Bottom) {
                    return Err(format!("cannot infer Type '{name}' from {actual}"));
                }
                if *actual == Kind::Bottom && call.bindings.get(name).is_none() && !call.invariant {
                    return Err(format!("cannot infer Type '{name}' from {actual}"));
                }
                let inferred = if actual.integer() && !call.invariant {
                    Kind::INT
                } else {
                    actual.clone()
                };
                call.sized(name, &inferred, origin);
                let Term::Type(expected) = call.resolve(name, Term::Type(inferred), origin)? else {
                    unreachable!("kind checked in the signature")
                };
                Ok(expected)
            }
            (Self::Nominal(name), actual) if actual.nominal().is_some() => {
                let Term::Identity(_) =
                    call.resolve(name, Term::Identity(actual.clone()), origin)?
                else {
                    unreachable!("kind checked in the signature")
                };
                Ok(actual.clone())
            }
            (Self::Nominal(name), actual) => Err(format!(
                "Identity '{name}' requires a nominal variant, got {actual}"
            )),
            (Self::Dense(element, axes), Kind::Dense(actual_element, actual_axes))
                if axes.len() == actual_axes.len() =>
            {
                let element = element.check(actual_element, call, &format!("{origin} element"))?;
                let axes = axes
                    .iter()
                    .zip(actual_axes.iter())
                    .enumerate()
                    .map(|(index, (axis, &actual))| match axis {
                        Axis::Wildcard => Ok(actual),
                        Axis::Fixed(n)
                            if actual == Some(*n) || !call.invariant && actual.is_none() =>
                        {
                            Ok(Some(*n))
                        }
                        Axis::Fixed(n) => Err(format!(
                            "expected extent {n}, got {}",
                            actual.map_or("_".into(), |n| n.to_string())
                        )),
                        Axis::Symbol(name) => {
                            call.length(name, index, actual, &format!("{origin} axis {index}"))
                        }
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Kind::Dense(element.into(), axes.into()))
            }
            // `known_lengths` checks the length on the finished plan.
            (Self::Dense(element, axes), Kind::Seq(item))
                if axes.len() == 1 && call.follows_lengths() && **item != Kind::Bottom =>
            {
                let element = element.check(item, call, &format!("{origin} element"))?;
                let length = match &axes[0] {
                    Axis::Wildcard => None,
                    Axis::Fixed(n) => Some(*n),
                    Axis::Symbol(name) => {
                        call.length(name, 0, None, &format!("{origin} axis 0"))?
                    }
                };
                Ok(Kind::Dense(element.into(), [length].into()))
            }
            (Self::Dense(_, axes), actual) => Err(format!(
                "expected a dense array of rank {}, got {actual}",
                axes.len()
            )),
            (Self::Applied(head, args), Kind::Applied(actual_head, actual_args))
                if head == actual_head =>
            {
                let prior = std::mem::replace(&mut call.invariant, true);
                let outer = call.enter(&head.to_string());
                let check = args
                    .iter()
                    .zip(actual_args.iter())
                    .enumerate()
                    .try_for_each(|(index, (arg, actual))| {
                        call.check(
                            arg,
                            actual,
                            &format!("{origin} type argument {}", index + 1),
                        )?;
                        Ok(())
                    });
                call.invariant = prior;
                call.leave(outer);
                check.map(|()| actual.clone())
            }
            (Self::Applied(head, _), actual) => Err(format!("expected {head}, got {actual}")),
            (Self::Collection(head, args), actual) => {
                let outer = call.enter(head);
                let expected = match (head.as_str(), actual) {
                    ("Seq", Kind::Seq(arg)) => Kind::Seq(call.check(&args[0], arg, origin)?.into()),
                    ("Seq", Kind::Dense(_, shape)) if !call.invariant && !shape.is_empty() => {
                        let row = actual.element().expect("an array has elements");
                        Kind::Seq(call.check(&args[0], &row, origin)?.into())
                    }
                    ("Set", Kind::Set(arg)) => Kind::Set(call.check(&args[0], arg, origin)?.into()),
                    ("Option", Kind::Option(arg)) => {
                        Kind::Option(call.check(&args[0], arg, origin)?.into())
                    }
                    ("Secret", Kind::Secret(arg)) => {
                        call.check(&args[0], arg, origin)?;
                        actual.clone()
                    }
                    ("Transition", Kind::Transition(state, stop)) => {
                        let state = call.check(&args[0], state, origin)?;
                        let stop = call.check(args.last().expect("a type"), stop, origin)?;
                        Kind::Transition(state.into(), stop.into())
                    }
                    ("Map", Kind::Map(a, b))
                    | ("Result", Kind::Result(a, b))
                    | ("Stream", Kind::Stream(a, b)) => {
                        let a = call
                            .check(&args[0], a, &format!("{origin} {head} component 1"))?
                            .into();
                        let b = call
                            .check(&args[1], b, &format!("{origin} {head} component 2"))?
                            .into();
                        match head.as_str() {
                            "Map" => Kind::Map(a, b),
                            "Result" => Kind::Result(a, b),
                            _ => Kind::Stream(a, b),
                        }
                    }
                    _ => return Err(format!("expected {head}, got {actual}")),
                };
                call.leave(outer);
                Ok(expected)
            }
        }
    }
}

fn wanted(pattern: &Pattern, bindings: Option<&Bindings>) -> Kind {
    let leaf = |leaf: &Leaf| Some(leaf.wanted(bindings));
    Kind::from_layout(pattern, leaf).expect("every leaf has a type")
}

impl Leaf {
    fn wanted(&self, bindings: Option<&Bindings>) -> Kind {
        let part = |pattern: &Pattern| wanted(pattern, bindings);
        match self {
            Self::Concrete(kind) => kind.clone(),
            Self::Whole => match bindings.and_then(|bindings| bindings.get(WHOLE)) {
                Some((Term::Type(kind), _)) => kind.clone(),
                _ => Kind::Bottom,
            },
            Self::Type(name) => match bindings.and_then(|bindings| bindings.get(name)) {
                Some((Term::Type(kind), _)) => kind.clone(),
                _ => Kind::Bottom,
            },
            Self::Nominal(_) => Kind::Bottom,
            Self::Dense(cell, axes) => {
                Kind::Dense(cell.wanted(bindings).into(), vec![None; axes.len()].into())
            }
            Self::Applied(head, args) => {
                Kind::Applied(head.clone(), args.iter().map(part).collect())
            }
            Self::Collection(head, args) => {
                let first = part(&args[0]).into();
                let last = || part(args.last().expect("a type")).into();
                match head.as_str() {
                    "Seq" => Kind::Seq(first),
                    "Set" => Kind::Set(first),
                    "Option" => Kind::Option(first),
                    "Secret" => Kind::Secret(first),
                    "Transition" => Kind::Transition(first, last()),
                    "Map" => Kind::Map(first, last()),
                    "Result" => Kind::Result(first, last()),
                    _ => Kind::Stream(first, last()),
                }
            }
        }
    }
}

/// Bounds that no sized type but I64 can hold.
pub(super) const ANY: (i64, i64) = (i64::MIN, i64::MAX);

struct Invocation<'a> {
    bindings: &'a mut Bindings,
    input: bool,
    invariant: bool,
    /// Absent where nothing checks the finished plan, as in the payload of a
    /// constructor.
    names: Option<Names>,
}

impl Invocation<'_> {
    /// Go into a type whose values the lengths of a call can not follow.
    fn enter(&mut self, head: &str) -> Option<String> {
        let inside = &mut self.names.as_mut()?.inside;
        let outer = inside.clone();
        inside.get_or_insert_with(|| head.into());
        outer
    }

    fn leave(&mut self, outer: Option<String>) {
        if let Some(names) = &mut self.names {
            names.inside = outer;
        }
    }

    /// Whether the finished plan will show how long this value is.
    fn follows_lengths(&self) -> bool {
        let names = self.names.as_ref();
        !self.invariant && names.is_some_and(|it| it.inside.is_none())
    }

    /// Check a field, whose place in the value is `at`.
    fn field(
        &mut self,
        at: usize,
        pattern: &Pattern,
        actual: &Kind,
        origin: &str,
    ) -> Result<Kind, String> {
        if let Some(names) = &mut self.names {
            names.path.push(at);
        }
        let checked = self.check(pattern, actual, origin);
        if let Some(names) = &mut self.names {
            names.path.pop();
        }
        checked
    }

    fn length(
        &mut self,
        name: &str,
        axis: usize,
        actual: Option<usize>,
        origin: &str,
    ) -> Result<Option<usize>, String> {
        let known = self.input || self.bindings.get(name).is_some();
        if let Some(names) = &mut self.names {
            names.found.push(NamedLength {
                name: name.into(),
                place: (names.path.clone(), axis),
                length: actual,
                inside: names.inside.clone(),
            });
            if !known && names.unknown.contains(name) {
                return Ok(actual);
            }
            if known && actual.is_none() {
                names.unknown.insert(name.into());
                return Ok(None);
            }
        }
        let actual =
            actual.ok_or_else(|| format!("cannot infer Nat '{name}' from an unknown extent"))?;
        let Term::Nat(expected) = self.resolve(name, Term::Nat(actual), origin)? else {
            unreachable!("kind checked in the signature")
        };
        Ok(Some(expected))
    }

    /// Let `f(1, x)` mean what `f(x, 1)` does if `x` has a sized type.
    fn sized(&mut self, name: &str, actual: &Kind, origin: &str) {
        let Some(names) = &mut self.names else {
            return;
        };
        let bound = self.bindings.get(name);
        if actual.integer() {
            if let (Some((low, high)), Some(known)) = (names.bounded, names.known.get_mut(name)) {
                *known = (known.0.min(low), known.1.max(high));
            } else if names.bounded.is_none() {
                names.known.remove(name);
            } else if bound.is_none() {
                names
                    .known
                    .extend(names.bounded.map(|bounds| (name.into(), bounds)));
            }
        } else if actual.sized()
            && let Some((low, high)) = names.known.remove(name)
            && actual
                .interval()
                .is_none_or(|(min, max)| min <= low && high <= max)
        {
            self.bindings
                .replace(name, Term::Type(actual.clone()), origin.into());
        }
    }

    fn resolve(
        &mut self,
        name: &str,
        actual: Term<Kind, usize, Kind>,
        origin: &str,
    ) -> Result<Term<Kind, usize, Kind>, String> {
        if let Some((expected, first)) = self.bindings.get(name) {
            let conflict =
                |kind, expected: &dyn std::fmt::Display, actual: &dyn std::fmt::Display| {
                    format!("{kind} '{name}' from {first} is {expected}, but {origin} has {actual}")
                };
            return match (expected, &actual) {
                (Term::Type(a), Term::Type(b)) if a == b || !self.invariant && a.accepts(b) => {
                    Ok(Term::Type(a.clone()))
                }
                (Term::Nat(a), Term::Nat(b)) if a == b => Ok(Term::Nat(*a)),
                (Term::Identity(a), Term::Identity(b)) if a == b => Ok(Term::Identity(a.clone())),
                (Term::Type(a), Term::Type(b)) => Err(conflict("Type", a, b)),
                (Term::Nat(a), Term::Nat(b)) => Err(conflict("Nat", a, b)),
                (Term::Identity(a), Term::Identity(b)) => Err(conflict("Identity", a, b)),
                _ => unreachable!("kind checked in the signature"),
            };
        }
        if !self.input {
            return Err(format!(
                "cannot infer result symbol '{name}' from the arguments"
            ));
        }
        self.bindings.bind(name, actual.clone(), origin.into());
        Ok(actual)
    }

    fn check(&mut self, pattern: &Pattern, actual: &Kind, origin: &str) -> Result<Kind, String> {
        match (pattern, actual) {
            (Layout::Leaf(leaf), _) => leaf.check(actual, self, origin),
            (Layout::Tuple(pattern), Kind::Tuple(items)) if pattern.len() == items.len() => {
                let items = pattern
                    .iter()
                    .zip(items.iter())
                    .enumerate()
                    .map(|(i, (pattern, item))| {
                        self.field(i, pattern, item, &format!("{origin}.{i}"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Kind::Tuple(items.into()))
            }
            (Layout::Record(pattern), Kind::Record(fields))
                if pattern
                    .iter()
                    .map(|(key, _)| key)
                    .eq(fields.iter().map(|(key, _)| key)) =>
            {
                let fields = pattern
                    .iter()
                    .zip(fields.iter())
                    .enumerate()
                    .map(|(i, ((key, pattern), (_, field)))| {
                        Ok((
                            key.clone(),
                            self.field(i, pattern, field, &format!("{origin}.{key}"))?,
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Kind::Record(fields.into()))
            }
            _ => Err(format!("product structure does not match {actual}")),
        }
    }
}

impl Calls {
    pub(super) fn result_context(
        &self,
        boundary: &Boundary,
        text: &str,
        names: &TypeNames,
    ) -> Option<Kind> {
        if boundary.argument.is_some() {
            return None;
        }
        let bindings = &self.open.get(&boundary.call)?.bindings;
        names.parse(text, &|name| {
            let (Term::Type(kind), _) = bindings.get(name)? else {
                return None;
            };
            Some(kind.clone())
        })
    }

    /// Check a value that enters or leaves a call. `bounded` has the
    /// bounds of an Int if they are known. It can then stand beside a sized type.
    pub(super) fn check(
        &mut self,
        boundary: &Boundary,
        actual: &Kind,
        bounded: Option<(i64, i64)>,
    ) -> Result<Kind, String> {
        self.check_named(boundary, actual, bounded)
            .map(|(kind, _)| kind)
    }

    /// The type that a value needs here, as far as the call knows it. The rest
    /// is Never.
    pub(super) fn wanted(&self, boundary: &Boundary) -> Kind {
        let bindings = self.open.get(&boundary.call).map(|open| &open.bindings);
        wanted(&boundary.pattern, bindings)
    }

    /// The lengths for which the signature has names, after [`Self::check`]
    /// accepted the same kind.
    pub(super) fn named_lengths(
        &mut self,
        boundary: &Boundary,
        actual: &Kind,
    ) -> Result<Vec<NamedLength>, String> {
        self.check_named(boundary, actual, Some(ANY))
            .map(|(_, found)| found)
    }

    fn check_named(
        &mut self,
        boundary: &Boundary,
        actual: &Kind,
        bounded: Option<(i64, i64)>,
    ) -> Result<(Kind, Vec<NamedLength>), String> {
        let open = self.open.entry(boundary.call).or_default();
        let Open {
            bindings,
            unknown,
            known,
        } = open;
        let mut call = Invocation {
            bindings,
            names: Some(Names {
                unknown: std::mem::take(unknown),
                known: std::mem::take(known),
                bounded,
                ..Default::default()
            }),
            input: boundary.argument.is_some() || boundary.callback,
            invariant: false,
        };
        let checked = call.check(&boundary.pattern, actual, &boundary.role());
        let names = call.names.expect("set above");
        self.unknown_lengths |= !names.unknown.is_empty();
        *unknown = names.unknown;
        *known = names.known;
        if boundary.argument.is_none() && !boundary.callback {
            self.open.remove(&boundary.call);
        }
        checked
            .and_then(|kind| {
                kind.check_table_keys()?;
                Ok((kind, names.found))
            })
            .map_err(|error| boundary.error(error))
    }
}

impl Constructor {
    pub(super) fn payload_kinds(
        &self,
        instance: &Kind,
        names: &TypeNames,
    ) -> Result<Vec<Kind>, String> {
        let args: &[Kind] = match instance {
            Kind::Applied(_, args) => args,
            _ => &[],
        };
        self.payload
            .iter()
            .map(|ty| {
                let kind = names
                    .parse(ty, &|name| {
                        let index = self
                            .parameters
                            .iter()
                            .position(|parameter| parameter == name)?;
                        args.get(index).cloned()
                    })
                    .ok_or_else(|| {
                        format!("cannot specialize {} payload type '{ty}'", self.case)
                    })?;
                kind.check_table_keys()?;
                Ok(kind)
            })
            .collect()
    }

    pub(super) fn specialize(
        &mut self,
        actual: impl Iterator<Item = Kind> + Clone,
        hint: Option<&Kind>,
        names: &TypeNames,
    ) -> Result<Kind, String> {
        let instance = if let Some(kind @ Kind::Applied(head, _)) = hint
            && head == &self.nominal
        {
            kind.clone()
        } else {
            let mut bindings = Bindings::default();
            let mut scope = Scope::default();
            let mut call = Invocation {
                bindings: &mut bindings,
                input: true,
                invariant: false,
                names: None,
            };
            for (index, (ty, actual)) in self.payload.iter().zip(actual.clone()).enumerate() {
                let role = format!("{} payload {}", self.case, index + 1);
                let pattern = products::parse_type_with_unit(ty, true)?
                    .try_map(&mut |ty| Leaf::parse(ty, &mut scope, &role, true, names, 0))?;
                call.check(&pattern, &actual, &role)?;
            }
            let args = self.parameters.iter().map(|name| {
                if let Some((Term::Type(kind), _)) = bindings.get(name) {
                    Ok(kind.clone())
                } else {
                    Err(format!(
                        "cannot infer type parameter '{name}' for {}; give the constructor a concrete result type",
                        self.case
                    ))
                }
            }).collect::<Result<_, _>>()?;
            Kind::Applied(self.nominal.clone(), args)
        };
        instance.check_table_keys()?;
        self.checked_payload = self.payload_kinds(&instance, names)?;
        for (index, (expected, actual)) in self.checked_payload.iter().zip(actual).enumerate() {
            if !expected.accepts(&actual) {
                return Err(format!(
                    "{} payload {}: expected {expected}, got {actual}",
                    self.case,
                    index + 1
                ));
            }
        }
        Ok(instance)
    }
}

super::stored::stored! {
    enum Leaf {
        Concrete(kind), Whole, Type(name), Nominal(name), Dense(item, axes),
        Applied(name, items), Collection(name, items),
    }
}

impl super::stored::Stored for Axis {
    fn write(&self, to: &mut super::stored::Writer<'_>) {
        let (fixed, name) = match self {
            Self::Fixed(length) => (*length as i64, None),
            Self::Wildcard => (-1, None),
            Self::Symbol(name) => (-1, Some(name.clone())),
        };
        (fixed, name).write(to);
    }

    fn read(from: &mut super::stored::Reader<'_>) -> Result<Self, super::stored::Damaged> {
        let (fixed, name): (i64, Option<String>) = super::stored::Stored::read(from)?;
        Ok(match (usize::try_from(fixed), name) {
            (_, Some(name)) => Self::Symbol(name),
            (Ok(length), None) => Self::Fixed(length),
            (Err(_), None) => Self::Wildcard,
        })
    }
}
