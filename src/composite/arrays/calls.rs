use super::*;
use crate::{SourceSpan, products::Layout};

pub(super) struct Signature {
    pub inputs: Vec<Input>,
    pub result: Layout<Input>,
    pub site: SourceSpan,
}

impl Signature {
    pub fn parse(ty: &str, site: SourceSpan) -> Result<Self, String> {
        let (args, result) = ty.split_once('→').ok_or("expected array inputs → output")?;
        let inputs = args
            .split('×')
            .map(|s| shape(s, false))
            .collect::<Result<Vec<_>, _>>()?;
        if inputs.len() > 64 {
            return Err("expected at most 64 array inputs".into());
        }
        let result = crate::products::parse_type(result)?.try_map(&mut |ty| {
            let output = shape(ty, true)?;
            for dim in &output.shape {
                if dim != "_"
                    && dim.parse::<usize>().is_err()
                    && !inputs.iter().any(|input| input.shape.contains(dim))
                {
                    return Err(format!("unbound output dimension '{dim}'"));
                }
            }
            Ok(output)
        })?;
        Ok(Self {
            inputs,
            result,
            site,
        })
    }

    pub fn check_parameters(&self, names: &[&str]) -> Result<(), String> {
        for dim in self.inputs.iter().flat_map(|arg| &arg.shape) {
            if names.contains(&dim.as_str()) {
                return Err(format!(
                    "line {}: dimension '{dim}' collides with a parameter",
                    self.site.line
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Extent {
    Fixed(usize),
    Axis(usize, usize),
}

impl Extent {
    fn label(self, slots: &[Shape]) -> String {
        match self {
            Self::Fixed(value) => value.to_string(),
            Self::Axis(slot, axis) => slots[slot][axis].clone(),
        }
    }

    fn value(self, extent: &impl Fn(usize, usize) -> usize) -> usize {
        match self {
            Self::Fixed(value) => value,
            Self::Axis(slot, axis) => extent(slot, axis),
        }
    }

    fn rust(self) -> String {
        match self {
            Self::Fixed(value) => value.to_string(),
            Self::Axis(slot, axis) => format!("v{slot}.shape[{axis}]"),
        }
    }
}

#[derive(Clone)]
struct Origin {
    declaration: SourceSpan,
    call: SourceSpan,
    parents: Vec<SourceSpan>,
}

impl Origin {
    fn failure(
        &self,
        operation: &str,
        message: String,
        related: &[SourceSpan],
    ) -> ExecutionFailure {
        let mut failure = ExecutionFailure::new(
            FailureClass::Diagnostic,
            operation,
            format!("line {}: {message}", self.call.line),
        );
        failure.declaration = Some(Box::new(self.declaration.clone()));
        failure.call = Some(Box::new(self.call.clone()));
        failure.related = related.iter().chain(&self.parents).cloned().collect();
        failure
    }
}

pub(super) struct Guard {
    left: Extent,
    right: Extent,
    detail: String,
    origin: Origin,
    related: Vec<SourceSpan>,
}

pub(super) struct Facts<'a> {
    pub slots: &'a mut [Shape],
    pub guards: &'a mut Vec<Guard>,
    pub refined: &'a mut BTreeMap<String, String>,
}

impl Facts<'_> {
    fn refine(&mut self, old: &str, new: &str) {
        for axis in self
            .slots
            .iter_mut()
            .flatten()
            .chain(self.refined.values_mut())
        {
            if axis == old {
                *axis = new.to_owned();
            }
        }
        self.refined.insert(old.to_owned(), new.to_owned());
    }
}

impl Guard {
    pub fn describe(&self, slots: &[Shape]) -> String {
        let axis = |extent: Extent| match extent {
            Extent::Axis(slot, axis) => format!("%{slot} axis {axis}"),
            Extent::Fixed(_) => extent.label(slots),
        };
        format!(
            "{} = {} ({})",
            axis(self.left),
            axis(self.right),
            self.detail
        )
    }

    pub fn check(&self, extent: &impl Fn(usize, usize) -> usize) -> Result<(), ExecutionFailure> {
        let left = self.left.value(extent);
        let right = self.right.value(extent);
        guard_extents(left, right, &self.detail).map_err(|message| {
            self.origin
                .failure("array_call_shape", message, &self.related)
        })
    }

    pub fn rust(&self, code: &mut String) {
        writeln!(
            code,
            "guard_extents({},{},{:?})?;",
            self.left.rust(),
            self.right.rust(),
            self.detail
        )
        .unwrap();
    }
}

struct Witness {
    extent: Extent,
    argument: String,
    span: SourceSpan,
}

pub(super) struct Frame<'a> {
    pub name: &'a str,
    signature: &'a Signature,
    dims: BTreeMap<String, Witness>,
    origin: Origin,
}

impl<'a> Frame<'a> {
    pub fn bindings(&self, slots: &[Shape]) -> Vec<String> {
        self.dims
            .iter()
            .map(|(name, value)| format!("{name} = {}", value.extent.label(slots)))
            .collect()
    }

    pub fn enter(
        (name, signature): (&'a str, &'a Signature),
        site: SourceSpan,
        parents: &[Self],
        args: Vec<(usize, SourceSpan)>,
        names: &[&str],
        entry: &Input,
        facts: &mut Facts<'_>,
    ) -> Result<Self, ExecutionFailure> {
        let origin = Origin {
            declaration: signature.site.clone(),
            call: site,
            parents: parents
                .iter()
                .rev()
                .map(|p| p.origin.call.clone())
                .collect(),
        };
        let mut frame = Self {
            name,
            signature,
            dims: BTreeMap::new(),
            origin,
        };
        for ((slot, span), (input, &name)) in
            args.into_iter().zip(signature.inputs.iter().zip(names))
        {
            let expected = input.label();
            if input.real != entry.real
                || input.single != entry.single
                || input.shape.len() != facts.slots[slot].len()
            {
                return Err(frame.origin.failure(
                    "array_call_type",
                    format!(
                        "argument {name} expects {expected}, got {}",
                        entry.label_shape(&facts.slots[slot])
                    ),
                    &[span],
                ));
            }
            if input.range.is_some() {
                return Err(frame.origin.failure(
                    "array_call_type",
                    "refined helper elements are unsupported".into(),
                    &[span],
                ));
            }
            for (axis, dim) in input.shape.iter().enumerate() {
                let extent = Extent::Axis(slot, axis);
                let argument = format!("{name} axis {axis}");
                if let Ok(value) = dim.parse() {
                    frame.equal(
                        Extent::Fixed(value),
                        extent,
                        format!("{argument} expects {dim}"),
                        vec![span.clone()],
                        facts,
                    )?;
                } else if let Some(first) = frame.dims.get(dim) {
                    frame.equal(
                        first.extent,
                        extent,
                        format!("{dim} from {} and {argument}", first.argument),
                        vec![first.span.clone(), span.clone()],
                        facts,
                    )?;
                } else {
                    frame.dims.insert(
                        dim.clone(),
                        Witness {
                            extent,
                            argument,
                            span: span.clone(),
                        },
                    );
                }
            }
        }
        Ok(frame)
    }

    fn equal(
        &self,
        left: Extent,
        right: Extent,
        detail: String,
        related: Vec<SourceSpan>,
        facts: &mut Facts<'_>,
    ) -> Result<(), ExecutionFailure> {
        let a = left.label(facts.slots);
        let b = right.label(facts.slots);
        if a == b {
            return Ok(());
        }
        let fixed_a = a.parse::<usize>().is_ok();
        let fixed_b = b.parse::<usize>().is_ok();
        if fixed_a && fixed_b || crate::source::identifier(&a) && crate::source::identifier(&b) {
            return Err(self.origin.failure(
                "array_call_shape",
                format!("{detail}: {a} conflicts with {b}"),
                &related,
            ));
        }
        facts.guards.push(Guard {
            left,
            right,
            detail,
            origin: self.origin.clone(),
            related,
        });
        // The guard runs before every subsequent operation. Its equality is
        // evidence for later inference in this strict, straight-line graph.
        let (old, new) = if fixed_b || !fixed_a && crate::source::identifier(&b) {
            (&a, &b)
        } else {
            (&b, &a)
        };
        facts.refine(old, new);
        Ok(())
    }

    pub fn finish(
        self,
        result: &Layout<usize>,
        entry: &Input,
        facts: &mut Facts<'_>,
    ) -> Result<(), ExecutionFailure> {
        let mut failure = None;
        if result.matches(&self.signature.result, &mut |&slot, output| {
            if output.real != entry.real
                || output.single != entry.single
                || output.shape.len() != facts.slots[slot].len()
            {
                return false;
            }
            for (axis, dim) in output
                .shape
                .iter()
                .enumerate()
                .filter(|(_, dim)| *dim != "_")
            {
                let (expected, related) = if let Ok(value) = dim.parse() {
                    (Extent::Fixed(value), vec![])
                } else {
                    let first = &self.dims[dim];
                    (first.extent, vec![first.span.clone()])
                };
                if let Err(error) = self.equal(
                    expected,
                    Extent::Axis(slot, axis),
                    format!("result axis {axis} expects {dim}"),
                    related,
                    facts,
                ) {
                    failure = Some(error);
                    return false;
                }
            }
            true
        }) {
            Ok(())
        } else {
            Err(failure.unwrap_or_else(|| {
                self.origin.failure(
                    "array_call_type",
                    format!(
                        "helper result expects {}, inferred {}",
                        self.signature.result.label(&Input::label),
                        result.label(&|id| entry.label_shape(&facts.slots[*id]))
                    ),
                    &[],
                )
            }))
        }
    }

    pub fn reshape_axes(
        &self,
        axes: &mut Shape,
        slots: &[Shape],
    ) -> Result<Vec<(String, Extent)>, String> {
        let mut runtime = vec![];
        for axis in axes
            .iter_mut()
            .filter(|axis| *axis != "_" && axis.parse::<usize>().is_err())
        {
            let binding = self
                .dims
                .get(axis)
                .ok_or_else(|| format!("unknown helper reshape dimension {axis}"))?;
            *axis = binding.extent.label(slots);
            if axis.parse::<usize>().is_err() {
                runtime.push((axis.clone(), binding.extent));
            }
        }
        Ok(runtime)
    }
}

pub(super) fn runtime_bindings(
    axes: &[(String, Extent)],
    extent: &impl Fn(usize, usize) -> usize,
    env: &Bindings,
) -> Bindings {
    let mut local = env.clone();
    local.extend(
        axes.iter()
            .map(|(name, axis)| (name.clone(), axis.value(extent))),
    );
    local
}

pub(super) fn rust_bindings(axes: &[(String, Extent)], code: &mut String) {
    code.push_str("let mut local=env.clone();\n");
    for (name, extent) in axes {
        writeln!(code, "local.insert({name:?}.into(),{});", extent.rust()).unwrap();
    }
}
