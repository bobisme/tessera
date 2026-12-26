use super::*;
use crate::{
    SourceSpan,
    products::Layout,
    symbols::{self, Extents, Term},
};

// The linker assigns one name per resolved definition. Within one plan the
// element kind is fixed; the ordered slots and their inferred axes identify
// the remaining specialization.
type Specialization = (String, Vec<(usize, Shape)>);

pub(super) struct Invocation {
    pub name: String,
    pub declaration: SourceSpan,
    pub site: SourceSpan,
    pub parent: Option<usize>,
    pub operands: Vec<(usize, Shape)>,
    pub bindings: Vec<String>,
    pub start: usize,
    pub guard_count: usize,
    pub result: Option<(usize, Layout<usize>)>,
    pub shared: Option<usize>,
}

impl Invocation {
    pub fn finish(
        invocations: &mut [Self],
        current: usize,
        result: Layout<usize>,
        steps: &mut [Step],
        completed: &mut BTreeMap<Specialization, usize>,
        guard_count: usize,
    ) {
        let call = &mut invocations[current];
        call.result = Some((steps.len(), result));
        // Arguments have already been evaluated and checked in source order.
        // Reuse only a completed body with no guards, reverse calls, maps or explicit copies.
        // Keep distinct graph slots/rules for the reverse pass: coalescing
        // adjoints could change floating point rounding or the first failure.
        if guard_count != call.guard_count
            || steps[call.start..].iter().any(|step| {
                matches!(step.op, Grad(_) | MapInput { .. } | Compact)
                    || step.broadcast_check.is_some()
            })
        {
            return;
        }
        let key = (call.name.clone(), call.operands.clone());
        match completed.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(current);
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                let original = *entry.get();
                let start = call.start;
                let previous = invocations[original].start;
                let previous_end = invocations[original].result.as_ref().unwrap().0;
                if previous_end - previous != steps.len() - start {
                    return;
                }
                invocations[current].shared = Some(original);
                for (offset, step) in steps[start..].iter_mut().enumerate() {
                    step.shared_forward = Some(previous + offset + 1);
                }
            }
        }
    }

    pub fn describe(
        &self,
        text: &mut String,
        index: usize,
        linked: Option<&crate::modules::Linked>,
    ) {
        let location = |site: &SourceSpan| {
            let mapped = linked.and_then(|source| source.observation_span(site));
            let site = mapped.as_ref().unwrap_or(site);
            let file = site
                .file
                .as_ref()
                .map_or_else(String::new, |p| format!("{}:", p.display()));
            format!("{file}{} bytes {}..{}", site.line, site.start, site.end)
        };
        let definition = linked
            .and_then(|source| source.definition_label(&self.name))
            .map_or_else(
                || format!("{} at line {}", self.name, self.declaration.line),
                str::to_owned,
            );
        let inputs = self
            .operands
            .iter()
            .map(|(slot, _)| format!("%{slot}"))
            .collect::<Vec<_>>()
            .join(", ");
        let result = self
            .result
            .as_ref()
            .unwrap()
            .1
            .label(&|slot| format!("%{slot}"));
        write!(
            text,
            "\n  call {}: {definition} ({inputs}) → {result}; invoked at {}",
            index + 1,
            location(&self.site)
        )
        .unwrap();
        if let Some(parent) = self.parent {
            write!(text, "; inside call {}", parent + 1).unwrap();
        }
        if let Some(shared) = self.shared {
            write!(text, "; CPU forward shares call {}", shared + 1).unwrap();
        }
    }
}

pub(super) struct Signature {
    pub inputs: Vec<Input>,
    pub result: Layout<Input>,
    pub site: SourceSpan,
}

impl Signature {
    pub fn parse(ty: &str, site: SourceSpan) -> Result<Self, Refusal> {
        let (args, result) = ty.split_once('→').ok_or("expected array inputs → output")?;
        let inputs = args
            .split('×')
            .map(|ty| {
                shape(ty, false).map_err(|message| {
                    // Arrays need a name or a number for every input extent.
                    if ty.split([' ', ',', '[', ']']).any(|dim| dim == "_")
                        && scalars::known_type(ty)
                    {
                        Refusal::missing(message)
                    } else {
                        message.into()
                    }
                })
            })
            .collect::<Result<Vec<_>, Refusal>>()?;
        if inputs.len() > 64 {
            return Err("expected at most 64 array inputs".into());
        }
        let mut scope = symbols::Scope::default();
        for (i, input) in inputs.iter().enumerate() {
            for dim in input.shape.iter().flat_map(|axis| axis.split('*')) {
                if dim.parse::<usize>().is_err() {
                    scope.use_symbol(
                        dim,
                        symbols::Kind::Nat,
                        format!("argument {}", i + 1),
                        true,
                    )?;
                }
            }
        }
        let result = crate::products::parse_type(result)?.try_map(&mut |ty| {
            let output = shape(ty, true).map_err(|message| {
                if scalars::known_type(ty) {
                    Refusal::MissingType(message.into())
                } else {
                    message.into()
                }
            })?;
            for dim in output.shape.iter().flat_map(|axis| axis.split('*')) {
                if dim != "_" && dim.parse::<usize>().is_err() {
                    scope.use_symbol(dim, symbols::Kind::Nat, "result".into(), false)?;
                }
            }
            Ok::<_, Refusal>(output)
        })?;
        Ok(Self {
            inputs,
            result,
            site,
        })
    }

    pub fn check_parameters(&self, names: &[&str]) -> Result<(), String> {
        for dim in self
            .inputs
            .iter()
            .flat_map(|arg| &arg.shape)
            .flat_map(|axis| axis.split('*'))
        {
            if names.contains(&dim) {
                return Err(format!(
                    "line {}: dimension '{dim}' collides with a parameter",
                    self.site.line
                ));
            }
        }
        Ok(())
    }

    pub fn check_helper_products(&self) -> Result<(), String> {
        let check = |input: &Input| input.shape.iter().all(|axis| !axis.contains('*'));
        if self.inputs.iter().all(check) && self.result.matches(&self.result, &mut |a, _| check(a))
        {
            Ok(())
        } else {
            Err("product extents in helper signatures are unsupported".into())
        }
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

    pub(super) fn value(self, extent: &impl Fn(usize, usize) -> usize) -> usize {
        match self {
            Self::Fixed(value) => value,
            Self::Axis(slot, axis) => extent(slot, axis),
        }
    }

    pub(super) fn rust(self) -> String {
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
    pub(super) fn extents(&self) -> [Extent; 2] {
        [self.left, self.right]
    }

    /// The failure of two extents, each a number or what stands for one.
    pub(super) fn failure(&self, left: &str, right: &str) -> ExecutionFailure {
        let message = format!("{}: {left} conflicts with {right}", self.detail);
        let error = TensorFailure::bounds(message);
        let mut failure =
            self.origin
                .failure("array_call_shape", error.to_string(), &self.related);
        failure.class = error.class();
        failure
    }

    pub(super) fn launcher_parts(
        &self,
        placeholder: &str,
    ) -> (Extent, Extent, &str, ExecutionFailure) {
        (
            self.left,
            self.right,
            &self.detail,
            self.origin
                .failure("array_call_shape", placeholder.into(), &self.related),
        )
    }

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
        guard_extents(left, right, &self.detail).map_err(|error| {
            let mut failure =
                self.origin
                    .failure("array_call_shape", error.to_string(), &self.related);
            failure.class = error.class();
            failure
        })
    }

    pub fn rust(&self, sites: &super::super::native::Sites<'_>, prefixed: bool) -> String {
        let failure = self
            .origin
            .failure("array_call_shape", String::new(), &self.related);
        let line = self.origin.call.line;
        let prefix = sites.line_prefix(line);
        // The interpreter follows a shape message with its source locations.
        let suffix = sites.0.map_or_else(String::new, |linked| {
            let message = linked.execution_failure(failure.clone()).message;
            message
                .strip_prefix(&prefix)
                .unwrap_or_default()
                .to_owned()
        });
        let site = sites.failure_site(failure);
        let location = if prefixed {
            format!("with_message_prefix({prefix:?})")
        } else {
            format!("with_json_message_affixes({prefix:?},{suffix:?}).with_display_line({line})")
        };
        format!(
            "guard_extents({},{},{:?}).map_err(|e|tensor_failure(e,{site},None).{location})",
            self.left.rust(),
            self.right.rust(),
            self.detail
        )
    }
}

struct Witness {
    argument: String,
    span: SourceSpan,
}

pub(super) struct Frame<'a> {
    pub name: &'a str,
    signature: &'a Signature,
    dims: Extents<Extent, Witness>,
    origin: Origin,
}

impl<'a> Frame<'a> {
    pub fn bindings(&self, slots: &[Shape]) -> Vec<String> {
        self.dims
            .extents()
            .map(|(name, extent)| format!("{name} = {}", extent.label(slots)))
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
            dims: Extents::default(),
            origin,
        };
        for ((slot, span), (input, &name)) in
            args.into_iter().zip(signature.inputs.iter().zip(names))
        {
            let expected = input.label();
            if !input.same_numbers(entry)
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
                } else if let Some((&expected, first)) = frame.dims.extent(dim) {
                    frame.equal(
                        expected,
                        extent,
                        format!("{dim} from {} and {argument}", first.argument),
                        vec![first.span.clone(), span.clone()],
                        facts,
                    )?;
                } else {
                    frame.dims.bind(
                        dim,
                        Term::Nat(extent),
                        Witness {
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
            if !output.same_numbers(entry)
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
                    let (&extent, first) = self.dims.extent(dim).expect("input dimension");
                    (extent, vec![first.span.clone()])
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
            if axis.contains('*') {
                return Err("product extents in helper reshape are unsupported".into());
            }
            let (&extent, _) = self
                .dims
                .extent(axis)
                .ok_or_else(|| format!("unknown helper reshape dimension {axis}"))?;
            *axis = extent.label(slots);
            if axis.parse::<usize>().is_err() {
                runtime.push((axis.clone(), extent));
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
