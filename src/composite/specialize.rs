use super::*;
use stages::{Feature, Stage};

/// Independent code generation choices. None relaxes arithmetic checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativePlan {
    Auto,
    Separate,
    Fused,
    Block8,
    Block32,
    Wide,
    Materialized,
}

impl NativePlan {
    pub(super) fn block(self) -> usize {
        match self {
            Self::Block8 => 8,
            Self::Block32 => 32,
            _ => 0,
        }
    }
}

impl Program {
    fn bounds(&self) -> (usize, i128, i128, String) {
        let mut lo = i64::MIN as i128;
        let mut hi = i64::MAX as i128;
        let mut len = "n".to_string();
        let mut chain = 0;
        let mut filtered = false;
        for node in &self.graph.nodes {
            if node.source != chain {
                break;
            }
            match node.op {
                Op::Sign => {
                    lo = lo.signum();
                    hi = hi.signum();
                }
                Op::Abs => {
                    hi = hi.max(-lo).min(i64::MAX as i128);
                    lo = lo.max(0);
                }
                Op::Positive => {
                    lo = lo.max(1);
                    filtered = true;
                }
                Op::Stage(Stage::Lag(k)) => {
                    len = format!("max({len}−{k},0)");
                    let range = hi - lo;
                    lo = (-range).max(i64::MIN as i128);
                    hi = range.min(i64::MAX as i128);
                }
                Op::Stage(t @ (Stage::Window(k) | Stage::Row(k))) => {
                    len = if matches!(t, Stage::Row(_)) {
                        format!("floor(({len})/{k})")
                    } else {
                        format!("max({len}−{},0)", k - 1)
                    };
                    lo = (lo * k as i128).clamp(i64::MIN as i128, i64::MAX as i128);
                    hi = (hi * k as i128).clamp(i64::MIN as i128, i64::MAX as i128);
                }
                Op::Stage(Stage::Scan) => {
                    if lo < 0 {
                        lo = i64::MIN as i128
                    }
                    if hi > 0 {
                        hi = i64::MAX as i128
                    }
                }
                Op::Reverse => (),
                _ => break,
            }
            chain += 1;
        }
        if filtered {
            len = format!("≤ {len}");
        }
        (chain, lo, hi, len)
    }
    pub(super) fn domain(&self) -> Option<String> {
        let (chain, lo, hi, len) = self.bounds();
        let mut info = format!(
            "%{chain} length {len}, keys [{lo},{hi}], cardinality ≤ min(n,{})",
            hi - lo + 1
        );
        if self.graph.nodes.iter().any(|n| n.op == Op::Frequencies) {
            info.push_str("; guarded bitset / packed counters / dense or sparse histogram");
        } else if chain == 0 {
            return None;
        }
        Some(info)
    }

    // Elide a histogram only if none of its rows or source transformations
    // are observable. Reject outliers by replaying the entire checked graph.
    pub(super) fn packed_keys(&self) -> Option<String> {
        let nodes = &self.graph.nodes;
        let freq = nodes.iter().position(|n| n.op == Op::Frequencies)?;
        let keys = freq + 2;
        let Op::KeysByCount { descending } = nodes.get(freq + 1)?.op else {
            return None;
        };
        if nodes.iter().enumerate().any(|(i, n)| n.source != i)
            || self.graph.outputs.iter().any(|(_, id)| *id < keys)
        {
            return None;
        }
        let mut it = "xs.iter().copied()".to_string();
        let mut guard = false;
        for (i, node) in nodes[..freq].iter().enumerate() {
            if let Op::Stage(Stage::Lag(k)) = node.op
                && i == 0
            {
                it = format!("xs.iter().skip({k}).zip(xs).map(|(&b,&a)|b.wrapping_sub(a))");
                guard = true;
            } else {
                it.push_str(match Feature::of(&node.op)? {
                    Feature::Abs => ".map(i64::wrapping_abs)",
                    Feature::Sign => ".map(i64::signum)",
                    Feature::Positive => ".filter(|&x|x>0)",
                });
                guard |= node.op == Op::Abs;
            }
        }
        let mut code = String::from(
            "pub fn kernel(xs:&[i64])->Option<String>{small_keys(xs).or_else(||checked(xs))}\nfn small_keys(xs:&[i64])->Option<String>{\n",
        );
        if guard {
            code.push_str("if magnitude(xs)>i64::MAX as u128/2{return None}\n");
        }
        if let [last] = &nodes[keys..]
            && last.op == Op::Length
            && self.graph.outputs.iter().all(|(_, id)| *id == keys + 1)
        {
            let (chain, lo, hi, _) = self.bounds();
            let known = chain == freq && hi - lo < 64;
            let bias = if lo >= 0 { 0 } else { 32 };
            let check = if known {
                ""
            } else {
                "if high>=64{return None}"
            };
            let update = if known { "" } else { "high|=k;" };
            writeln!(code,"let mut bits=0u64;let mut high=0u64;for v in {it}{{let k=v.wrapping_add({bias}) as u64;bits|=1u64.wrapping_shl(k as u32);{update}}}{check}let v{}=bits.count_ones() as i64;",keys+1).unwrap();
        } else {
            writeln!(code, "let v{keys}=packed::<{descending}>({it},xs.len())?;").unwrap();
            for (i, n) in nodes.iter().enumerate().skip(keys) {
                let rhs = match n.op {
                    Op::Take(k) => format!("v{i}.get(..{k})?"),
                    Op::Product => format!("v{i}.iter().copied().try_fold(1i64,i64::checked_mul)?"),
                    Op::Sum => format!("v{i}.iter().copied().try_fold(0i64,i64::checked_add)?"),
                    Op::Length => format!("v{i}.len() as i64"),
                    _ => return None,
                };
                writeln!(code, "let v{}={rhs};", i + 1).unwrap();
            }
        }
        writeln!(code, "Some(format!({:?}))}}", self.output_format()).unwrap();
        Some(code)
    }
}
