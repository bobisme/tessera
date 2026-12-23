//! Products have a static layout. Their evaluated leaves remain in the
//! ordinary checked graph, in source evaluation order.
use crate::Value;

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

/// The `(name, leaf)` pairs that `render_outputs` prints when every printed
/// field is a leaf, in the same order. `None` for nested or tuple results.
pub(crate) fn flat_outputs<T: Clone>(
    fields: &[(String, T)],
    layout: Option<&Layout<T>>,
) -> Option<Vec<(String, T)>> {
    match layout {
        Some(Layout::Record(fields)) => fields
            .iter()
            .map(|(name, field)| Some((name.clone(), field.leaf()?.clone())))
            .collect(),
        Some(Layout::Leaf(value)) => Some(vec![("result".into(), value.clone())]),
        Some(Layout::Tuple(_)) => None,
        None => Some(fields.to_vec()),
    }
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
    let mut text = text.trim();
    while let Some(inner) = text.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
        && split(inner, ',').count() == 1
    {
        text = inner.trim();
    }
    let (input, result) = arrow(text)?;
    let arguments = match input {
        "()" => vec![],
        input => split(input, '×').collect(),
    };
    Some((arguments, result))
}

pub(crate) fn parse_type(text: &str) -> Result<Layout<&str>, String> {
    parse_type_with_unit(text, false)
}

pub(crate) fn parse_type_with_unit(text: &str, scalar_unit: bool) -> Result<Layout<&str>, String> {
    fn parse(text: &str, depth: usize, scalar_unit: bool) -> Result<Layout<&str>, String> {
        if depth == 96 {
            return Err("product type nesting is too deep".into());
        }
        let text = text.trim();
        if let Some(text) = text.strip_prefix('⟨').and_then(|s| s.strip_suffix('⟩')) {
            let mut fields = Vec::new();
            for field in split(text, '∥').filter(|_| !text.trim().is_empty()) {
                let (key, ty) = field
                    .split_once(':')
                    .ok_or("expected product field label: type")?;
                let key = key.trim();
                if !crate::source::identifier(key) {
                    return Err(format!("invalid field label '{key}'"));
                }
                if fields.iter().any(|(name, _)| name == key) {
                    return Err(format!("duplicate field {key}"));
                }
                fields.push((key.into(), parse(ty, depth + 1, scalar_unit)?));
            }
            Ok(Layout::Record(fields))
        } else if let Some(text) = text.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            let mut elements = split(text, ',').collect::<Vec<_>>();
            if elements.len() == 1 && !elements[0].is_empty() {
                return parse(elements[0], depth + 1, scalar_unit);
            }
            if elements.last() == Some(&"") {
                elements.pop();
            }
            if scalar_unit && elements.is_empty() {
                return Ok(Layout::Leaf("Unit"));
            }
            Ok(Layout::Tuple(
                elements
                    .into_iter()
                    .map(|ty| parse(ty, depth + 1, scalar_unit))
                    .collect::<Result<_, _>>()?,
            ))
        } else if text == "Unit" && !scalar_unit {
            Ok(Layout::Tuple(vec![]))
        } else if text.is_empty() {
            Err("missing product member type".into())
        } else {
            Ok(Layout::Leaf(text))
        }
    }
    parse(text, 0, scalar_unit)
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
