//! Standalone composite backend. All identifiers in generated code are slot
//! numbers. Output labels enter the program only as escaped string literals.
use super::*;
use std::collections::{BTreeSet, HashSet};

const DRIVER: &str = r#"
fn main() -> std::process::ExitCode {
    native_main(|args| {
        let dims = match args {
            [] => "",
            [flag, dims] if flag == "--dims" => dims,
            _ => return Err(INPUT_SITE.fail(FailureClass::Diagnostic, "integer kernels take arguments from stdin")),
        };
        let input = native_stdin()?;
        let refuse = |why: String| INPUT_SITE.fail(FailureClass::Precondition, why);
        let (input, dims) = match vector_input::list_cells(&input, AXES, dims) {
            Some(list) => list.map_err(refuse)?,
            None => (input, dims.to_owned()),
        };
        let xs = input.split_whitespace().map(str::parse::<i64>).collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                let (line, word) = input.lines().enumerate()
                    .find_map(|(index, line)| {
                        line.split_whitespace().find(|word| word.parse::<i64>().is_err())
                            .map(|word| (index + 1, word))
                    })
                    .expect("failed integer input contains a rejected word");
                NativeFailure::new(FailureClass::Precondition, "input", error.to_string())
                    .with_json_message(format!("input - line {line}: expected i64, got '{word}'"))
            })?;
        vector_input::check_dims(xs.len(), AXES, &dims).map_err(refuse)?;
        match kernel(&xs) {
            Some(out) => Ok(out),
            None => checked_failure(&xs),
        }
    })
}
"#;

pub(super) struct Sites<'a>(pub(super) Option<&'a crate::modules::Linked>);

impl Sites<'_> {
    pub(super) fn line_prefix(&self, line: usize) -> String {
        let prefix = format!("line {line}: ");
        match self.0 {
            Some(linked) => linked.diagnostic(prefix),
            None => prefix,
        }
    }

    pub(super) fn site(
        &self,
        operation: &str,
        declaration: Option<SourceSpan>,
        call: Option<SourceSpan>,
    ) -> String {
        let failure = ExecutionFailure {
            declaration: declaration.map(Box::new),
            call: call.map(Box::new),
            ..ExecutionFailure::new(FailureClass::Diagnostic, operation, "")
        };
        self.failure_site(failure)
    }

    /// The complete diagnostic the interpreter reports for this failure.
    pub(super) fn remap(&self, failure: ExecutionFailure) -> ExecutionFailure {
        match self.0 {
            Some(linked) => linked.execution_failure(failure),
            None => failure,
        }
    }

    pub(super) fn failure_site(&self, failure: ExecutionFailure) -> String {
        let encode = |span: Option<Box<SourceSpan>>| {
            span.map(|span| serde_json::to_string(&span).expect("source span serialization"))
                .unwrap_or_default()
        };
        let failure = match self.0 {
            Some(linked) => linked.execution_failure(failure),
            None => failure,
        };
        let operation = failure
            .operation
            .as_deref()
            .expect("native failure operation");
        let related = failure
            .related
            .iter()
            .map(|span| serde_json::to_string(span).expect("related source span serialization"))
            .collect::<Vec<_>>();
        format!(
            "Site{{operation:{operation:?},declaration:{:?},call:{:?},related:&{related:?}}}",
            encode(failure.declaration),
            encode(failure.call),
        )
    }
}

/// Standalone Rust and the Tessera runtime components selected during emission.
/// The host linker may eliminate unused routines within a selected component.
#[derive(Default)]
pub struct CpuArtifact {
    pub rust: String,
    pub runtime_components: BTreeSet<&'static str>,
}

impl CpuArtifact {
    /// Link the same single-writer storage implementation used by Rust hosts.
    /// The generated driver must supply the workflow and codec identities.
    pub fn include_sqlite_journal(&mut self) {
        if !self.runtime_components.contains("sqlite_journal") {
            self.include(
                "sqlite_journal",
                &[
                    "\nmod observe {\n",
                    include_str!("../observe/policy.rs"),
                    "\n}\n#[allow(unexpected_cfgs)]\nmod journal {\n",
                    include_str!("../journal/common.rs"),
                    "\nmod sqlite {\n",
                    &include_str!("../journal/sqlite.rs").replace(
                        "include!(\"upgrade.rs\");",
                        include_str!("../journal/upgrade.rs"),
                    ),
                    "\n}\npub use sqlite::{Checkpoint, ConsumedEvent, Journal, RecoveryView, RetiredIntent};\n}\n",
                ],
            );
        }
    }

    /// Link the event-driven workflow storage for a generated standalone app.
    pub fn include_workflow_events(&mut self) {
        self.include_sqlite_journal();
        if !self.runtime_components.contains("workflow_events") {
            self.include(
                "workflow_events",
                &[
                    "\nmod workflow_events {\n",
                    include_str!("../workflow_events.rs"),
                    "\n}\n",
                ],
            );
        }
    }

    /// Define the reference count that the scalar runtime files import. The
    /// Rust compiler rejects `Rc` if any value could reach another thread.
    pub(super) fn include_shared(&mut self, threads: bool) {
        self.rust.push_str(if threads {
            "\nmod shared { pub(crate) use std::sync::Arc; }\n"
        } else {
            "\nmod shared { pub(crate) use std::rc::Rc as Arc; }\n"
        });
    }

    pub(super) fn include(&mut self, name: &'static str, sources: &[&str]) {
        self.runtime_components.insert(name);
        for source in sources {
            self.rust.push_str(source);
        }
    }

    pub(super) fn checked_stdio(&mut self) {
        self.include(
            "checked_stdio",
            &[
                include_str!("../failure_class.rs"),
                include_str!("native_failure.rs"),
                "\n#[allow(dead_code)]\npub mod vector_input {\n",
                include_str!("../vector_input.rs"),
                "\n}\n",
            ],
        );
    }

    /// `÷` of two whole numbers.
    pub(super) fn ratio(&mut self) {
        if !self.runtime_components.contains("ratio") {
            self.include(
                "ratio",
                &["\nmod ratio {\n", include_str!("../ratio.rs"), "}\n"],
            );
        }
    }

    /// `sum` and `product` of whole numbers.
    pub(super) fn totals(&mut self) {
        if !self.runtime_components.contains("totals") {
            self.include(
                "totals",
                &[
                    "\n#[allow(dead_code)]\nmod totals {\n",
                    include_str!("../../runtime/native_cpu/totals.rs"),
                    "}\n",
                ],
            );
        }
    }

    pub(super) fn array_view(&mut self) {
        self.include(
            "array_view",
            &[
                "\nmod array_view {\n",
                include_str!("../array_view.rs"),
                "\n}\n",
            ],
        );
    }
}

fn vector(t: Ty) -> bool {
    matches!(t, Ty::Vector | Ty::Reals)
}

impl Program {
    pub(super) fn byte_sum(&self) -> bool {
        self.input.range == Some((0, 255))
            && self.graph.nodes.len() == 1
            && self.graph.nodes[0].op == Op::Sum
            && self.graph.outputs.iter().all(|(_, id)| *id == 1)
    }
    // Only defer real lanes if every map is demanded by a full sum.
    // A length-only observation must still see failures in the map.
    fn fuse_reals(&self) -> bool {
        let mut needed = HashSet::new();
        if self
            .graph
            .outputs
            .iter()
            .any(|(_, id)| self.graph.ty(*id) == Ty::Reals)
        {
            return false;
        }
        for (i, n) in self.graph.nodes.iter().enumerate().rev() {
            if n.ty == Ty::Reals && !needed.contains(&(i + 1)) {
                return false;
            }
            if let Op::Binary(_, rhs) = n.op {
                needed.insert(rhs);
            }
            if n.op != Op::Length {
                needed.insert(n.source);
            }
        }
        true
    }

    fn binary(&self, n: &Node, op: Binary, rhs: usize, lazy: bool) -> String {
        let a = n.source;
        let (term, _) = self.binary_term(n, op, rhs, lazy);
        let ty = |id| self.graph.ty(id);
        if !vector(n.ty) {
            return format!("{term}?");
        }
        let real = matches!(n.ty, Ty::Reals | Ty::Real);
        let base = if vector(ty(a)) { a } else { rhs };
        let guard = if a != rhs && vector(ty(a)) && vector(ty(rhs)) {
            format!("if len{a}!=len{rhs} {{return None;}}")
        } else {
            String::new()
        };
        let map = if lazy && real {
            format!("|i:usize| {term}")
        } else {
            format!("(0..len{base}).map(|i|{term}).collect::<Option<Vec<_>>>()?")
        };
        format!("{{{guard} {map}}}")
    }

    /// What a step says if its result does not fit in 64 bits.
    fn overflow<'t>(&self, node: &Node, sized: &'t str) -> &'t str {
        let whole = matches!(node.ty, Ty::Int | Ty::Vector);
        if whole && !self.graph.sized_step(node) {
            crate::composite::beyond::INT_LIMIT
        } else {
            sized
        }
    }

    /// The interpreter's inner message for the first failing lane of a
    /// checked binary node, evaluated only after the fast path has failed.
    fn binary_detail(&self, n: &Node, op: Binary, rhs: usize, lazy: bool) -> String {
        let a = n.source;
        let (term, y) = self.binary_term(n, op, rhs, lazy);
        let base = if vector(self.graph.ty(a)) { a } else { rhs };
        let index = if vector(n.ty) {
            format!(
                "(0..len{base}).find(|&i|(||->Option<()>{{let _=({term})?;Some(())}})().is_none()).unwrap_or(0)"
            )
        } else {
            "0usize".into()
        };
        if !matches!(n.ty, Ty::Reals | Ty::Real) {
            let words = self.overflow(n, "integer overflow");
            return format!("{{let i={index};format!(\"{words} at index {{i}}\")}}");
        }
        if op == Binary::Div {
            format!(
                "{{let i={index};if {y}==0.0{{format!(\"division by zero at index {{i}}\")}}else{{\"non-finite F64 result\".to_string()}}}}"
            )
        } else {
            "\"non-finite F64 result\".to_string()".into()
        }
    }

    fn binary_term(&self, n: &Node, op: Binary, rhs: usize, lazy: bool) -> (String, String) {
        let a = n.source;
        let ty = |id| self.graph.ty(id);
        let real = matches!(n.ty, Ty::Reals | Ty::Real);
        let lane = |id| {
            let val = match ty(id) {
                Ty::Reals if lazy => format!("v{id}(i)?"),
                Ty::Vector | Ty::Reals => format!("v{id}[i]"),
                _ => format!("v{id}"),
            };
            if real { format!("({val} as f64)") } else { val }
        };
        let (x, y) = (lane(a), lane(rhs));
        let whole = |id| matches!(ty(id), Ty::Int | Ty::Vector);
        let term = if real && whole(a) && whole(rhs) {
            let cell = |id| if vector(ty(id)) { format!("v{id}[i]") } else { format!("v{id}") };
            let (x, y) = (cell(a), cell(rhs));
            format!("({y}!=0).then(||ratio::quotient({x},{y}))")
        } else if real {
            let sign = match op {
                Binary::Add => '+',
                Binary::Sub => '-',
                Binary::Mul => '*',
                Binary::Div => '/',
            };
            let y = if a == rhs { "left".into() } else { y };
            format!("{{let left={x}; let z=left{sign}{y}; z.is_finite().then_some(z)}}")
        } else {
            let f = match op {
                Binary::Add => "add",
                Binary::Sub => "sub",
                Binary::Mul => "mul",
                Binary::Div => unreachable!(),
            };
            format!("{x}.checked_{f}({y})")
        };
        (term, lane(rhs))
    }

    fn emit_summary(&self, code: &mut String, src: usize) {
        let g = &self.schedule.groups[&src];
        let power = g.power;
        writeln!(
            code,
            "let n{src}=len{src} as u128;
let use{src}=(n{src}*n{src}).saturating_mul({}).saturating_add(n{src}*{})>n{src}*{}+{};
let mut m{src}=1u128;
let mut s{src}=[0i64;{}]; s{src}[0]=len{src} as i64;
if use{src} {{for &x in v{src}.iter() {{
    m{src}=m{src}.max(x.unsigned_abs() as u128);",
            g.quadratic,
            g.linear,
            power * 2 + 2,
            12 + g.terms * 3,
            power + 1
        )
        .unwrap();
        if power > 0 {
            code.push_str("let mut p=1i64;\n");
            for i in 1..=power {
                writeln!(
                    code,
                    "p=p.wrapping_mul(x);s{src}[{i}]=s{src}[{i}].wrapping_add(p);"
                )
                .unwrap();
            }
        }
        code.push_str("}}\n");
    }

    pub fn rust(&self) -> Result<String, String> {
        self.rust_for(NativePlan::Auto)
    }
    pub fn rust_for(&self, choice: NativePlan) -> Result<String, String> {
        Ok(self.cpu_artifact(choice, Sites(None))?.rust)
    }

    /// Emit standalone CPU array Rust with an additional opt-in recorder entry.
    pub fn rust_array_observed(&self, choice: NativePlan) -> Result<String, String> {
        self.rust_array_observed_with_sites(choice, Sites(None))
    }

    pub fn linked_rust_array_observed(
        &self,
        choice: NativePlan,
        linked: &crate::modules::Linked,
    ) -> Result<String, String> {
        self.rust_array_observed_with_sites(choice, Sites(Some(linked)))
    }

    fn rust_array_observed_with_sites(
        &self,
        choice: NativePlan,
        sites: Sites<'_>,
    ) -> Result<String, String> {
        let plan = self.arrays.as_ref().ok_or("expected CPU array plan")?;
        Ok(plan
            .rust(choice != NativePlan::Materialized, &sites, true)
            .rust)
    }

    pub fn linked_rust_for(
        &self,
        choice: NativePlan,
        linked: &crate::modules::Linked,
    ) -> Result<String, String> {
        Ok(self.linked_cpu_artifact(choice, linked)?.rust)
    }

    pub fn linked_cpu_artifact(
        &self,
        choice: NativePlan,
        linked: &crate::modules::Linked,
    ) -> Result<CpuArtifact, String> {
        self.cpu_artifact(choice, Sites(Some(linked)))
    }

    fn cpu_artifact(&self, choice: NativePlan, sites: Sites<'_>) -> Result<CpuArtifact, String> {
        if let Some(p) = &self.scalars {
            return p.rust(&sites);
        }
        if let Some(p) = &self.arrays {
            return Ok(p.rust(choice != NativePlan::Materialized, &sites, false));
        }
        let mut artifact = CpuArtifact::default();
        artifact
            .rust
            .push_str("#![allow(unused_variables,unused_parens,unused_mut,dead_code)]\n");
        artifact.checked_stdio();
        let input = sites.site("input", self.graph.span(1), None);
        writeln!(artifact.rust, "const INPUT_SITE: Site = {input};").unwrap();
        let whole = |op: &Op| matches!(op, Op::Sum | Op::Product);
        if self.has_contracts() || self.graph.nodes.iter().any(|node| whole(&node.op)) {
            artifact.totals();
        }
        if self.has_contracts() {
            // Every run admits the input, evaluates the ordered body and
            // checks each promise with its interpreter diagnostic. There is
            // no unchecked fast kernel to bypass a clause.
            artifact.include(
                "contract_rules",
                &[
                    "\nmod contract_rules {\n",
                    include_str!("../contract_rules.rs"),
                    "\n}\n",
                ],
            );
            artifact
                .rust
                .push_str("\npub fn kernel(_:&[i64])->Option<String>{None}\n");
        } else {
            self.vector_kernel(&mut artifact, choice, None)?;
        }
        self.vector_kernel(&mut artifact, NativePlan::Materialized, Some(&sites))?;
        if artifact.rust.contains("ratio::quotient(") {
            artifact.ratio();
        }
        writeln!(
            artifact.rust,
            "const AXES: &[&[&str]] = &[&[{:?}]];",
            self.input.axis()
        )
        .unwrap();
        artifact.include("vector_driver", &[DRIVER]);
        Ok(artifact)
    }

    fn vector_kernel(
        &self,
        artifact: &mut CpuArtifact,
        choice: NativePlan,
        sites: Option<&Sites<'_>>,
    ) -> Result<(), String> {
        let structural = self.graph.output_layout.is_some();
        let choice = if structural {
            NativePlan::Materialized
        } else {
            choice
        };
        let typed = sites.is_some();
        let lazy = !typed && !structural && self.fuse_reals();
        let mut code = String::new();
        let mut ordering = false;
        let mut streaming = false;
        let mut filtering = false;
        let mut distance = false;
        if typed {
            code.push_str("\npub fn run(v0:&[i64])->Result<String,NativeFailure>{");
            if let Some(n) = self.input.len {
                writeln!(code, "if v0.len()!={n}{{return Err(INPUT_SITE.fail(FailureClass::Precondition,format!(\"expected length {n}, got {{}}\",v0.len())).with_counts(\"elements\",v0.len(),{n}))}}").unwrap();
            }
            if let Some((lo, hi)) = self.input.range {
                let msg = format!("expected {} elements in {lo}..{hi}", self.input.element());
                writeln!(code, "if v0.iter().any(|x|!({lo}i64..={hi}i64).contains(x)){{return Err(INPUT_SITE.fail(FailureClass::Precondition,{msg:?}))}}").unwrap();
            }
            if let Some(sites) = sites {
                code.push_str(&self.contract_checks(sites, true)?);
            }
        } else if choice == NativePlan::Materialized {
            code.push_str("\npub fn kernel(v0:&[i64])->Option<String>{");
        } else if choice == NativePlan::Auto
            && let Some(c) = &self.circuit
        {
            code.push_str(&c.native(self.graph.nodes.len(), &self.output_format()));
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else if choice != NativePlan::Separate
            && let Some((keys, uses_magnitude)) = self.packed_keys()
        {
            ordering = true;
            streaming = uses_magnitude;
            code.push_str(&keys);
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else if let Some(fused) = self.fused() {
            artifact.include("vector_fused_positive", &[include_str!("positive.rs")]);
            code.push_str(&fused);
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else if let Some(plan) = self.stream_for(choice) {
            streaming = plan.uses_stream_runtime;
            ordering = plan.ranks;
            code.push_str(&plan.code);
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else {
            code.push_str("\npub fn kernel(v0:&[i64])->Option<String>{");
        }
        code.push_str("\nlet len0=v0.len();\n");
        let mut summaries = HashSet::new();
        let distinct = if typed {
            Vec::new()
        } else {
            self.schedule.cardinalities(&self.graph)
        };
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let id = i + 1;
            if distinct
                .iter()
                .any(|&(_, keys, counts, _)| id == keys || id == counts)
            {
                continue;
            }
            if let Some(&(_, _, _, input)) = distinct.iter().find(|&&(sink, _, _, _)| sink == id) {
                ordering = true;
                writeln!(code, "let v{id}=cardinality(&v{input});").unwrap();
                continue;
            }
            let a = node.source;
            let route = if typed {
                Route::Plain
            } else {
                self.schedule.routes[i]
            };
            if matches!(route, Route::Skip) {
                continue;
            }
            if matches!(route, Route::Summary) && node.op != Op::Length && summaries.insert(a) {
                self.emit_summary(&mut code, a);
            }
            let expr = match (&node.op, route) {
                (Op::Test(_), _) => return Err("test graphs cannot be built as programs".into()),
                (Op::Stage(stage), _) => {
                    use stages::Stage::*;
                    match stage {
                        Array(_) => return Err("array stage requires array lowering".into()),
                        Lag(k) => format!(
                            "v{a}.iter().skip({k}).zip(v{a}.iter()).map(|(&b,&a)|b.checked_sub(a)).collect::<Option<Vec<_>>>()?"
                        ),
                        Scan => format!(
                            "{{let mut s=0i64;v{a}.iter().map(|&v|{{s=s.checked_add(v)?;Some(s)}}).collect::<Option<Vec<_>>>()?}}"
                        ),
                        Row(k) => {
                            streaming = true;
                            format!(
                                "v{a}.chunks_exact({k}).map(checked_sum).collect::<Option<Vec<_>>>()?"
                            )
                        }
                        Window(k) => {
                            streaming = true;
                            format!(
                                "if magnitude(&v{a})*{k}<=i64::MAX as u128{{rolling(&v{a},{k}).collect::<Vec<_>>()}}else{{v{a}.windows({k}).map(checked_sum).collect::<Option<Vec<_>>>()?}}"
                            )
                        }
                    }
                }
                (_, Route::Rank { input, k, desc }) => {
                    ordering = true;
                    format!("prefix(&v{input},{k},{desc})?")
                }
                (Op::Indexed(p), Route::Summary) => {
                    let plan = p.plan().unwrap();
                    let f = &plan.fields[0];
                    let mut value = String::from("0i64");
                    for (&(l, r), c) in &f.terms {
                        write!(value, " + ({c}i64)*s{a}[{l}]").unwrap();
                        if f.axes == 2 {
                            write!(value, "*s{a}[{r}]").unwrap();
                        }
                    }
                    format!(
                        "if use{a} && {}u128.saturating_mul(m{a}.saturating_pow({})).saturating_mul(n{a}.saturating_pow({}))<=i64::MAX as u128 {{{value}}} else {}",
                        f.scale,
                        f.degree,
                        f.axes,
                        p.direct_rust(a)
                    )
                }
                (Op::Indexed(p), _) => p.direct_rust(a),
                (Op::Binary(op, r), _) => self.binary(node, *op, *r, lazy),
                (Op::Length, _) => format!("len{a} as i64"),
                (Op::Sum, _) if node.ty == Ty::Real => {
                    let term = if lazy {
                        format!("v{a}(i)?")
                    } else {
                        format!("v{a}[i]")
                    };
                    format!(
                        "{{let mut t=-0.0f64;for i in 0..len{a}{{t+={term};}} t.is_finite().then_some(t)?}}"
                    )
                }
                (Op::Sum, route) => {
                    let checked = format!("totals::sum_of(&v{a})?");
                    if matches!(route, Route::Summary) {
                        format!(
                            "if use{a} && n{a}*m{a}<=i64::MAX as u128 {{s{a}[1]}} else {{{checked}}}"
                        )
                    } else {
                        checked
                    }
                }
                (Op::Product, _) => {
                    format!("totals::product_of(&v{a})?")
                }
                (Op::ToF64, _) if node.ty == Ty::Real => format!("v{a} as f64"),
                (Op::ToF64, _) if lazy => format!("|i:usize| Some(v{a}[i] as f64)"),
                (Op::ToF64, _) => format!("v{a}.iter().map(|&x|x as f64).collect::<Vec<_>>()"),
                (Op::Positive, _) if choice != NativePlan::Materialized => {
                    filtering = true;
                    format!("compact_positive(&v{a})")
                }
                (Op::Positive, _) => {
                    format!("v{a}.iter().copied().filter(|&x|x>0).collect::<Vec<_>>()")
                }
                (Op::Sign, _) => format!("v{a}.iter().map(|x|x.signum()).collect::<Vec<_>>()"),
                (Op::Abs, _) => {
                    format!("v{a}.iter().map(|x|x.checked_abs()).collect::<Option<Vec<_>>>()?")
                }
                (Op::Sort, _) if choice == NativePlan::Materialized => {
                    format!("{{let mut v=v{a}.to_vec();v.sort_unstable();v}}")
                }
                (Op::Sort, _) => {
                    ordering = true;
                    format!("adaptive_sort(&v{a})")
                }
                (Op::Reverse, _) => format!("v{a}.iter().rev().copied().collect::<Vec<_>>()"),
                (Op::Take(k), _) => format!("v{a}.get(..{k})?.to_vec()"),
                (Op::SelectRank(rank), _) => {
                    let crate::quantile::Rank { p, q, upper } = rank;
                    let adjust = usize::from(!upper);
                    format!(
                        "{{if len{a}==0{{return None}}let mut v=v{a}.to_vec();let at=(len{a} as u128*{p}-{adjust})/{q};*v.select_nth_unstable(at as usize).1}}"
                    )
                }
                (Op::Frequencies, _) => {
                    ordering = true;
                    format!("histogram(&v{a})")
                }
                (Op::KeysByCount { descending }, _) => {
                    let key = if *descending { "usize::MAX-r.1" } else { "r.1" };
                    format!(
                        "{{let mut rows=v{a}.clone();rows.sort_by_key(|r|{key});rows.into_iter().map(|r|r.0).collect::<Vec<_>>()}}"
                    )
                }
            };
            if let Some(sites) = sites {
                let site = sites.site(
                    node.op.operation(),
                    node.operation_span
                        .clone()
                        .or_else(|| self.graph.span(node.line)),
                    node.call_span.clone(),
                );
                match node.op {
                    // JSON carries the interpreter's located message, as for `sum`.
                    Op::Take(k) => {
                        let prefix = sites.line_prefix(node.line);
                        let suffix = format!(" (from %{a})");
                        writeln!(code, "if len{a}<{k}{{return Err({site}.fail(FailureClass::Bounds,format!(\"take {k} requires length ≥ {k}, got {{}}\",len{a})).with_counts(\"elements\",len{a},{k}).with_json_message_affixes({prefix:?},{suffix:?}))}}")
                    }
                    Op::SelectRank(_) => {
                        let prefix = sites.line_prefix(node.line);
                        let suffix = format!(" (from %{a})");
                        writeln!(code, "if len{a}==0{{return Err({site}.fail(FailureClass::Bounds,\"rank selection requires nonempty input\").with_counts(\"elements\",0,1).with_json_message_affixes({prefix:?},{suffix:?}))}}")
                    }
                    Op::Binary(op, b) if a != b && vector(self.graph.ty(a)) && vector(self.graph.ty(b)) => {
                        // JSON carries the interpreter's located message, as for `sum`.
                        let prefix = format!("{}{op:?} %{a} %{b}: ", sites.line_prefix(node.line));
                        let suffix = format!(" (from %{a})");
                        writeln!(code, "if len{a}!=len{b}{{return Err({site}.fail(FailureClass::Bounds,format!(\"incompatible lengths {{}} and {{}}\",len{a},len{b})).with_counts(\"elements\",len{b},len{a}).with_json_message_affixes({prefix:?},{suffix:?}))}}")
                    }
                    _ => Ok(()),
                }.unwrap();
                let message = match node.op {
                    Op::Stage(s) => format!("{} overflow (i64)", s.label()),
                    Op::Sum if node.ty == Ty::Real => "non-finite result".into(),
                    Op::Sum => "sum overflow (i64)".into(),
                    Op::Product => "product overflow (i64)".into(),
                    Op::Abs => "absolute value overflow".into(),
                    Op::Indexed(_) => "indexed sum overflow (i64)".into(),
                    _ => format!("{} failed", node.op.operation()),
                };
                let message = self.overflow(node, &message).to_owned();
                if matches!(
                    node.op,
                    Op::Stage(_)
                        | Op::Indexed(_)
                        | Op::Binary(..)
                        | Op::Abs
                        | Op::Sum
                        | Op::Product
                        | Op::Take(_)
                        | Op::SelectRank(_)
                ) {
                    let prefix = sites.line_prefix(node.line);
                    let suffix = format!(" (from %{a})");
                    let diagnostic = match node.op {
                        // Plain stderr keeps its shorter text.
                        Op::Sum if node.ty == Ty::Real => format!(
                            ".with_json_message({:?})",
                            format!("{prefix}non-finite F64 result{suffix}")
                        ),
                        Op::Sum | Op::Stage(_) | Op::Product | Op::Abs => {
                            format!(".with_json_message_affixes({prefix:?},{suffix:?})")
                        }
                        Op::Binary(op, r) if !(lazy && matches!(node.ty, Ty::Reals)) => {
                            let prefix = format!("{prefix}{op:?} %{a} %{r}: ");
                            let detail = self.binary_detail(node, op, r, lazy);
                            format!(
                                ".with_json_message([{prefix:?},&{detail},{suffix:?}].concat())"
                            )
                        }
                        Op::Indexed(ref p) => {
                            // This kernel runs only after the fast one failed,
                            // so its loops can name the failing indices.
                            let (prefix, value) = if p.is_distance() && self.runs_as_graph() {
                                distance = true;
                                (prefix, format!("indexed_distance::distance(&v{a})"))
                            } else {
                                let name = p.reduction().name;
                                let loops = p.located_rust(a);
                                let words = |sized| self.overflow(node, sized);
                                let loops = loops
                                    .replace("integer overflow", words("integer overflow"))
                                    .replace("sum overflow", words("sum overflow"));
                                (format!("{prefix}{name}: "), format!("Ok({loops})"))
                            };
                            writeln!(code, "let v{id}=(||->Result<i64,String>{{{value}}})().map_err(|detail|{site}.fail(FailureClass::Arithmetic,{message:?}).with_json_message([{prefix:?},&detail,{suffix:?}].concat()))?;").unwrap();
                            continue;
                        }
                        _ => String::new(),
                    };
                    writeln!(code, "let v{id}=(|| -> Option<_>{{Some({expr})}})().ok_or_else(||{site}.fail(FailureClass::Arithmetic,{message:?}){diagnostic})?;").unwrap();
                } else {
                    writeln!(code, "let v{id}={expr};").unwrap();
                }
            } else {
                writeln!(code, "let v{id}={expr};").unwrap();
            }
            if node.ty == Ty::Reals && lazy {
                let r = match node.op {
                    Op::Binary(_, r) => r,
                    _ => a,
                };
                writeln!(
                    code,
                    "let len{id}=len{};",
                    if vector(self.graph.ty(a)) { a } else { r }
                )
                .unwrap();
            } else if vector(node.ty) {
                writeln!(code, "let len{id}=v{id}.len();").unwrap();
            }
        }
        // Helpers are shared by the fast and checked kernels. Include the
        // union once at the top level, outside either generated module.
        for (needed, component, sources) in [
            (
                ordering,
                "vector_ordering",
                &[
                    include_str!("vector_order_runtime.rs"),
                    include_str!("prefix.rs"),
                ][..],
            ),
            (
                streaming,
                "vector_streaming",
                &[include_str!("vector_stream_runtime.rs")][..],
            ),
            (
                filtering,
                "vector_filter",
                &[include_str!("vector_filter_runtime.rs")][..],
            ),
            (
                distance,
                "indexed_distance",
                &[
                    "\nmod indexed_distance {\n",
                    include_str!("../indexed/distance.rs"),
                    "\n}\n",
                ][..],
            ),
        ] {
            if needed && !artifact.runtime_components.contains(component) {
                artifact.include(component, sources);
            }
        }
        if let Some(sites) = sites {
            code.push_str(&self.contract_checks(sites, false)?);
            writeln!(code, "Ok(format!({:?}))\n}}", self.output_format()).unwrap();
            writeln!(
                artifact.rust,
                "mod checked_runtime{{#[allow(unused_imports)] use super::*;\n{code}}}\nuse checked_runtime::run as checked_failure;"
            )
            .unwrap();
            return Ok(());
        }
        writeln!(code, "Some(format!({:?}))\n}}", self.output_format()).unwrap();
        let guard = self.input.guard();
        if !guard.is_empty() {
            let mut entry = String::new();
            if self.byte_sum() && choice != NativePlan::Materialized {
                let len = self
                    .input
                    .len
                    .map(|n| format!("xs.len()=={n} && "))
                    .unwrap_or_default();
                writeln!(entry,"if {len}xs.len() as u128<=i64::MAX as u128/255{{let mut high=0u64;let mut v1=0i64;for &x in xs{{high|=x as u64;v1=v1.wrapping_add(x);}}if high>255{{return None}}return Some(format!({:?}));}}",self.output_format()).unwrap();
            }
            code = format!(
                "mod inner{{\n#[allow(unused_imports)] use super::*;\n{code}\n}}\npub fn kernel(xs:&[i64])->Option<String>{{{entry}{guard}inner::kernel(xs)}}\n"
            );
        }
        artifact.rust.push_str(&code);
        Ok(())
    }
    /// Checked Rust for the top-level preconditions (before any node runs)
    /// or postconditions (after all nodes), in declaration order.
    fn contract_checks(&self, sites: &Sites<'_>, requires: bool) -> Result<String, String> {
        const MARKER: &str = "\u{1f}contract-value\u{1f}";
        let mut code = String::new();
        let counted = "match c{Some((u,o,p))=>f.with_counts(u,o,p),None=>f}";
        let clauses = self
            .graph
            .contract_templates(MARKER)
            .map_err(|message| match sites.0 {
                Some(linked) => linked.diagnostic(message),
                None => message,
            })?;
        for clause in clauses {
            if clause.requires != requires {
                continue;
            }
            let rule = format!("contract_rules::Rule::{:?}", clause.rule);
            let site = sites.failure_site(clause.failure.clone());
            let message = sites.remap(clause.failure).message;
            if requires {
                writeln!(
                    code,
                    "if let Some(c)=contract_rules::requires({rule},v0){{let f={site}.fail(FailureClass::Precondition,{message:?});return Err({counted});}}"
                )
                .unwrap();
                continue;
            }
            let slot = clause.slot;
            let output = if self.graph.ty(slot) == Ty::Int {
                format!("contract_rules::Output::Int(v{slot})")
            } else {
                format!("contract_rules::Output::Vector(&v{slot}[..])")
            };
            let (before, after) = message
                .split_once(MARKER)
                .ok_or("contract diagnostic lost its value marker")?;
            let unevaluable = match clause.evaluation {
                Some(failure) => {
                    let site = sites.failure_site(failure.clone());
                    let class = failure.class;
                    let message = sites.remap(failure).message;
                    format!(
                        "return Err({site}.fail(FailureClass::{class:?},{message:?}))"
                    )
                }
                None => "unreachable!(\"only reductions evaluate a formula\")".into(),
            };
            writeln!(
                code,
                "{{let out={output};match contract_rules::ensures({rule},v0,out){{contract_rules::Verdict::Holds=>{{}}contract_rules::Verdict::Fails(c)=>{{let f={site}.fail(FailureClass::Postcondition,format!(\"{{}}{{out}}{{}}\",{before:?},{after:?}));return Err({counted});}}contract_rules::Verdict::Unevaluable=>{unevaluable},}}}}"
            )
            .unwrap();
        }
        Ok(code)
    }

    pub(super) fn output_format(&self) -> String {
        crate::products::render_outputs(
            &self.graph.outputs,
            self.graph.output_layout.as_ref(),
            |id| {
                let spec = if matches!(self.graph.ty(*id), Ty::Int | Ty::Real) {
                    ""
                } else {
                    ":?"
                };
                format!("{{v{id}{spec}}}")
            },
        )
    }
}
