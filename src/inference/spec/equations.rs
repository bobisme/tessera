//! Resolve dependencies by name, independently of implementation slots.
//! Only reduce an equation to a metric when the ordered operations agree.
use crate::contract::Metric;
use std::collections::BTreeMap;

pub(super) fn present(source: &str) -> bool {
    if crate::quantile::present(source) {
        return false;
    }
    source.lines().take_while(|l| !l.contains('←')).any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("ensures") && matches!(words.nth(1), Some("=" | "×" | "*"))
    })
}

enum Expr<'a> {
    Metric(Metric),
    Alias(&'a str),
    Divide(&'a str, &'a str),
    Variance(&'a str),
}

fn expression<'a>(words: &[&'a str]) -> Result<Expr<'a>, String> {
    use Metric::*;
    Ok(match words {
        [word, "input"] => Expr::Metric(
            Metric::parse(word).ok_or_else(|| format!("unknown scalar formula: {word}"))?,
        ),
        ["=", "length", "input"] => Expr::Metric(Count),
        ["=", "sum", "input"] => Expr::Metric(Sum),
        ["=", "product", "input"] => Expr::Metric(Product),
        ["=", "∑i", "input[i]²"] | ["=", "sum", "(input²)"] => Expr::Metric(Energy),
        ["=", "∑i,j", "(input[i]", "-", "input[j])²"] => Expr::Metric(Distance),
        ["=", name] => Expr::Alias(name),
        ["=", a, "÷" | "/", b] => Expr::Divide(a, b),
        ["=", "mean", "((input", "-", tail] if tail.ends_with(")²)") => {
            Expr::Variance(tail.strip_suffix(")²)").unwrap())
        }
        ["×" | "*", den, "=", num] => {
            return Err(format!(
                "cannot infer exact multiplication from binary64 division: (1 ÷ 49) × 49 rounds to 0.9999999999999999. For rounded division explicitly write = {num} ÷ {den}"
            ));
        }
        _ => return Err(format!("unsupported scalar equation: {}", words.join(" "))),
    })
}

pub(crate) fn normalize(source: &str) -> Result<Option<String>, String> {
    if !present(source) {
        return Ok(None);
    }
    let mut lines = source.lines().map(str::to_owned).collect::<Vec<_>>();
    let mut pending = BTreeMap::new();
    for (i, line) in source.lines().enumerate() {
        if line.contains('←') {
            break;
        }
        let words = line.split_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            [] | ["requires", "input", ..] => continue,
            ["ensures", name, rest @ ..] => {
                if *name == "input"
                    || !name.starts_with(char::is_alphabetic)
                    || !name
                        .chars()
                        .all(|c| c == '_' || (c.is_alphanumeric() && c != '²'))
                {
                    return Err(format!("invalid report field: {name}"));
                }
                let expr = expression(rest).map_err(|e| format!("line {} ({name}): {e}", i + 1))?;
                if pending.insert(*name, (i, expr)).is_some() {
                    return Err(format!("multiple equations for {name}"));
                }
                if pending.len() > 16 {
                    return Err("report exceeds 16 fields".into());
                }
            }
            _ => {
                return Err(format!(
                    "line {}: expected scalar report declaration",
                    i + 1
                ));
            }
        }
    }
    let mut known = BTreeMap::new();
    while !pending.is_empty() {
        let mut resolved = vec![];
        for (&name, &(i, ref expr)) in &pending {
            let lookup = |dep: &str| {
                if !known.contains_key(dep) && !pending.contains_key(dep) {
                    return Err(format!("{name}: unknown field {dep}"));
                }
                Ok(known.get(dep).copied())
            };
            let metric = match expr {
                Expr::Metric(m) => *m,
                Expr::Alias(dep) => match lookup(dep)? {
                    Some(m) => m,
                    None => continue,
                },
                Expr::Divide(a, b) => match (lookup(a)?, lookup(b)?) {
                    (Some(Metric::Sum), Some(Metric::Count)) => Metric::Mean,
                    (None, _) | (_, None) => continue,
                    _ => return Err(format!("{name}: supported quotient requires sum ÷ length")),
                },
                Expr::Variance(dep) => match lookup(dep)? {
                    Some(Metric::Mean) => Metric::Variance,
                    None => continue,
                    _ => {
                        return Err(format!(
                            "{name}: deviations must be centered on the input mean"
                        ));
                    }
                },
            };
            lines[i] = format!(
                "ensures {name} {}",
                crate::contract::Predicate::Reduction(metric)
            );
            resolved.push((name, metric));
        }
        if resolved.is_empty() {
            return Err(format!(
                "cyclic or underdetermined equations: {}",
                pending.keys().copied().collect::<Vec<_>>().join(", ")
            ));
        }
        for (name, m) in resolved {
            pending.remove(name);
            known.insert(name, m);
        }
    }
    Ok(Some(lines.join("\n")))
}
