//! Products have a static layout. Their evaluated leaves remain in the
//! ordinary checked graph, in source evaluation order.
use crate::{Value, type_syntax};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Layout<T> {
    Leaf(T),
    Record(Vec<(String, Self)>),
    Tuple(Vec<Self>),
}

impl<T> Layout<T> {
    pub(crate) fn try_map<U, E>(
        &self,
        leaf: &mut impl FnMut(&T) -> Result<U, E>,
    ) -> Result<Layout<U>, E> {
        Ok(match self {
            Self::Leaf(value) => Layout::Leaf(leaf(value)?),
            Self::Record(fields) => Layout::Record(
                fields
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), value.try_map(leaf)?)))
                    .collect::<Result<_, E>>()?,
            ),
            Self::Tuple(values) => Layout::Tuple(
                values
                    .iter()
                    .map(|value| value.try_map(leaf))
                    .collect::<Result<_, E>>()?,
            ),
        })
    }

    pub(crate) fn matches<U>(
        &self,
        other: &Layout<U>,
        leaf: &mut impl FnMut(&T, &U) -> bool,
    ) -> bool {
        self.matches_subtrees(other, &mut |a, b| b.leaf().is_some_and(|b| leaf(a, b)))
    }

    pub(crate) fn matches_subtrees<U>(
        &self,
        other: &Layout<U>,
        leaf: &mut impl FnMut(&T, &Layout<U>) -> bool,
    ) -> bool {
        match (self, other) {
            (Self::Leaf(a), b) => leaf(a, b),
            (Self::Record(a), Layout::Record(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|((ka, a), (kb, b))| ka == kb && a.matches_subtrees(b, leaf))
            }
            (Self::Tuple(a), Layout::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.matches_subtrees(b, leaf))
            }
            _ => false,
        }
    }

    pub(crate) fn leaf(&self) -> Option<&T> {
        if let Self::Leaf(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn any(&self, is: &impl Fn(&T) -> bool) -> bool {
        match self {
            Self::Leaf(value) => is(value),
            Self::Tuple(items) => items.iter().any(|item| item.any(is)),
            Self::Record(fields) => fields.iter().any(|(_, item)| item.any(is)),
        }
    }

    pub(crate) fn label(&self, leaf: &impl Fn(&T) -> String) -> String {
        match self {
            Self::Leaf(value) => leaf(value),
            Self::Record(fields) => format!(
                "⟨{}⟩",
                fields
                    .iter()
                    .map(|(key, value)| format!("{key}: {}", value.label(leaf)))
                    .collect::<Vec<_>>()
                    .join(" ∥ ")
            ),
            Self::Tuple(values) => tuple(values.iter().map(|value| value.label(leaf))),
        }
    }
}

pub(crate) fn render_outputs(
    fields: &[(String, usize)],
    layout: Option<&Layout<usize>>,
    leaf: impl Fn(&usize) -> String,
) -> String {
    let parts: Vec<_> = match layout {
        Some(Layout::Record(fields)) => fields
            .iter()
            .map(|(name, field)| format!("{name}: {}", field.label(&leaf)))
            .collect(),
        Some(layout) => vec![format!("result: {}", layout.label(&leaf))],
        None => fields
            .iter()
            .map(|(name, slot)| format!("{name}: {}", leaf(slot)))
            .collect(),
    };
    format!("⟨{}⟩", parts.join(", "))
}

/// What `render_outputs` prints, for a launcher that has only the values.
pub(crate) struct Printed {
    /// The values in the order in which they are printed. The name of a nested
    /// one is its path, such as `stats.total` or `result.0`.
    pub(crate) values: Vec<(String, usize)>,
    /// The text before each value and after the last one, if the result is
    /// more than a record of values.
    pub(crate) around: Option<Vec<String>>,
}

pub(crate) fn printed(fields: &[(String, usize)], layout: Option<&Layout<usize>>) -> Printed {
    fn walk(name: String, layout: &Layout<usize>, values: &mut Vec<(String, usize)>) {
        match layout {
            Layout::Leaf(value) => values.push((name, *value)),
            Layout::Record(fields) => {
                for (key, field) in fields {
                    walk(format!("{name}.{key}"), field, values);
                }
            }
            Layout::Tuple(items) => {
                for (at, item) in items.iter().enumerate() {
                    walk(format!("{name}.{at}"), item, values);
                }
            }
        }
    }
    let mut values = Vec::new();
    let flat = match layout {
        Some(Layout::Record(fields)) => {
            for (name, field) in fields {
                walk(name.clone(), field, &mut values);
            }
            fields.iter().all(|(_, field)| field.leaf().is_some())
        }
        Some(layout) => {
            walk("result".into(), layout, &mut values);
            layout.leaf().is_some()
        }
        None => {
            values = fields.to_vec();
            true
        }
    };
    // No name can contain it.
    const VALUE: char = '\u{1f}';
    let around = (!flat).then(|| {
        let text = render_outputs(fields, layout, |_| VALUE.into());
        text.split(VALUE).map(String::from).collect()
    });
    Printed { values, around }
}

pub(crate) fn tuple(values: impl Iterator<Item = String>) -> String {
    let values = values.collect::<Vec<_>>();
    let trailing = if values.len() == 1 { "," } else { "" };
    format!("({}{trailing})", values.join(", "))
}

/// Split only at a delimiter outside nested products and refinements.
pub(crate) fn split(text: &str, delimiter: char) -> impl Iterator<Item = &str> {
    split_where(text, move |c| c == delimiter)
}

pub(crate) fn split_where(
    text: &str,
    mut delimiter: impl FnMut(char) -> bool,
) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    text.split(move |c| match c {
        '(' | '⟨' | '[' => {
            depth += 1;
            false
        }
        ')' | '⟩' | ']' => {
            depth = depth.saturating_sub(1);
            false
        }
        _ => depth == 0 && delimiter(c),
    })
    .map(str::trim)
}

/// The two sides of the first `→` outside brackets.
pub(crate) fn arrow(text: &str) -> Option<(&str, &str)> {
    let input = split(text, '→').next()?;
    let at = input.as_ptr() as usize - text.as_ptr() as usize + input.len();
    let (_, result) = text[at..].split_once('→')?;
    Some((input, result.trim()))
}

/// The arguments and result of a function type such as `(Int × Int → Bool)`.
pub(crate) fn function_type(text: &str) -> Option<(Vec<&str>, &str)> {
    match type_syntax::read(text).shape {
        type_syntax::Shape::Function(arguments, result) => Some((
            arguments.iter().map(|ty| ty.written).collect(),
            result.written,
        )),
        _ => None,
    }
}

pub(crate) fn parse_type(text: &str) -> Result<Layout<&str>, String> {
    parse_type_with_unit(text, false)
}

/// The records and tuples of a type, with the text of the types inside of them.
pub(crate) fn parse_type_with_unit(text: &str, scalar_unit: bool) -> Result<Layout<&str>, String> {
    let ty = type_syntax::read(text);
    ty.layout(scalar_unit)?.try_map(&mut |ty| Ok(ty.text))
}

impl Layout<usize> {
    pub(crate) fn value(&self, slots: &[Value]) -> Value {
        match self {
            Self::Leaf(slot) => slots[*slot].clone(),
            Self::Record(fields) => Value::Record(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), value.value(slots)))
                    .collect(),
            ),
            Self::Tuple(values) => {
                Value::Tuple(values.iter().map(|value| value.value(slots)).collect())
            }
        }
    }
}
