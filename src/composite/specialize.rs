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
    pub(super) fn domain(&self) -> Option<String> {
        let (chain, lo, hi, len) = types::domain(&self.graph, self.input)?;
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
    pub(super) fn packed_keys(&self) -> Option<(String, bool)> {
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
            let (chain, lo, hi, _) = types::domain(&self.graph, self.input)?;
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
        Some((code, guard))
    }
}
