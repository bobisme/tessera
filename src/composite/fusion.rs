// structured conflict at src/composite/fusion.rs
// base blob: a925f301cd9974c1be205a48fe455837c1eaab5b
// side epoch blob: 8dc60d4a4e610cf59a86b7b72a659e1e2c3e9efe
// side large-ints blob: b380d8f64e09aedd42f2bcfb33b049d0fbeb544b

use super::*;

// Recognize consumers by typed edges. Every node, including unused bindings,
// must be covered. Otherwise keep the ordinary checked kernel.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Input,
    Positive,
    /// The positive items as F64.
    Floats,
    Count,
    Total,
    Mean,
    Delta(usize),
    Square(usize),
    Scalar,
    Rank,
    Hidden,
}

impl Program {
    pub(super) fn fused(&self) -> Option<String> {
        use Kind::*;
        let mut kinds = vec![Input];
        let mut body = String::new();
        let mut k = 1;
        let mut ranked = false;
        let mut variance = false;
        for (i, n) in self.graph.nodes.iter().enumerate() {
            let id = i + 1;
            let a = n.source;
            let (kind, expr) = match (&n.op, kinds[a], self.schedule.routes[i]) {
                (Op::Positive, Input, _) => (Positive, None),
                (Op::Sum, Positive, _) => (Total, Some("s[1]".into())),
                (Op::ToF64, Positive, _) => (Floats, None),
                (Op::Length, Positive | Floats | Delta(_) | Square(_), _) => (Count, Some("s[0]".into())),
                (Op::Binary(Binary::Div, b), Total | Scalar, _) if kinds[*b] == Count => {
                    let kind = if kinds[a] == Total { Mean } else { Scalar };
<<<<<<< epoch (current)
                    (kind, Some(if self.graph.ty(a) == Ty::Int {
                        format!("ratio::quotient(v{a},s[0])")
                    } else {
                        format!("v{a}/(s[0] as f64)")
                    }))
||||||| base
                    (kind, Some(format!("(v{a} as f64)/(s[0] as f64)")))
=======
                    (kind, Some(format!("crate::ratio::quotient(v{a},s[0])")))
>>>>>>> large-ints (workspace changes)
                }
                (Op::Binary(Binary::Sub, b), Floats, _) if kinds[*b] == Mean => (Delta(*b), None),
                (Op::Binary(Binary::Mul, b), Delta(m), _) if a == *b => (Square(m), None),
                (Op::Sum, Square(m), _) => {
                    variance = true;
                    (Scalar, Some(format!("centered(xs,&buf,v{m})")))
                }
                (Op::Indexed(p), Positive, Route::Summary) => {
                    let plan = p.plan()?;
                    if plan.max_power > 2 {
                        return None;
                    }
                    let f = &plan.fields[0];
                    writeln!(body,"if {}u128.saturating_mul(m.saturating_pow({})).saturating_mul(n.saturating_pow({}))>i64::MAX as u128 {{return None}}",f.scale,f.degree,f.axes).unwrap();
                    let mut value = "0i64".to_string();
                    for (&(l, r), c) in &f.terms {
                        write!(value, " + ({c}i64)*s[{l}]").unwrap();
                        if f.axes == 2 {
                            write!(value, "*s[{r}]").unwrap();
                        }
                    }
                    (Scalar, Some(value))
                }
                (_, _, Route::Skip) => (Hidden, None),
                (
                    _,
                    _,
                    Route::Rank {
                        input,
                        k: size @ 1..=3,
                        desc: true,
                    },
                ) if kinds[input] == Positive => {
                    ranked = true;
                    k = k.max(size);
                    (Rank, Some(format!("&stats.top[..{size}]")))
                }
                _ => return None,
            };
            if let Some(expr) = expr {
                writeln!(body, "let v{id}={expr};").unwrap();
            }
            kinds.push(kind);
        }
        if !ranked {
            return None;
        }
        let mut fmt = Vec::new();
        for (name, id) in &self.graph.outputs {
            let spec = match kinds[*id] {
                Rank => ":?",
                Mean | Count | Total | Scalar => "",
                _ => return None,
            };
            fmt.push(format!(
                "{}: {{v{id}{spec}}}",
                name.replace('{', "{{").replace('}', "}}")
            ));
        }
        let fmt = format!("⟨{}⟩", fmt.join(", "));
        // n>=k ensures a nonempty denominator. A checked positive i64 sum
        // bounds all centered squares and their ordered total far below f64::MAX.
        Some(format!(
            r#"
pub fn candidate<const MODE:u8>(xs:&[i64])->Option<String>{{
    let mut buf=Vec::new();
    let stats=scan::<{k},MODE>(xs,&mut buf)?;
    let s=stats.s;
    let n=s[0] as u128;
    let m=stats.top[0] as u128;
    if n<{k} || n*m>i64::MAX as u128 {{return None}}
    {body}
    Some(format!({fmt:?}))
}}
pub fn kernel(xs:&[i64])->Option<String>{{
    // Local calibration: performance/run.py reports calibrate.
    let fast=if xs.len()<32 {{candidate::<0>(xs)}} else if {variance} {{candidate::<3>(xs)}} else {{candidate::<1>(xs)}};
    fast.or_else(||checked(xs))
}}
"#
        ))
    }
}
