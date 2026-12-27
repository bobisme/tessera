//! The one place that reads the text of a type (bn-1xn3u, slice 2).
//!
//! [`read`] gives a tree and never fails: a part that it cannot read is
//! [`Shape::Unknown`], or [`Shape::Broken`] with the reason. It has no opinion about
//! what a type means, whether a name exists or which types an array can hold. Each
//! evaluator turns the tree into its own types, with its own words for a refusal.
//!
//! Every part is a slice of the text that was read, so its place is known.
use crate::{
    products::{self, Layout},
    source,
};
use std::fmt;

#[cfg(test)]
mod tests;

/// Brackets inside brackets, up to which a type is read.
const DEPTH: usize = 96;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Type<'a> {
    /// As it stands in the source, with the brackets around it.
    pub written: &'a str,
    /// Without brackets that only group.
    pub text: &'a str,
    pub shape: Shape<'a>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape<'a> {
    /// `Int`, or a name that the program declares.
    Name,
    /// `Int[0..9]`
    Bounded(i64, i64),
    /// `Type a`
    Parameter(&'a str),
    /// A built-in type with one or two others, such as `Map String Int`.
    Applied(&'a str, Vec<Type<'a>>),
    /// A declared type with its arguments, as the linker writes it: `Pair[Int, Bool]`.
    Instance(&'a str, Vec<Type<'a>>),
    Array(Array<'a>),
    /// `ErrorSet (A, B)`
    Either(Vec<Type<'a>>),
    Function(Vec<Type<'a>>, Box<Type<'a>>),
    Record(Vec<(&'a str, Type<'a>)>),
    Tuple(Vec<Type<'a>>),
    /// A tuple or record that is wrong, and why.
    Broken(String),
    Unknown,
}

/// `Vec Int n`, `Matrix Int m n` and `Array Int [m, n]`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Array<'a> {
    /// The word that the author chose.
    pub head: &'a str,
    pub item: Box<Type<'a>>,
    /// `None` if the brackets after `Array` are missing.
    pub lengths: Option<Vec<Length<'a>>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Length<'a> {
    /// `_`
    Any,
    Fixed(usize),
    Named(&'a str),
    /// `m*n`, which only signatures of array programs have.
    Product(&'a str),
    Unknown(&'a str),
}

impl fmt::Display for Length<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Any => f.write_str("_"),
            Self::Fixed(length) => write!(f, "{length}"),
            Self::Named(text) | Self::Product(text) | Self::Unknown(text) => f.write_str(text),
        }
    }
}

impl Array<'_> {
    /// Whether there are as many lengths as the head needs.
    pub fn has_rank(&self) -> bool {
        self.lengths.as_ref().is_some_and(|all| match self.head {
            "Vec" => all.len() == 1,
            "Matrix" => all.len() == 2,
            _ => matches!(all.len(), 1..=8),
        })
    }
}

/// The type inside `()` in a scalar program. It is no slice of the source.
static UNIT: Type<'static> = Type {
    written: "Unit",
    text: "Unit",
    shape: Shape::Name,
};

impl<'a> Type<'a> {
    fn new(text: &'a str, shape: Shape<'a>) -> Self {
        Self {
            written: text,
            text,
            shape,
        }
    }

    /// The same type without the brackets around it. A tuple, a record or a result
    /// can have some, as in `f(x: Int) → (Vec Int _)`; a parameter cannot yet.
    pub fn without_brackets(&self) -> Self {
        Self::new(self.text, self.shape.clone())
    }

    /// The array that this is, unless brackets stand around it.
    pub fn array(&self) -> Option<&Array<'a>> {
        match &self.shape {
            Shape::Array(array) if self.written == self.text => Some(array),
            _ => None,
        }
    }

    /// Whether this is a `Vec`, right or wrong.
    pub fn is_vector(&self) -> bool {
        self.array().is_some_and(|array| array.head == "Vec")
    }

    /// Show this type and then each one inside of it, in the order of the source.
    pub fn each<'t>(&'t self, see: &mut impl FnMut(&'t Self)) {
        see(self);
        match &self.shape {
            Shape::Applied(_, types)
            | Shape::Instance(_, types)
            | Shape::Either(types)
            | Shape::Tuple(types) => types.iter().for_each(|ty| ty.each(see)),
            Shape::Function(types, result) => {
                types.iter().for_each(|ty| ty.each(see));
                result.each(see);
            }
            Shape::Record(fields) => fields.iter().for_each(|(_, ty)| ty.each(see)),
            Shape::Array(array) => array.item.each(see),
            Shape::Name
            | Shape::Bounded(..)
            | Shape::Parameter(_)
            | Shape::Broken(_)
            | Shape::Unknown => {}
        }
    }

    /// Whether this type or one inside of it is so.
    pub fn any(&self, is: &impl Fn(&Self) -> bool) -> bool {
        let mut found = false;
        self.each(&mut |ty| found = found || is(ty));
        found
    }

    /// The length of a `Vec` whose items have a name, such as `Vec Int n`.
    pub fn length_of_named_items(&self) -> Option<&Length<'a>> {
        match &self.shape {
            Shape::Array(Array {
                head: "Vec",
                item,
                lengths: Some(lengths),
            }) if item.shape == Shape::Name && item.written == item.text => match &lengths[..] {
                [length] => Some(length),
                _ => None,
            },
            _ => None,
        }
    }

    /// The records and tuples around the other types, or what is wrong with them.
    /// `scalar_unit` says whether `Unit` is a type or a tuple without items.
    pub fn layout(&self, scalar_unit: bool) -> Result<Layout<&Self>, String> {
        Ok(match &self.shape {
            Shape::Broken(why) => return Err(why.clone()),
            Shape::Tuple(items) if items.is_empty() && scalar_unit => Layout::Leaf(&UNIT),
            Shape::Name if self.text == "Unit" && !scalar_unit => Layout::Tuple(vec![]),
            Shape::Tuple(items) => {
                let items = items.iter().map(|item| item.layout(scalar_unit));
                Layout::Tuple(items.collect::<Result<_, _>>()?)
            }
            Shape::Record(fields) => {
                let fields = fields
                    .iter()
                    .map(|(name, ty)| Ok(((*name).to_owned(), ty.layout(scalar_unit)?)));
                Layout::Record(fields.collect::<Result<_, String>>()?)
            }
            _ => Layout::Leaf(self),
        })
    }
}

pub(crate) fn read(text: &str) -> Type<'_> {
    read_at(text, 0, 0)
}

/// `around` counts the types around this one, and `brackets` the tuples and
/// records between them. Whoever uses the tree stops before the first limit.
fn read_at(text: &str, around: usize, brackets: usize) -> Type<'_> {
    let written = text.trim();
    let new = |text, shape| Type {
        written,
        text,
        shape,
    };
    if brackets >= DEPTH {
        let why = "product type nesting is too deep";
        return new(written, Shape::Broken(why.into()));
    }
    if around > DEPTH {
        return new(written, Shape::Unknown);
    }
    // Most types are one word.
    if !written.is_empty() && written.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Type::new(written, Shape::Name);
    }
    let inner = |ty| read_at(ty, around + 1, 0);
    if let Some((text, arguments, result)) = function(written) {
        let arguments = arguments.into_iter().map(inner).collect();
        return new(text, Shape::Function(arguments, inner(result).into()));
    }
    if let Some(fields) = between(written, '⟨', '⟩') {
        return new(written, record(fields, around, brackets));
    }
    if let Some(items) = between(written, '(', ')') {
        let mut items: Vec<_> = products::split(items, ',').collect();
        if let [item] = items[..]
            && !item.is_empty()
        {
            return Type {
                written,
                ..read_at(item, around, brackets + 1)
            };
        }
        if items.last() == Some(&"") {
            items.pop();
        }
        let items = items.into_iter();
        let items = items.map(|item| read_at(item, around, brackets + 1));
        return new(written, Shape::Tuple(items.collect()));
    }
    Type::new(written, plain(written, inner))
}

fn record(text: &str, around: usize, brackets: usize) -> Shape<'_> {
    let mut fields: Vec<(&str, Type<'_>)> = Vec::new();
    for field in products::split(text, '∥').filter(|_| !text.trim().is_empty()) {
        let broken = |why: String| Type::new(field, Shape::Broken(why));
        let (name, ty) = match field.split_once(':') {
            None => (field, broken("expected product field label: type".into())),
            Some((name, ty)) => {
                let name = name.trim();
                let ty = if !source::identifier(name) {
                    broken(format!("invalid field label '{name}'"))
                } else if fields.iter().any(|(known, _)| *known == name) {
                    broken(format!("duplicate field {name}"))
                } else {
                    read_at(ty, around, brackets + 1)
                };
                (name, ty)
            }
        };
        fields.push((name, ty));
    }
    Shape::Record(fields)
}

/// A type that is no tuple, record or function.
fn plain<'a>(text: &'a str, read: impl Fn(&'a str) -> Type<'a>) -> Shape<'a> {
    if text.is_empty() {
        return Shape::Broken("missing product member type".into());
    }
    if let Some((lo, hi)) = crate::types::interval(text) {
        return Shape::Bounded(lo, hi);
    }
    if let Some((head, arguments)) = text.split_once('[')
        && let Some(arguments) = arguments.strip_suffix(']')
        && let head = head.trim_end()
        && !head.is_empty()
        && !head.contains(char::is_whitespace)
    {
        let arguments = products::split(arguments, ',').map(read);
        return Shape::Instance(head, arguments.collect());
    }
    let Some((head, rest)) = text.split_once(char::is_whitespace) else {
        return Shape::Name;
    };
    let rest = rest.trim();
    // The first type after the head, and all that follows it.
    let pair = || {
        let first = products::split_where(rest, char::is_whitespace).next();
        let first = first.unwrap_or_default();
        (first, rest[first.len()..].trim())
    };
    match head {
        "Type" => Shape::Parameter(rest),
        "Seq" | "Set" | "Option" | "Secret" | "Task" | "Sender" | "Receiver" => {
            Shape::Applied(head, vec![read(rest)])
        }
        "Map" | "Result" | "Stream" => {
            let (key, value) = pair();
            Shape::Applied(head, vec![read(key), read(value)])
        }
        // `Transition S R`, but `Transition Seq Int` has one.
        "Transition" => Shape::Applied(
            head,
            match pair() {
                (state, stop)
                    if !takes_argument(state) && state != "ErrorSet" && !stop.is_empty() =>
                {
                    vec![read(state), read(stop)]
                }
                _ => vec![read(rest)],
            },
        ),
        "ErrorSet" => match between(rest, '(', ')') {
            Some(names) => Shape::Either(products::split(names, ',').map(read).collect()),
            None => Shape::Unknown,
        },
        "Vec" | "Matrix" | "Array" => {
            let (item, lengths) = pair();
            let lengths: Option<Vec<_>> = match head {
                "Array" => between(lengths, '[', ']').map(|all| all.split(',').collect()),
                _ => Some(lengths_in_words(lengths)),
            };
            Shape::Array(Array {
                head,
                item: read(item).into(),
                lengths: lengths.map(|all| all.into_iter().map(length).collect()),
            })
        }
        _ => Shape::Unknown,
    }
}

/// `2 m*n k` has three lengths, also if spaces stand around the `*`.
fn lengths_in_words(text: &str) -> Vec<&str> {
    let mut lengths: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        match lengths.last_mut() {
            Some(last) if last.ends_with('*') || word.starts_with('*') => {
                let start = last.as_ptr() as usize - text.as_ptr() as usize;
                let end = word.as_ptr() as usize - text.as_ptr() as usize + word.len();
                *last = &text[start..end];
            }
            _ => lengths.push(word),
        }
    }
    lengths
}

pub(crate) fn length(text: &str) -> Length<'_> {
    let text = text.trim();
    match source::natural(text) {
        _ if text == "_" => Length::Any,
        Ok(length) => Length::Fixed(length),
        Err(_) if source::identifier(text) => Length::Named(text),
        Err(_) if text.contains('*') => Length::Product(text),
        Err(_) => Length::Unknown(text),
    }
}

/// Whether a built-in type with this name needs another type after it.
pub(crate) fn takes_argument(name: &str) -> bool {
    matches!(
        name,
        "Seq"
            | "Set"
            | "Option"
            | "Secret"
            | "Type"
            | "Task"
            | "Sender"
            | "Receiver"
            | "Map"
            | "Result"
            | "Stream"
            | "Vec"
            | "Matrix"
            | "Array"
            | "Transition"
    )
}

fn between(text: &str, open: char, close: char) -> Option<&str> {
    text.strip_prefix(open)?.strip_suffix(close)
}

/// The text without brackets around it, the arguments and the result of a function
/// type such as `(Int × Int → Bool)`.
fn function(written: &str) -> Option<(&str, Vec<&str>, &str)> {
    let mut text = written;
    // Brackets that open and close different pairs go too, as in `(A) → (B)`,
    // which is then refused (bn-321hy).
    while let Some(inner) = between(text, '(', ')')
        && products::split(inner, ',').count() == 1
    {
        text = inner.trim();
    }
    let (input, result) = products::arrow(text)?;
    let arguments = match input {
        "()" => vec![],
        input => products::split(input, '×').collect(),
    };
    Some((text, arguments, result))
}
