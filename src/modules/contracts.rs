//! Translate scoped declarations to the vector checker's predicate vocabulary.
//! Unsupported forms must stop lowering before any guarantees can be lost.
use super::{Definition, Module};

impl Module {
    pub fn select_spec(&self, only: Option<&str>, synthesis: bool) -> Result<&Definition, String> {
        let eligible = |d: &&Definition| {
            if synthesis {
                d.is_hole()
            } else {
                d.spec.is_some()
            }
        };
        let candidates: Vec<_> = self.definitions.iter().filter(eligible).collect();
        let kind = if synthesis { "hole" } else { "contract" };
        let chosen = match (only, candidates.as_slice()) {
            (Some(name), _) => candidates
                .iter()
                .find(|d| d.name.text == name)
                .copied()
                .ok_or_else(|| format!("no local {kind} named '{name}'"))?,
            (None, [d]) => d,
            (None, []) => return Err(format!("no local {kind}")),
            (None, many) => {
                return Err(format!(
                    "ambiguous {kind}; use --only with one of: {}",
                    many.iter()
                        .map(|d| d.name.text.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        };
        if chosen.spec.is_none() {
            return Err(format!(
                "{}: missing specification for hole",
                chosen.name.text
            ));
        }
        Ok(chosen)
    }
}

impl Definition {
    /// A symbolic Vec Int input matches the reference graph's entire input
    /// domain. Narrower or higher-rank signatures need the array checker.
    pub(super) fn vector_signature(&self) -> Result<Option<(String, String)>, String> {
        let ty = self
            .signature
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let Some((input, output)) = ty.trim_start_matches(':').split_once('→') else {
            return Ok(None);
        };
        let tokens = input.split_whitespace().collect::<Vec<_>>();
        let ["Vec", "Int", dimension] = tokens.as_slice() else {
            return Ok(None);
        };
        if !super::identifier(dimension) {
            return Ok(None);
        }
        if self
            .parameters
            .iter()
            .flatten()
            .any(|p| p.text == *dimension)
            || *dimension == "result"
        {
            return Err(format!(
                "{}: dimension '{dimension}' collides with a parameter or result",
                self.name.text
            ));
        }
        let result = match output.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["Vec", el @ ("Int" | "Real"), d] if d == dimension => format!("Vec {el} n"),
            ["Vec", "Int" | "Real", d] if *d == "_" || d.parse::<usize>().is_ok() => {
                output.trim().into()
            }
            ["Int" | "Real"] => output.trim().into(),
            _ => return Ok(None),
        };
        Ok(Some((dimension.to_string(), result)))
    }

    pub fn validate_candidate(&self, graph: &crate::Graph) -> Result<(), String> {
        if let Some((_, result)) = self.vector_signature()? {
            crate::types::check_vector_result(graph, &result)?;
        }
        Ok(())
    }
    pub fn header(&self) -> Result<String, String> {
        self.predicates(None).map(|lines| lines.join("\n"))
    }

    pub(super) fn predicates(&self, helper: Option<&str>) -> Result<Vec<String>, String> {
        if self.clauses.is_empty() {
            return Ok(vec![]);
        }
        let vector = self.vector_signature()?;
        if !self.signature.is_empty() && vector.is_none() {
            return Err(format!(
                "{}: typed contracts require signature checking",
                self.name.text
            ));
        }
        let param = match self.parameters.as_deref() {
            Some([x]) if x.text != "result" => x.text.as_str(),
            None => "input",
            _ => return Err("vector contracts require one parameter distinct from result".into()),
        };
        let prefix = helper.map(|id| format!("{id}.")).unwrap_or_default();
        self.clauses
            .iter()
            .map(|c| {
                let (kind, expr) = c.text.split_once(char::is_whitespace).unwrap();
                let expr = expr.trim();
                let post = kind == "ensures";
                let error = || {
                    format!(
                        "line {}: unsupported or out-of-scope predicate: {}",
                        c.line + 1,
                        expr
                    )
                };
                let target = |s: &str| -> Result<String, String> {
                    if !post && s == param {
                        Ok("input".into())
                    } else if post && s == "result" {
                        Ok("result".into())
                    } else if post
                        && let Some(field) =
                            s.strip_prefix("result.").filter(|s| super::identifier(s))
                    {
                        Ok(field.into())
                    } else {
                        Err(error())
                    }
                };
                let words = expr.split_whitespace().collect::<Vec<_>>();
                let (subject, predicate) = match words.as_slice() {
                    [dim, op, k]
                        if !post
                            && vector.as_ref().is_some_and(|(d, _)| d == dim)
                            && matches!(*op, "=" | "≥" | ">=" | ">") =>
                    {
                        let n = k.parse::<usize>().map_err(|_| error())?;
                        let n = if *op == ">" {
                            n.checked_add(1).ok_or_else(error)?
                        } else {
                            n
                        };
                        (
                            "input".to_string(),
                            format!("length {} {n}", if *op == "=" { "=" } else { "≥" }),
                        )
                    }
                    ["length", x, op, k] if matches!(*op, ">" | "≥" | ">=" | "=") => {
                        let n = k.parse::<usize>().map_err(|_| error())?;
                        let len = if *op == ">" {
                            n.checked_add(1).ok_or_else(error)?
                        } else {
                            n
                        };
                        (
                            target(x)?,
                            format!("length {} {len}", if *op == "=" { "=" } else { "≥" }),
                        )
                    }
                    [p, x]
                        if matches!(
                            *p,
                            "positive"
                                | "nonnegative"
                                | "nonempty"
                                | "nondecreasing"
                                | "nonincreasing"
                                | "distinct"
                        ) =>
                    {
                        (target(x)?, p.to_string())
                    }
                    [x, "≥" | ">=", "0"] => (target(x)?, "nonnegative".into()),
                    [x, p, arg] if *arg == param && p.ends_with("-of") => {
                        (target(x)?, format!("{p} input"))
                    }
                    [x, p]
                        if matches!(
                            *p,
                            "positive"
                                | "nonnegative"
                                | "nonempty"
                                | "nondecreasing"
                                | "nonincreasing"
                                | "distinct"
                                | "frequency-nonincreasing"
                                | "frequency-nondecreasing"
                                | "ties-by-first-occurrence"
                        ) =>
                    {
                        (target(x)?, p.to_string())
                    }
                    [x, p, op, n]
                        if matches!(*p, "length" | "positive-count" | "distinct-count")
                            && matches!(*op, "=" | "≥" | ">=")
                            && n.parse::<usize>().is_ok() =>
                    {
                        (target(x)?, format!("{p} {op} {n}"))
                    }
                    _ if post && expr.ends_with(')') => {
                        let (op, args) =
                            expr[..expr.len() - 1].split_once('(').ok_or_else(error)?;
                        let (output, input) = args.split_once(',').ok_or_else(error)?;
                        if input.trim() != param {
                            return Err(error());
                        }
                        let op = match op {
                            "smallestOf" => "smallest-of",
                            "largestOf" => "largest-of",
                            "permutationOf" => "permutation-of",
                            "submultisetOf" => "submultiset-of",
                            _ => return Err(error()),
                        };
                        (target(output.trim())?, format!("{op} input"))
                    }
                    _ => return Err(error()),
                };
                Ok(format!("{kind} {prefix}{subject} {predicate}"))
            })
            .collect()
    }
}
