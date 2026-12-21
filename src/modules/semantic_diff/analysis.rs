use super::{
    DefinitionId, Location, hash,
    inventory::{Declaration, Inventory},
};
use crate::{FailureClass, modules::interface, source};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Default, Serialize)]
pub struct Facts {
    pub contracts: Option<Contracts>,
    pub capabilities: Option<Value>,
    pub suspension: Option<Value>,
    pub schema: Option<Schema>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Contracts {
    pub signature: Option<String>,
    pub declared: Vec<String>,
    pub inferred_requirements: BTreeSet<String>,
    pub inferred_shape_bindings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Schema {
    pub format: &'static str,
    pub version: u32,
    pub layout: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Plan {
    Available {
        frontend: &'static str,
        summary_id: String,
        /// Compiler slot order, including slots without a catalogue entry.
        primitives: Vec<Option<String>>,
        checked_failure_candidates: Vec<FailureSite>,
        /// Multi-use slots in the integer planner's graph, when available.
        shared_slots: Option<Vec<usize>>,
    },
    Unknown {
        reason: &'static str,
    },
    NotApplicable,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct FailureSite {
    pub slot: usize,
    pub classes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Diagnostics {
    pub before: Vec<Diagnostic>,
    pub after: Vec<Diagnostic>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Diagnostic {
    pub site: Location,
    pub definition: Option<DefinitionId>,
    pub severity: &'static str,
    pub class: &'static str,
    pub detail: &'static str,
}

impl Diagnostics {
    pub(super) fn new(old: &Inventory<'_>, new: &Inventory<'_>) -> Self {
        Self {
            before: warnings(old),
            after: warnings(new),
        }
    }

    pub(super) fn finish(&mut self) {
        for items in [&mut self.before, &mut self.after] {
            items.sort_unstable();
            items.dedup();
        }
    }
}

fn warnings(inv: &Inventory<'_>) -> Vec<Diagnostic> {
    let mut out = vec![];
    for (file, resolved) in &inv.project.files {
        if resolved.package_root == crate::modules::stdlib::root() {
            continue;
        }
        out.extend(resolved.warnings.iter().map(|warning| Diagnostic {
            site: inv.location(file, warning.site.line + 1, warning.site.start + 1),
            definition: None,
            severity: "warning",
            class: "prelude_shadowing",
            detail: "declaration shadows a prelude name",
        }));
        out.extend(resolved.confusables.iter().map(|(span, _)| Diagnostic {
            site: inv.location(file, span.line + 1, span.start + 1),
            definition: None,
            severity: "warning",
            class: "confusable_identifier",
            detail: "identifier is visually confusable with another spelling in scope",
        }));
    }
    out
}

pub(super) fn inspect(
    inv: &Inventory<'_>,
    declaration: &Declaration,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Facts, Plan) {
    let project = inv.project;
    let target = &declaration.target;
    let name = target.definition.as_deref().unwrap();
    let file = &target.module;
    let def = project.definition(target).unwrap();
    let id = DefinitionId {
        package: declaration.site.package.clone(),
        file: declaration.site.file.clone(),
        name: name.to_owned(),
    };
    let mut facts = Facts::default();
    if let Ok(item) = project.interface_item(file, name, true, true) {
        facts.schema = item.codec.map(|codec| Schema {
            format: codec.format(),
            version: codec.version(),
            layout: codec.layout(),
        });
        if let interface::Declaration::Definition {
            expanded,
            inferred_signature,
            clauses,
            inferred_requirements,
            inferred_shape_bindings,
            effects,
            ..
        } = item.declaration
        {
            facts.contracts = Some(Contracts {
                signature: expanded.or(inferred_signature).map(|s| normalize(&s)),
                declared: clauses.iter().map(|p| normalize(&p.text)).collect(),
                inferred_requirements,
                inferred_shape_bindings,
            });
            let mut summary = serde_json::to_value(effects).expect("serializable effect summary");
            let mut suspension = serde_json::Map::new();
            for key in [
                "no_suspend",
                "suspension_summary",
                "latent_stream_suspension_summary",
            ] {
                if let Some(value) = summary.as_object_mut().unwrap().remove(key) {
                    suspension.insert(key.into(), value);
                }
            }
            facts.suspension = Some(Value::Object(suspension));
            facts.capabilities = Some(summary);
        }
    }
    if !declaration.executable {
        return (facts, Plan::NotApplicable);
    }
    let selected = file == &project.workspace.entry && name == "main";
    if !selected
        && !def.is_hole()
        && (project.check_symbolic_helper(file, def) == Ok(true)
            || project
                .with_expanded_signature(file, def)
                .and_then(|d| d.product_input())
                == Ok(true))
    {
        return (
            facts,
            Plan::Unknown {
                reason: "requires_call_site_specialization",
            },
        );
    }

    let result = project
        .link_definition_with_failure(file, def)
        .and_then(|linked| {
            let lint = |diagnostics: &mut Vec<_>, lints: &[String]| {
                for lint in lints {
                    let site = lint
                        .strip_prefix("line ")
                        .and_then(|part| part.split([',', ':']).next())
                        .and_then(|line| line.parse().ok())
                        .and_then(|line| linked.observation_fragment(line))
                        .and_then(|span| inv.span(span))
                        .unwrap_or_else(|| declaration.site.clone());
                    diagnostics.push(Diagnostic {
                        site,
                        definition: Some(id.clone()),
                        severity: "warning",
                        class: "unused_result",
                        detail: "unused Result; handle it or call discard",
                    });
                }
            };
            if let Some(plan) = linked.ordered_plan()? {
                lint(diagnostics, plan.lints());
                if plan.scalar_plan().has_secret_data() {
                    return Ok(Plan::Unknown {
                        reason: "classified_plan_withheld",
                    });
                }
                return Ok(plan_summary(
                    "ordered_scalar",
                    plan.explain(),
                    plan.primitive_plan(),
                    None,
                ));
            }
            if !linked.requires_linked_scalars()
                && (crate::report_header(&linked.source)
                    || !crate::composite::Program::uses_extensions(&linked.source))
            {
                let graph = crate::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
                let shared_slots = graph
                    .use_counts()
                    .iter()
                    .enumerate()
                    .filter_map(|(slot, &count)| (count > 1).then_some(slot))
                    .collect();
                return Ok(plan_summary(
                    "integer_graph",
                    graph.explain_plan().to_string(),
                    graph.primitive_plan(),
                    Some(shared_slots),
                ));
            }
            let program = linked
                .composite_program_with_failure()
                .map_err(|e| linked.execution_failure(e))?;
            lint(diagnostics, program.scalar_lints());
            if program
                .scalar_plan()
                .is_some_and(|plan| plan.has_secret_data())
            {
                return Ok(Plan::Unknown {
                    reason: "classified_plan_withheld",
                });
            }
            Ok(plan_summary(
                "pure",
                program.explain(),
                program.primitive_plan(),
                None,
            ))
        });
    let plan = match result {
        Ok(plan) => plan,
        Err(failure) => {
            let class = failure.class.as_str();
            let detail = match (failure.class, failure.operation.as_deref()) {
                (FailureClass::MissingImplementation, _) => {
                    "implementation is missing from this definition or a dependency"
                }
                (_, Some("array_call_shape")) => "array call has incompatible dimensions",
                (_, Some("array_call_type")) => "array call has incompatible types",
                _ => "no checked plan is available from the static frontend",
            };
            let site = failure
                .call
                .as_deref()
                .or(failure.declaration.as_deref())
                .and_then(|s| inv.span(s))
                .unwrap_or_else(|| declaration.site.clone());
            diagnostics.push(Diagnostic {
                site,
                definition: Some(id),
                severity: "unavailable",
                class,
                detail,
            });
            Plan::Unknown { reason: class }
        }
    };
    (facts, plan)
}

fn normalize(text: &str) -> String {
    source::scan(text)
        .tokens
        .into_iter()
        .filter(|t| !matches!(t.kind, source::Kind::Comment | source::Kind::Doc))
        .map(|t| &text[t.span])
        .collect::<Vec<_>>()
        .join(" ")
}

fn plan_summary(
    frontend: &'static str,
    text: String,
    plan: Value,
    shared_slots: Option<Vec<usize>>,
) -> Plan {
    let slots = plan["slots"].as_array().into_iter().flatten();
    let primitives: Vec<_> = slots
        .clone()
        .map(|slot| slot["primitive"]["name"].as_str().map(str::to_owned))
        .collect();
    let checked_failure_candidates = slots
        .enumerate()
        .filter_map(|(i, slot)| {
            let classes: Vec<_> = slot["primitive"]["failures"]
                .as_array()?
                .iter()
                .filter_map(|class| class.as_str().map(str::to_owned))
                .collect();
            (!classes.is_empty()).then_some(FailureSite {
                slot: i + 1,
                classes,
            })
        })
        .collect();
    match hash(
        "tessera semantic review plan summary v1",
        &(text, &primitives, &shared_slots),
    ) {
        Ok(summary_id) => Plan::Available {
            frontend,
            summary_id,
            primitives,
            checked_failure_candidates,
            shared_slots,
        },
        Err(_) => Plan::Unknown {
            reason: "unavailable_summary",
        },
    }
}
