//! Named extents on the JSON boundary of a scalar/array product.
use super::{Axis, Helper, Kind, Leaf, Nominal, Pattern, products::Layout};
use crate::{
    products,
    symbols::{Extents, Term},
};
use serde_json::Value;
use std::collections::BTreeMap;

fn dense_type(ty: &str) -> bool {
    matches!(
        ty.split_whitespace().next(),
        Some("Vec" | "Matrix" | "Array")
    )
}

// Keep ordinary homogeneous numerical signatures on the ranked path,
// including its existing precision-mismatch diagnostics.
pub(in crate::composite::scalars) fn heterogeneous_inputs(args: &str) -> bool {
    fn contains_dense(layout: &Layout<&str>) -> bool {
        match layout {
            Layout::Leaf(ty) => dense_type(ty),
            Layout::Tuple(items) => items.iter().any(contains_dense),
            Layout::Record(fields) => fields.iter().any(|(_, item)| contains_dense(item)),
        }
    }

    let mut dense = false;
    let mut interpreter = false;
    for arg in products::split(args, '×') {
        let Ok(layout) = products::parse_type_with_unit(arg, true) else {
            continue;
        };
        if layout.leaf().is_none() && contains_dense(&layout) {
            return true;
        }
        if dense_type(arg) {
            dense = true;
            interpreter |= matches!(
                arg.split_whitespace().nth(1),
                Some("Bool" | "Rune" | "String")
            );
        } else {
            interpreter |= Kind::parse(arg).is_some_and(|kind| kind.needs_interpreter());
        }
    }
    dense && interpreter
}

type Dimensions = Extents<usize, String>;

pub(in crate::composite::scalars) struct Entry {
    arguments: Vec<Pattern>,
    result: Pattern,
}

impl Entry {
    pub(in crate::composite::scalars) fn parse(
        args: &str,
        result: &str,
        line: usize,
        names: &BTreeMap<String, Nominal>,
    ) -> Result<Option<Self>, String> {
        let arguments: Vec<_> = products::split(args, '×').collect();
        if arguments
            .iter()
            .copied()
            .chain([result])
            .all(|ty| Kind::parse_at(ty, 0, names).is_some())
        {
            return Ok(None);
        }
        if super::explicit(args) || super::explicit(result) {
            return Err(format!(
                "line {line}: Type and Identity symbols require a helper"
            ));
        }
        let annotations = Helper::parse(
            arguments.into_iter().map(str::to_owned).collect(),
            result.into(),
            format!("line {line}"),
            names,
        )?;
        // Preserve the result's structural layout even when all its
        // annotations are concrete.
        let pattern = |annotation: super::Annotation| {
            if let Some(pattern) = annotation.pattern {
                return Ok(pattern.as_ref().clone());
            }
            products::parse_type_with_unit(&annotation.text, true)?.try_map(&mut |ty| {
                Kind::parse_at(ty, 0, names)
                    .map(Leaf::Concrete)
                    .ok_or_else(|| format!("line {line}: unknown type '{ty}'"))
            })
        };
        Ok(Some(Self {
            arguments: annotations
                .arguments
                .into_iter()
                .map(pattern)
                .collect::<Result<_, _>>()?,
            result: pattern(annotations.result)?,
        }))
    }

    pub(in crate::composite::scalars) fn input_kinds(
        &self,
        dimensions: Option<&Dimensions>,
    ) -> Result<Vec<Kind>, String> {
        self.arguments
            .iter()
            .enumerate()
            .map(|(i, pattern)| {
                resolve(pattern, dimensions)
                    .map(|layout| Kind::from_layout(&layout, |kind| Some(kind.clone())).unwrap())
                    .map_err(|error| format!("argument {}: {error}", i + 1))
            })
            .collect()
    }

    pub(in crate::composite::scalars) fn result_kinds(
        &self,
        dimensions: Option<&Dimensions>,
    ) -> Result<Layout<Kind>, String> {
        resolve(&self.result, dimensions)
    }

    pub(in crate::composite::scalars) fn bind(&self, args: &[Value]) -> Result<Dimensions, String> {
        let mut dimensions = Dimensions::default();
        for (i, (pattern, value)) in self.arguments.iter().zip(args).enumerate() {
            observe(
                pattern,
                value,
                &format!("argument {}", i + 1),
                &mut dimensions,
            )?;
        }
        Ok(dimensions)
    }
}

fn resolve(pattern: &Pattern, dimensions: Option<&Dimensions>) -> Result<Layout<Kind>, String> {
    fn kind(leaf: &Leaf, dimensions: Option<&Dimensions>) -> Result<Kind, String> {
        match leaf {
            Leaf::Concrete(kind) => Ok(kind.clone()),
            Leaf::Dense(element, axes) => {
                let shape = axes
                    .iter()
                    .map(|axis| match (axis, dimensions) {
                        (Axis::Fixed(n), _) => Ok(Some(*n)),
                        (Axis::Wildcard, _) | (Axis::Symbol(_), None) => Ok(None),
                        (Axis::Symbol(name), Some(dimensions)) => dimensions
                            .extent(name)
                            .map(|(n, _)| Some(*n))
                            .ok_or_else(|| {
                                format!("cannot infer Nat '{name}' from empty input axes")
                            }),
                    })
                    .collect::<Result<_, _>>()?;
                Ok(Kind::Dense(kind(element, dimensions)?.into(), shape))
            }
            Leaf::Type(_) | Leaf::Nominal(_) | Leaf::Applied(..) | Leaf::Collection(..) => {
                Err("entry requires concrete element types".into())
            }
        }
    }
    pattern.try_map(&mut |leaf| kind(leaf, dimensions))
}

fn observe(
    pattern: &Pattern,
    value: &Value,
    origin: &str,
    dimensions: &mut Dimensions,
) -> Result<(), String> {
    match pattern {
        Layout::Leaf(Leaf::Dense(_, axes)) => {
            let mut value = Some(value);
            for (axis, extent) in axes.iter().enumerate() {
                let Some(items) = value.and_then(Value::as_array) else {
                    break;
                };
                if let Axis::Symbol(name) = extent {
                    let here = format!("{origin} axis {axis}");
                    let actual = items.len();
                    if let Some((&expected, first)) = dimensions.extent(name) {
                        if expected != actual {
                            return Err(format!(
                                "Nat '{name}' from {first} is {expected}, but {here} has {actual}"
                            ));
                        }
                    } else {
                        dimensions.bind(name, Term::Nat(actual), here);
                    }
                }
                // Empty axes hide trailing extents. Another field can supply
                // their witness; JSON decoding checks all remaining rows
                // against the resolved dimensions after this pass.
                value = items.first();
            }
        }
        Layout::Tuple(items) => {
            if let Some(values) = value.as_array() {
                for (i, (pattern, value)) in items.iter().zip(values).enumerate() {
                    observe(pattern, value, &format!("{origin}.{i}"), dimensions)?;
                }
            }
        }
        Layout::Record(fields) => {
            for (key, pattern) in fields {
                if let Some(value) = value.get(key) {
                    observe(pattern, value, &format!("{origin}.{key}"), dimensions)?;
                }
            }
        }
        Layout::Leaf(_) => {}
    }
    Ok(())
}
