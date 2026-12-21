use super::{Kind, Nominal};
use crate::{
    products::{self, Layout},
    source,
    symbols::{self, Scope, Substitution, Term},
};
use std::{collections::BTreeMap, sync::Arc};

type Bindings = Substitution<Kind, usize, Nominal, String>;
type Pattern = Layout<Leaf>;

#[derive(Clone, Debug)]
enum Leaf {
    Concrete(Kind),
    Type(String),
    Nominal(String),
    Dense(Box<Leaf>, Vec<Axis>),
}

#[derive(Clone, Debug)]
enum Axis {
    Fixed(usize),
    Wildcard,
    Symbol(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Annotation {
    pub text: String,
    pattern: Option<Arc<Pattern>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Helper {
    pub arguments: Vec<Annotation>,
    pub result: Annotation,
    pub origin: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Boundary {
    pattern: Arc<Pattern>,
    call: usize,
    argument: Option<usize>,
    declaration: String,
}

#[derive(Default)]
pub(super) struct Calls(BTreeMap<usize, Bindings>);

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
        result: String,
        origin: String,
        names: &BTreeMap<String, Nominal>,
    ) -> Result<Self, String> {
        let mut scope = Scope::default();
        let mut annotation = |text: String, role: &str, input| {
            if let Some(kind) = Kind::parse_at(&text, 0, names) {
                kind.check_table_keys()?;
                return Ok(Annotation {
                    text,
                    pattern: None,
                });
            }
            let pattern = products::parse_type_with_unit(&text, true)?
                .try_map(&mut |ty| Leaf::parse(ty, &mut scope, role, input, names, true))?;
            Ok::<_, String>(Annotation {
                text,
                pattern: Some(Arc::new(pattern)),
            })
        };
        let arguments = args
            .into_iter()
            .enumerate()
            .map(|(index, ty)| annotation(ty, &format!("argument {}", index + 1), true))
            .collect::<Result<_, _>>()
            .map_err(|error| format!("{origin}: {error}"))?;
        let result =
            annotation(result, "result", false).map_err(|error| format!("{origin}: {error}"))?;
        Ok(Self {
            arguments,
            result,
            origin,
        })
    }
}

impl Annotation {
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
            declaration: declaration.into(),
        })
    }
}

impl Leaf {
    fn parse(
        ty: &str,
        scope: &mut Scope,
        role: &str,
        input: bool,
        names: &BTreeMap<String, Nominal>,
        allow_dense: bool,
    ) -> Result<Self, String> {
        let ty = ty.trim();
        if let Some(kind) = Kind::parse_at(ty, 0, names) {
            kind.check_table_keys()?;
            return Ok(Self::Concrete(kind));
        }
        let unsupported = || format!("unsupported or unknown scalar type '{ty}'");
        let (head, rest) = ty.split_once(char::is_whitespace).ok_or_else(unsupported)?;
        let rest = rest.trim();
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
        if !allow_dense || !matches!(head, "Vec" | "Matrix" | "Array") {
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
        let element = Self::parse(element, scope, role, input, names, false)?;
        if !matches!(
            &element,
            Self::Type(_)
                | Self::Concrete(Kind::Int(_) | Kind::Real | Kind::F32 | Kind::Bool | Kind::Rune)
        ) {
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
            (Self::Concrete(expected), actual) if expected.accepts(actual) => Ok(expected.clone()),
            (Self::Concrete(expected), actual) => Err(format!("expected {expected}, got {actual}")),
            (Self::Type(name), actual) => {
                if actual.has_unresolved_component() {
                    return Err(format!("cannot infer Type '{name}' from {actual}"));
                }
                let inferred = if actual.integer() {
                    Kind::INT
                } else {
                    actual.clone()
                };
                let Term::Type(expected) = call.resolve(name, Term::Type(inferred), origin)? else {
                    unreachable!("kind checked in the signature")
                };
                Ok(expected)
            }
            (Self::Nominal(name), Kind::Nominal(identity)) => {
                let Term::Identity(expected) =
                    call.resolve(name, Term::Identity(identity.clone()), origin)?
                else {
                    unreachable!("kind checked in the signature")
                };
                Ok(Kind::Nominal(expected))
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
                        Axis::Fixed(n) if actual.is_none_or(|actual| *n == actual) => Ok(Some(*n)),
                        Axis::Fixed(n) => {
                            Err(format!("expected extent {n}, got {}", actual.unwrap()))
                        }
                        Axis::Symbol(name) => {
                            let actual = actual.ok_or_else(|| {
                                format!("cannot infer Nat '{name}' from an unknown extent")
                            })?;
                            let Term::Nat(expected) = call.resolve(
                                name,
                                Term::Nat(actual),
                                &format!("{origin} axis {index}"),
                            )?
                            else {
                                unreachable!("kind checked in the signature")
                            };
                            Ok(Some(expected))
                        }
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Kind::Dense(element.into(), axes.into()))
            }
            (Self::Dense(_, axes), actual) => Err(format!(
                "expected a dense array of rank {}, got {actual}",
                axes.len()
            )),
        }
    }
}

struct Invocation<'a> {
    bindings: &'a mut Bindings,
    input: bool,
}

impl Invocation<'_> {
    fn resolve(
        &mut self,
        name: &str,
        actual: Term<Kind, usize, Nominal>,
        origin: &str,
    ) -> Result<Term<Kind, usize, Nominal>, String> {
        if let Some((expected, first)) = self.bindings.get(name) {
            let conflict =
                |kind, expected: &dyn std::fmt::Display, actual: &dyn std::fmt::Display| {
                    format!("{kind} '{name}' from {first} is {expected}, but {origin} has {actual}")
                };
            return match (expected, &actual) {
                (Term::Type(a), Term::Type(b)) if a.accepts(b) => Ok(Term::Type(a.clone())),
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
                    .map(|(i, (pattern, item))| self.check(pattern, item, &format!("{origin}.{i}")))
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
                    .map(|((key, pattern), (_, field))| {
                        Ok((
                            key.clone(),
                            self.check(pattern, field, &format!("{origin}.{key}"))?,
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
    pub(super) fn check(&mut self, boundary: &Boundary, actual: &Kind) -> Result<Kind, String> {
        let role = match boundary.argument {
            Some(index) => format!("argument {}", index + 1),
            None => "result".into(),
        };
        let mut call = Invocation {
            bindings: self.0.entry(boundary.call).or_default(),
            input: boundary.argument.is_some(),
        };
        let checked = call.check(&boundary.pattern, actual, &role);
        if boundary.argument.is_none() {
            self.0.remove(&boundary.call);
        }
        checked
            .and_then(|kind| {
                kind.check_table_keys()?;
                Ok(kind)
            })
            .map_err(|error| format!("{} ({role}): {error}", boundary.declaration))
    }
}
