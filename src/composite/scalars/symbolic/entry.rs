//! Named extents on the JSON boundary of a scalar/array product.
use super::{Axis, Helper, Kind, Leaf, Pattern, TypeNames, products::Layout};
use crate::{
    products,
    symbols::{Extents, Term},
};
use serde_json::Value;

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

/// A dense type with `_` for each extent it names, or `None` without any.
pub(in crate::composite::scalars) fn without_names(ty: &str) -> Option<String> {
    let words = ty.split_whitespace().collect::<Vec<_>>();
    let (head, extents) = words.split_at_checked(2)?;
    if !dense_type(ty) || !extents.iter().any(|word| crate::source::identifier(word)) {
        return None;
    }
    let extents = extents.iter().map(|word| match word {
        word if crate::source::identifier(word) => "_",
        word => word,
    });
    Some(
        head.iter()
            .copied()
            .chain(extents)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

type Dimensions = Extents<usize, String>;

/// One axis of a dense value that a signature names.
pub(in crate::composite::scalars) struct NamedExtent {
    /// The product fields that lead to the value.
    pub(in crate::composite::scalars) path: Vec<usize>,
    pub(in crate::composite::scalars) axis: usize,
    pub(in crate::composite::scalars) rank: usize,
    pub(in crate::composite::scalars) name: String,
}

fn named_extents(pattern: &Pattern) -> Vec<NamedExtent> {
    fn collect<'a>(pattern: &'a Pattern, path: &mut Vec<usize>, names: &mut Vec<NamedExtent>) {
        let mut fields = |items: &mut dyn Iterator<Item = &'a Pattern>| {
            for (at, item) in items.enumerate() {
                path.push(at);
                collect(item, path, names);
                path.pop();
            }
        };
        match pattern {
            Layout::Tuple(items) => fields(&mut items.iter()),
            Layout::Record(items) => fields(&mut items.iter().map(|(_, item)| item)),
            Layout::Leaf(Leaf::Dense(_, axes)) => {
                names.extend(axes.iter().enumerate().filter_map(|(axis, extent)| {
                    let Axis::Symbol(name) = extent else {
                        return None;
                    };
                    Some(NamedExtent {
                        path: path.clone(),
                        axis,
                        rank: axes.len(),
                        name: name.clone(),
                    })
                }));
            }
            // An entry names extents only in its own products.
            Layout::Leaf(_) => {}
        }
    }
    let mut names = Vec::new();
    collect(pattern, &mut Vec::new(), &mut names);
    names
}

pub(in crate::composite::scalars) struct Entry {
    arguments: Vec<Pattern>,
    result: Pattern,
}

impl Entry {
    pub(in crate::composite::scalars) fn native_input(&self, dims: bool) -> String {
        use std::fmt::Write;
        let mut code = format!(
            "let args = json::parse_arguments(raw, {}).map_err(argument_failure)?;\nlet mut dims = json::Dimensions::new();\n",
            self.arguments.len()
        );
        if dims {
            let mut names: Vec<_> = self.input_names().into_iter().flatten().collect();
            names.sort_by(|a, b| a.name.cmp(&b.name));
            names.dedup_by(|a, b| a.name == b.name);
            for NamedExtent { name, .. } in names {
                writeln!(code, "if let Some(&n) = given.get({name:?}) {{ dims.insert({name:?}, (n, \"--dims\".into())); }}").unwrap();
            }
        }
        for (index, pattern) in self.arguments.iter().enumerate() {
            emit_observations(
                pattern,
                &format!("args.get({index})"),
                &format!("argument {}", index + 1),
                &mut code,
            );
        }
        let kinds = self
            .arguments
            .iter()
            .map(native_kind)
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            code,
            "let values = json::decode_arguments(&args, &[{kinds}]).map_err(admission)?;"
        )
        .unwrap();
        code
    }

    pub(in crate::composite::scalars) fn native_outputs<T>(
        &self,
        layout: &Layout<T>,
    ) -> Vec<String> {
        let mut kinds = Vec::new();
        assert!(layout.matches_subtrees(&self.result, &mut |_, subtree| {
            kinds.push(native_kind(subtree));
            true
        }));
        kinds
    }

    pub(in crate::composite::scalars) fn parse(
        args: &str,
        result: &str,
        line: usize,
        names: &TypeNames,
    ) -> Result<Option<Self>, String> {
        let arguments: Vec<_> = products::split(args, '×').collect();
        if arguments
            .iter()
            .copied()
            .chain([result])
            .all(|ty| Kind::parse_at(ty, names).is_some())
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
            &[],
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
                Kind::parse_at(ty, names)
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

    /// The named extents of every argument.
    pub(in crate::composite::scalars) fn input_names(&self) -> Vec<Vec<NamedExtent>> {
        self.arguments.iter().map(named_extents).collect()
    }

    /// The same for every output of this layout.
    pub(in crate::composite::scalars) fn result_names<T>(
        &self,
        layout: &Layout<T>,
    ) -> Vec<Vec<NamedExtent>> {
        let mut names = Vec::new();
        assert!(layout.matches_subtrees(&self.result, &mut |_, subtree| {
            names.push(named_extents(subtree));
            true
        }));
        names
    }

    pub(in crate::composite::scalars) fn bind(
        &self,
        args: &[Value],
        lengths: &crate::vector_input::Lengths,
    ) -> Result<Dimensions, String> {
        let mut dimensions = Dimensions::default();
        for (name, &length) in lengths {
            dimensions.bind(name, Term::Nat(length), "--dims".into());
        }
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

fn native_kind(pattern: &Pattern) -> String {
    match pattern {
        Layout::Leaf(Leaf::Concrete(kind)) => kind.rust(),
        Layout::Leaf(Leaf::Dense(element, axes)) => {
            let Leaf::Concrete(element) = element.as_ref() else {
                unreachable!("entry element type was resolved")
            };
            let axes = axes
                .iter()
                .map(|axis| match axis {
                    Axis::Fixed(n) => format!("Some({n})"),
                    Axis::Wildcard => "None".into(),
                    Axis::Symbol(name) => {
                        format!("Some(json::extent(&dims, {name:?}).map_err(admission)?)")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("Kind::Dense(({}).into(), [{axes}].into())", element.rust())
        }
        Layout::Tuple(items) => {
            let items = items.iter().map(native_kind).collect::<Vec<_>>().join(", ");
            format!("Kind::Tuple(vec![{items}].into())")
        }
        Layout::Record(fields) => {
            let fields = fields
                .iter()
                .map(|(name, child)| format!("({name:?}.into(), {})", native_kind(child)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Kind::Record(vec![{fields}].into())")
        }
        _ => unreachable!("entry requires concrete element types"),
    }
}

fn emit_observations(pattern: &Pattern, value: &str, origin: &str, code: &mut String) {
    use std::fmt::Write;
    match pattern {
        Layout::Leaf(Leaf::Dense(_, axes)) => {
            let names = axes
                .iter()
                .map(|axis| match axis {
                    Axis::Symbol(name) => format!("Some({name:?})"),
                    _ => "None".into(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(code, "json::observe_dims({value}, &[{names}], {origin:?}, &mut dims).map_err(admission)?;").unwrap();
        }
        Layout::Tuple(items) => {
            for (i, child) in items.iter().enumerate() {
                emit_observations(
                    child,
                    &format!("{value}.and_then(|v| v.items()?.get({i}))"),
                    &format!("{origin}.{i}"),
                    code,
                );
            }
        }
        Layout::Record(fields) => {
            for (key, child) in fields {
                emit_observations(
                    child,
                    &format!("{value}.and_then(|v| v.field({key:?}))"),
                    &format!("{origin}.{key}"),
                    code,
                );
            }
        }
        Layout::Leaf(_) => {}
    }
}

fn resolve(pattern: &Pattern, dimensions: Option<&Dimensions>) -> Result<Layout<Kind>, String> {
    fn kind(leaf: &Leaf, dimensions: Option<&Dimensions>) -> Result<Kind, String> {
        match leaf {
            Leaf::Concrete(kind) => Ok(kind.clone()),
            // Only a call has this.
            Leaf::Whole => Ok(Kind::INT),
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

super::super::stored::stored! { struct Entry { arguments, result } }
