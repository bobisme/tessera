//! Standalone composite backend. All identifiers in generated code are slot
//! numbers. Output labels enter the program only as escaped string literals.
use super::*;
use std::collections::HashSet;

const DRIVER: &str = r#"
fn main() {
    let input=std::io::read_to_string(std::io::stdin()).expect("stdin");
    let xs=input.split_whitespace().map(|x|x.parse::<i64>()).collect::<Result<Vec<_>,_>>();
    match xs.ok().and_then(|v|kernel(&v)) {
        Some(out)=>println!("{out}"),
        None=>{eprintln!("invalid input or checked evaluation failed");std::process::exit(1)}
    }
}
"#;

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
        let term = if real {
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
        if !vector(n.ty) {
            return format!("{term}?");
        }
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
        if let Some(p) = &self.scalars {
            return Ok(p.rust());
        }
        if let Some(p) = &self.arrays {
            return Ok(p.rust(choice != NativePlan::Materialized));
        }
        let structural = self.graph.output_layout.is_some();
        let choice = if structural {
            NativePlan::Materialized
        } else {
            choice
        };
        let lazy = !structural && self.fuse_reals();
        let mut code =
            String::from("#![allow(unused_variables,unused_parens,unused_mut,dead_code)]\n");
        code.push_str(include_str!("runtime.rs"));
        code.push_str(include_str!("prefix.rs"));
        if choice == NativePlan::Materialized {
            code.push_str("\npub fn kernel(v0:&[i64])->Option<String>{");
        } else if choice == NativePlan::Auto
            && let Some(c) = &self.circuit
        {
            code.push_str(&c.native(self.graph.nodes.len(), &self.output_format()));
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else if choice != NativePlan::Separate
            && let Some(keys) = self.packed_keys()
        {
            code.push_str(&keys);
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else if let Some(fused) = self.fused() {
            code.push_str(include_str!("positive.rs"));
            code.push_str(&fused);
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else if let Some(plan) = self.stream_for(choice) {
            code.push_str(&plan.code);
            code.push_str("\npub fn checked(v0:&[i64])->Option<String>{");
        } else {
            code.push_str("\npub fn kernel(v0:&[i64])->Option<String>{");
        }
        code.push_str("\nlet len0=v0.len();\n");
        let mut summaries = HashSet::new();
        let distinct = self.schedule.cardinalities(&self.graph);
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let id = i + 1;
            if distinct
                .iter()
                .any(|&(_, keys, counts, _)| id == keys || id == counts)
            {
                continue;
            }
            if let Some(&(_, _, _, input)) = distinct.iter().find(|&&(sink, _, _, _)| sink == id) {
                writeln!(code, "let v{id}=cardinality(&v{input});").unwrap();
                continue;
            }
            let a = node.source;
            let route = self.schedule.routes[i];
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
                        Row(k) => format!(
                            "v{a}.chunks_exact({k}).map(checked_sum).collect::<Option<Vec<_>>>()?"
                        ),
                        Window(k) => format!(
                            "if magnitude(&v{a})*{k}<=i64::MAX as u128{{rolling(&v{a},{k}).collect::<Vec<_>>()}}else{{v{a}.windows({k}).map(checked_sum).collect::<Option<Vec<_>>>()?}}"
                        ),
                    }
                }
                (_, Route::Rank { input, k, desc }) => format!("prefix(&v{input},{k},{desc})?"),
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
                    let checked = format!("v{a}.iter().copied().try_fold(0i64,i64::checked_add)?");
                    if matches!(route, Route::Summary) {
                        format!(
                            "if use{a} && n{a}*m{a}<=i64::MAX as u128 {{s{a}[1]}} else {{{checked}}}"
                        )
                    } else {
                        checked
                    }
                }
                (Op::Product, _) => {
                    format!("v{a}.iter().copied().try_fold(1i64,i64::checked_mul)?")
                }
                (Op::Positive, _) if choice != NativePlan::Materialized => {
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
                (Op::Sort, _) => format!("adaptive_sort(&v{a})"),
                (Op::Reverse, _) => format!("v{a}.iter().rev().copied().collect::<Vec<_>>()"),
                (Op::Take(k), _) => format!("v{a}.get(..{k})?.to_vec()"),
                (Op::SelectRank(_), _) => {
                    unreachable!("rank selection is a standard graph operation")
                }
                (Op::Frequencies, _) => format!("histogram(&v{a})"),
                (Op::KeysByCount { descending }, _) => {
                    let key = if *descending { "usize::MAX-r.1" } else { "r.1" };
                    format!(
                        "{{let mut rows=v{a}.clone();rows.sort_by_key(|r|{key});rows.into_iter().map(|r|r.0).collect::<Vec<_>>()}}"
                    )
                }
            };
            writeln!(code, "let v{id}={expr};").unwrap();
            if node.ty == Ty::Reals && lazy {
                let Op::Binary(_, r) = node.op else {
                    unreachable!()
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
                "mod inner{{\n{code}\n}}\npub fn kernel(xs:&[i64])->Option<String>{{{entry}{guard}inner::kernel(xs)}}\n"
            );
        }
        code.push_str(DRIVER);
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
