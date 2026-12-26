// structured conflict at src/composite/stream.rs
// base blob: 62d3fcdfe6edab2483165bd1d61ff9de84c75466
// side epoch blob: d638b204641eed4fd48f58d4727d68756b0ff932
// side large-ints blob: 69bd733d278252e8e31c4ec32c5cdd1b417a40fb

//! Extract a bounded integer stream. Validate the original and selected
//! arithmetic envelopes, including discarded elements, before accepting it.
use super::*;
use stages::Stage::{self, *};
use std::collections::BTreeSet;
mod wide;
pub(super) struct Stream {
    pub code: String,
    pub explain: String,
    pub ranks: bool,
    pub uses_stream_runtime: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Stage(Stage),
    Map(stages::Feature),
    Reverse,
}

fn optimize(path: &[Step]) -> Vec<Step> {
    let mut out = vec![];
    let mut chain = vec![];
    for &s in path {
        if let Step::Stage(t) = s {
            chain.push(t);
            continue;
        }
        out.extend(extract::extract(&chain).into_iter().map(Step::Stage));
        chain.clear();
        out.push(s);
    }
    out.extend(extract::extract(&chain).into_iter().map(Step::Stage));
    out
}
fn guard(path: &[Step]) -> String {
    let mut code = "let m=bound;".to_string();
    for step in path {
        let scale = match step {
            Step::Stage(t) => t
                .law()
                .scale
                .map(|v| v.to_string())
                .unwrap_or("xs.len() as u128".into()),
            Step::Map(stages::Feature::Sign) => {
                code.push_str("let m=1u128;");
                continue;
            }
            _ => continue,
        };
        write!(
            code,
            "let m=m.saturating_mul({scale});if m>i64::MAX as u128{{return None}}"
        )
        .unwrap();
    }
    code
}

// Indexable maps compose through finite differences. Sliding and scan
// producers instead carry a running state into the consumers.
fn iterator(path: &[Step]) -> Option<(String, bool)> {
    use stages::Feature::*;
    let mut value = "xs[i]".to_string();
    let mut len = "xs.len()".to_string();
    let mut state = None;
    let mut positive = false;
    for &step in path {
        match step {
            Step::Stage(t)
                if value == "xs[i]" && state.is_none() && !positive && !matches!(t, Lag(_)) =>
            {
                state = Some(match t {
                    Window(k) => format!("rolling(xs,{k})"),
                    Row(k) => format!(
                        "xs.chunks_exact({k}).map(|row|row.iter().copied().fold(0i64,i64::wrapping_add))"
                    ),
                    Scan => "xs.iter().scan(0i64,|s,&v|{*s=s.wrapping_add(v);Some(*s)})".into(),
                    _ => unreachable!(),
                });
                value = "v".into();
            }
            Step::Stage(Lag(k)) if state.is_none() && !positive => {
                if value.len() > 2048 {
                    return None;
                }
                value = format!(
                    "({}).wrapping_sub({value})",
                    value.replace("[i", &format!("[i+{k}"))
                );
                len = format!("{len}.saturating_sub({k})");
            }
            Step::Stage(Window(k)) if state.is_none() && !positive => {
                state = Some(format!("rolling_map({len},{k},|i:usize|{value})"));
                value = "v".into();
            }
            Step::Map(Positive) => positive = true,
            Step::Map(Sign) => value = format!("({value}).signum()"),
            Step::Map(Abs) if !positive => value = format!("({value}).wrapping_abs()"),
            Step::Map(Abs) => (),
            Step::Reverse if value == "xs[i]" && !positive && state.is_none() => {
                state = Some("xs.iter().rev().copied()".into());
                value = "v".into()
            }
            _ => return None,
        }
    }
    Some((
        if let Some(it) = state {
            format!("{it}.map(|v|{value})")
        } else {
            format!("(0..{len}).map(|i|{value})")
        },
        positive,
    ))
}

impl Program {
    // A fixed-shape map DAG may have several sum sinks. A bound for each
    // original node covers even nodes whose values cancel or are unused.
    fn maps(&self, choice: NativePlan) -> Option<Stream> {
        let late = choice != NativePlan::Separate;
        let mut checks = if late {
            "let m0=peak as u128;"
        } else {
            "let m0=magnitude(xs);"
        }
        .to_string();
        let mut init = String::new();
        let mut lanes = "let a0=xs[i];let b0=xs[xs.len()-1-i];".to_string();
        let mut updates = String::new();
        let mut paired = String::new();
        let mut reverse = false;
        let mut sums = BTreeSet::new();
        let mut mapped = false;
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let id = i + 1;
            let a = node.source;
            match node.op {
                Op::Reverse => {
                    reverse = true;
                    write!(checks, "let m{id}=m{a};").unwrap();
                    write!(lanes, "let a{id}=b{a};let b{id}=a{a};").unwrap();
                }
                Op::Binary(op, r)
                    if node.ty == Ty::Vector
                        && self.graph.ty(a) == Ty::Vector
                        && self.graph.ty(r) == Ty::Vector =>
                {
                    mapped = true;
                    let (f, g) = match op {
                        Binary::Add => ("wrapping_add", "saturating_add"),
                        Binary::Sub => ("wrapping_sub", "saturating_add"),
                        Binary::Mul => ("wrapping_mul", "saturating_mul"),
                        _ => return None,
                    };
                    write!(
                        checks,
                        "let m{id}=m{a}.{g}(m{r});if m{id}>i64::MAX as u128{{return None}}"
                    )
                    .unwrap();
                    for side in ["a", "b"] {
                        write!(lanes, "let {side}{id}={side}{a}.{f}({side}{r});").unwrap();
                    }
                }
                Op::Sum => {
                    sums.insert(id);
                    write!(
                        checks,
                        "if m{a}*xs.len() as u128>i64::MAX as u128{{return None}}"
                    )
                    .unwrap();
                    write!(init, "let mut v{id}=0i64;").unwrap();
                    write!(updates, "v{id}=v{id}.wrapping_add(a{a});").unwrap();
                    write!(paired, "v{id}=v{id}.wrapping_add(a{a}.wrapping_add(b{a}));").unwrap();
                }
                _ => return None,
            }
        }
        if !mapped || self.graph.outputs.iter().any(|(_, id)| !sums.contains(id)) {
            return None;
        }
        let (before, after) = if late {
            ("let mut peak=1u64;", checks.as_str())
        } else {
            (checks.as_str(), "")
        };
        let loop_body = if choice == NativePlan::Wide && reverse {
            format!(
                "let mid=xs.len()/2;for i in 0..mid{{{lanes}peak=peak.max(a0.unsigned_abs().max(b0.unsigned_abs()));{paired}}}if xs.len()%2!=0{{let i=mid;{lanes}peak=peak.max(a0.unsigned_abs());{updates}}}"
            )
        } else {
            if late {
                lanes.push_str("peak=peak.max(a0.unsigned_abs());");
            }
            format!("for i in 0..xs.len(){{{lanes}{updates}}}")
        };
        let code=format!("pub fn kernel(xs:&[i64])->Option<String>{{stream(xs).or_else(||checked(xs))}}
            fn stream(xs:&[i64])->Option<String>{{{before}{init}{loop_body}{after}Some(format!({:?}))}}",self.output_format());
        Some(Stream {
            code,
            explain: format!("fixed-shape maps → sums {sums:?}; checked fallback"),
            ranks: false,
            uses_stream_runtime: !late,
        })
    }
    pub(super) fn stream(&self) -> Option<Stream> {
        self.stream_for(NativePlan::Auto)
    }
    pub(super) fn stream_for(&self, choice: NativePlan) -> Option<Stream> {
        if let Some(plan) = self.maps(choice) {
            return Some(plan);
        }
        let mut path = vec![];
        let mut src = 0;
        for node in &self.graph.nodes {
            if node.source != src {
                break;
            }
            let step = match node.op {
                Op::Stage(t) => Step::Stage(t),
                Op::Reverse => Step::Reverse,
                _ => {
                    if let Some(f) = stages::Feature::of(&node.op) {
                        Step::Map(f)
                    } else {
                        break;
                    }
                }
            };
            path.push(step);
            src += 1;
        }
        if self.graph.outputs.iter().any(|(_, id)| *id <= src) {
            return None;
        }
        let chosen = optimize(&path);
        let (it, pos) = iterator(&chosen)?;
        let mut uses_stream_runtime = chosen
            .iter()
            .any(|step| matches!(step, Step::Stage(Window(_))));
        let filtered = if pos {
            format!("{it}.filter(|&v|v>0)")
        } else {
            it.clone()
        };
        let mut powers = BTreeSet::new();
        let mut body = String::new();
        let mut scalar = BTreeSet::new();
        let mut terminal = None;
        let mut rank = None;
        let mut needs_bound = path
            .iter()
            .any(|s| matches!(s, Step::Stage(_) | Step::Map(stages::Feature::Abs)));
        for (i, node) in self.graph.nodes.iter().enumerate().skip(src) {
            let id = i + 1;
            if terminal.is_some() {
                if node.source == i
                    && matches!(node.op, Op::Sum | Op::Product)
                    && self.graph.ty(i) == Ty::Vector
                {
                    let (unit, f) = if node.op == Op::Sum {
                        (0, "checked_add")
                    } else {
                        (1, "checked_mul")
                    };
                    writeln!(
                        body,
                        "let v{id}=v{i}.iter().copied().try_fold({unit}i64,i64::{f})?;"
                    )
                    .unwrap();
                    continue;
                }
                return None;
            }
            let expr = match (&node.op, self.schedule.routes[i]) {
                (_, Route::Skip) => continue,
                (_, Route::Rank { input, k, desc }) if input == src && (1..=32).contains(&k) => {
                    rank = Some((id, k, desc));
                    let b = choice.block();
                    terminal = Some(if b == 0 {
                        format!("select::<{k},{desc}>({filtered})?")
                    } else {
                        format!("blocked::<{k},{desc},{b}>({filtered})?")
                    });
                    None
                }
                (Op::Take(k), _) if node.source == src => {
                    terminal = Some(format!(
                        "{{let t={filtered}.take({k}).collect::<Vec<_>>();if t.len()!={k}{{return None}}t}}"
                    ));
                    None
                }
                (Op::Sum, _) if node.source == src => {
                    needs_bound = true;
                    powers.insert(1usize);
                    Some("{if n*m>i64::MAX as u128{return None}s1}".to_string())
                }
                (Op::Length, _) if node.source == src => Some("s0".to_string()),
                (Op::Indexed(p), _) if node.source == src => {
                    needs_bound = true;
                    let plan = p.plan()?;
                    let f = &plan.fields[0];
                    let mut val = format!(
                        "{{if {}u128.saturating_mul(m.saturating_pow({})).saturating_mul(n.saturating_pow({}))>i64::MAX as u128{{return None}}0i64",
                        f.scale, f.degree, f.axes
                    );
                    for (&(a, b), c) in &f.terms {
                        powers.insert(a);
                        write!(val, " + ({c}i64)*s{a}").unwrap();
                        if f.axes == 2 {
                            powers.insert(b);
                            write!(val, "*s{b}").unwrap();
                        }
                    }
                    val.push('}');
                    Some(val)
                }
                (Op::Binary(Binary::Div, b), _)
                    if scalar.contains(b) && scalar.contains(&node.source) =>
                {
<<<<<<< epoch (current)
                    let a = node.source;
                    Some(if [a, *b].iter().all(|&id| self.graph.ty(id) == Ty::Int) {
                        format!("{{if v{b}==0{{return None}}ratio::quotient(v{a},v{b})}}")
                    } else {
                        format!("{{let z=v{a} as f64/v{b} as f64;z.is_finite().then_some(z)?}}")
                    })
||||||| base
                    Some(format!(
                        "{{let z=v{} as f64/v{b} as f64;z.is_finite().then_some(z)?}}",
                        node.source
                    ))
=======
                    Some(format!(
                        "{{if v{b}==0{{return None}}crate::ratio::quotient(v{},v{b})}}",
                        node.source
                    ))
>>>>>>> large-ints (workspace changes)
                }
                _ => return None,
            };
            if let Some(expr) = expr {
                scalar.insert(id);
                writeln!(body, "let v{id}={expr};").unwrap();
            } else {
                writeln!(body, "let v{id}={};", terminal.as_ref()?).unwrap();
            }
        }
        if terminal.is_some() && !scalar.is_empty() {
            return None;
        }
        let mut code = String::from(
            "\npub fn kernel(xs:&[i64])->Option<String>{stream(xs).or_else(||checked(xs))}\nfn stream(xs:&[i64])->Option<String>{\n",
        );
        let use_wide = matches!(choice, NativePlan::Auto | NativePlan::Wide)
            && (terminal.is_none() || rank.is_some());
        if use_wide
            && let Some((simd, uses_magnitude)) = self.wide(&chosen, &path, &powers, rank, &body)
        {
            code.push_str(&simd);
            uses_stream_runtime |= uses_magnitude;
        }
        let mut deferred = String::new();
        let mut inputs = it.clone();
        let mut step = String::new();
        if needs_bound {
            if matches!(path.first(), Some(Step::Map(stages::Feature::Sign))) {
                code.push_str("let bound=1u128;");
            } else if choice != NativePlan::Separate
                && terminal.is_none()
                && chosen
                    .iter()
                    .all(|s| matches!(s, Step::Map(_) | Step::Stage(Lag(_))))
            {
                // A lag chain shortens the iteration domain. Include every
                // omitted input in the guard, even for empty output streams.
                uses_stream_runtime = true;
                let lost = chosen.iter().fold(0usize, |n, s| {
                    if let Step::Stage(Lag(k)) = s {
                        n.saturating_add(*k)
                    } else {
                        n
                    }
                });
                writeln!(
                    code,
                    "let mut peak=magnitude(&xs[xs.len().saturating_sub({lost})..]) as u64;"
                )
                .unwrap();
                inputs = format!("{it}.zip(xs.iter().copied())");
                step = "let (x,raw)=x;peak=peak.max(raw.unsigned_abs());".into();
                deferred.push_str("let bound=peak as u128;if bound>i64::MAX as u128{return None}");
            } else {
                uses_stream_runtime = true;
                code.push_str("let bound=magnitude(xs);if bound>i64::MAX as u128{return None}");
            }
            let dst = if deferred.is_empty() {
                &mut code
            } else {
                &mut deferred
            };
            if path != chosen {
                writeln!(dst, "{{{}}}", guard(&path)).unwrap();
            }
            dst.push_str(&guard(&chosen));
        }
        if terminal.is_none() {
            powers.insert(0);
            for p in &powers {
                writeln!(code, "let mut s{p}=0i64;").unwrap();
            }
            writeln!(code, "for x in {inputs} {{{step}").unwrap();
            if pos {
                code.push_str("s0+=(x>0) as i64;let x=x.max(0);")
            } else {
                code.push_str("s0+=1;")
            }
            for &p in powers.iter().skip(1) {
                writeln!(code, "s{p}=s{p}.wrapping_add(x.wrapping_pow({p}));").unwrap();
            }
            code.push_str("}let n=s0 as u128;\n");
        }
        writeln!(
            code,
            "{deferred}{body}\nSome(format!({:?}))}}",
            self.output_format()
        )
        .unwrap();
        Some(Stream {
            code,
            explain: format!("{path:?} => {chosen:?}; powers {powers:?}; checked fallback"),
            ranks: rank.is_some(),
            uses_stream_runtime,
        })
    }
}
