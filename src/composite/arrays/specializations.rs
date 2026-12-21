//! Out-of-line code for repeated, straight-line CPU array helpers. Graph
//! slots and source sites stay per call, including every intermediate used
//! by reverse mode. This table never caches a result.
use super::{ArrayPath, ArrayPrecision, Shape, Step, calls::Guard, located};
use crate::{
    ExecutionFailure, FailureClass,
    parser::{ArrayExpansion, CodeOrigin},
};
use std::{cmp::Reverse, collections::BTreeMap, fmt::Write, ops::Range};

const MAX_TEMPLATE_STEPS: usize = 32;
const MAX_SPECIALIZATIONS: usize = 512;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Axis {
    Fixed(usize),
    Symbol(usize),
    Derived(String),
}

// The enclosing plan fixes the element kind and dimensional contracts. The
// table is local to the optimized, checked CPU emitter and admits only pure,
// guard-free code. Canonicalize symbolic extents while retaining their equalities.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    resolved: CodeOrigin,
    axes: Vec<Vec<Axis>>,
    expressions: Vec<String>,
}

struct Template {
    expressions: Vec<String>,
    paths: Vec<ArrayPath>,
    uses: usize,
}

pub(super) struct Invocation {
    template: usize,
    pub body: Range<usize>,
    arguments: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Plan {
    templates: Vec<Template>,
    invocations: BTreeMap<usize, Invocation>,
}

impl Plan {
    pub fn new(
        expansions: Vec<ArrayExpansion>,
        steps: &[Step],
        shapes: &[Shape],
        guards: &BTreeMap<usize, Vec<Guard>>,
    ) -> Result<Self, ExecutionFailure> {
        let mut plan = Self::default();
        let mut keys = BTreeMap::new();
        let mut candidates = Vec::new();
        for expansion in expansions {
            let body = expansion.body;
            if body.len() > MAX_TEMPLATE_STEPS
                || guards.range(body.start + 1..body.end).next().is_some()
            {
                continue;
            }
            let mut arguments = Vec::new();
            let body_steps = &steps[body.clone()];
            let Some(expressions) = body_steps
                .iter()
                .map(|step| {
                    step.native_expr(
                        |id| {
                            if id > body.start {
                                format!("v{}", id - body.start)
                            } else {
                                // Preserve each operand position, including
                                // repeated reads of one immutable caller slot.
                                let index = arguments.len();
                                arguments.push(id);
                                format!("args[{index}]")
                            }
                        },
                        true,
                        "path",
                    )
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let mut symbols = BTreeMap::new();
            let axes = arguments
                .iter()
                .copied()
                .chain(body.start + 1..=body.end)
                .map(|id| {
                    shapes[id]
                        .iter()
                        .map(|extent| match extent.parse() {
                            Ok(n) => Axis::Fixed(n),
                            Err(_) if crate::source::identifier(extent) => {
                                let next = symbols.len();
                                Axis::Symbol(*symbols.entry(extent).or_insert(next))
                            }
                            Err(_) => Axis::Derived(extent.clone()),
                        })
                        .collect()
                })
                .collect();
            let next = plan.templates.len();
            let template = match keys.entry(Key {
                resolved: expansion.code,
                axes,
                expressions,
            }) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    if next == MAX_SPECIALIZATIONS {
                        let mut failure = ExecutionFailure::new(
                            FailureClass::ResourceLimit,
                            "specialization",
                            format!(
                                "line {}: optimized CPU array code exceeds {MAX_SPECIALIZATIONS} specializations",
                                expansion.site.line
                            ),
                        )
                        .with_counts("specializations", next + 1, MAX_SPECIALIZATIONS);
                        failure.call = Some(Box::new(expansion.site));
                        return Err(failure);
                    }
                    plan.templates.push(Template {
                        expressions: entry.key().expressions.clone(),
                        paths: body_steps
                            .iter()
                            .map(|step| step.op.initial_path())
                            .collect(),
                        uses: 0,
                    });
                    *entry.insert(next)
                }
            };
            // A region that already reuses values stays inline so the normal
            // per-slot sharing and allocation behavior is unchanged.
            if body_steps.iter().all(|step| step.shared_forward.is_none()) {
                plan.templates[template].uses += 1;
                candidates.push(Invocation {
                    template,
                    body,
                    arguments,
                });
            }
        }
        // Prefer the outer reusable region at a boundary, in execution order.
        candidates.sort_by_key(|call| (call.body.start, Reverse(call.body.end)));
        let mut selected = vec![0; plan.templates.len()];
        let mut end = 0;
        for call in candidates {
            if call.body.start >= end && plan.templates[call.template].uses >= 2 {
                end = call.body.end;
                selected[call.template] += 1;
                plan.invocations.insert(call.body.start, call);
            }
        }
        plan.invocations
            .retain(|_, call| selected[call.template] >= 2);
        Ok(plan)
    }

    pub fn at(&self, start: usize) -> Option<&Invocation> {
        self.invocations.get(&start)
    }

    pub fn describe(&self, out: &mut String) {
        for call in self.invocations.values() {
            write!(
                out,
                "\n  CPU code specialization {} at %{}..%{} (uses this call's arguments)",
                call.template + 1,
                call.body.start + 1,
                call.body.end,
            )
            .unwrap();
        }
    }

    pub fn rust(
        &self,
        out: &mut String,
        observed: bool,
        precision: ArrayPrecision,
        prefixed: bool,
    ) {
        let templates = self
            .invocations
            .values()
            .map(|call| call.template)
            .collect::<std::collections::BTreeSet<_>>();
        for index in templates {
            let template = &self.templates[index];
            let types = "Tensor<Scalar>,".repeat(template.expressions.len());
            let recording = if observed {
                ",base:usize,recorder:&mut impl RecordArray"
            } else {
                ""
            };
            writeln!(
                out,
                "#[inline(never)]\nfn helper_{index}(args:&[&Tensor<Scalar>],sites:&[(Site,&str,usize)]{recording})->Result<({types}),NativeFailure>{{"
            )
            .unwrap();
            if !observed {
                writeln!(out, "let path=&mut ();").unwrap();
            }
            for (i, expr) in template.expressions.iter().enumerate() {
                let step = i + 1;
                let work = located(
                    expr.clone(),
                    &format!("sites[{i}].0"),
                    &format!("sites[{i}].1"),
                    &format!("sites[{i}].2"),
                    prefixed,
                );
                let work = if observed {
                    let initial = template.paths[i];
                    format!(
                        "recorder.measure(ArraySite::Step(base+{step}),ArrayPrecision::{precision:?},ArrayPath::{initial:?},|path|{work})"
                    )
                } else {
                    work
                };
                writeln!(out, "let v{step}={work}?;").unwrap();
            }
            writeln!(out, "Ok({})}}", tuple(1..template.expressions.len() + 1)).unwrap();
        }
    }
}

impl Invocation {
    pub fn rust(
        &self,
        out: &mut String,
        sites: impl Iterator<Item = (String, String, usize)>,
        recorder: Option<&str>,
    ) {
        let arguments = self
            .arguments
            .iter()
            .map(|id| format!("&v{id}"))
            .collect::<Vec<_>>()
            .join(",");
        let sites = sites
            .map(|(site, prefix, line)| format!("({site},{prefix:?},{line})"))
            .collect::<Vec<_>>()
            .join(",");
        let destinations = tuple(self.body.start + 1..self.body.end + 1);
        let recording = recorder.map_or_else(String::new, |recorder| {
            format!(",{},{recorder}", self.body.start)
        });
        writeln!(
            out,
            "let {destinations}=helper_{}(&[{arguments}],&[{sites}]{recording})?;",
            self.template
        )
        .unwrap();
    }
}

fn tuple(slots: Range<usize>) -> String {
    let mut out = String::from("(");
    for slot in slots {
        write!(out, "v{slot},").unwrap();
    }
    out.push(')');
    out
}
