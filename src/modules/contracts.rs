//! Translate scoped declarations to the vector checker's predicate vocabulary.
//! Unsupported forms must stop lowering before any guarantees can be lost.
use super::{Definition, Fragment, Module};
use crate::type_syntax::{self, Length, Shape, Type};
use std::collections::BTreeMap;

#[derive(Debug, serde::Serialize)]
pub struct ContractReference {
    pub site: Fragment,
    pub binding: ContractBinding,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractBinding {
    Parameter(usize),
    Dimension,
    Result,
    Field,
    Index,
}

pub(super) struct VectorSignature {
    pub input: String,
    pub dimension: Option<String>,
    pub result: String,
}

impl Definition {
    /// Whether the scalar interpreter runs this contract, so its clauses can be
    /// any pure Boolean expression. Arrays use the vector checker's vocabulary,
    /// except in functions returning `Result`.
    pub(crate) fn has_scalar_contract(&self) -> bool {
        self.spec.is_some()
            && self.signature_parts().is_some_and(|(input, result)| {
                let array = |ty: &Type<'_>| ty.any(&|ty| matches!(ty.shape, Shape::Array(_)));
                let result = type_syntax::read(&result);
                matches!(result.shape, Shape::Applied("Result", _)) && result.written == result.text
                    || !(input.split('×')).any(|ty| array(&type_syntax::read(ty)))
                        && !array(&result)
            })
    }

    /// Normalize only integer vectors accepted by the scalar shape checker.
    /// Keep the declaration's symbolic length local to the declaration.
    pub(super) fn integer_vector(&self) -> Result<Option<VectorSignature>, String> {
        let ty = self
            .signature
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let Some((arg, result)) = crate::products::arrow(ty.trim_start_matches(':')) else {
            return Ok(None);
        };
        let arg = type_syntax::read(arg);
        let Some((element, [length])) = crate::types::vector(&arg) else {
            return Ok(None);
        };
        let bounded =
            matches!(element.shape, Shape::Bounded(..)) && element.written == element.text;
        if !matches!(element.written, "Int" | "I64") && !bounded {
            return Ok(None);
        }
        let dimension = match length {
            Length::Named(name) => Some(*name),
            Length::Fixed(_) => None,
            _ => return Ok(None),
        };
        let mut output = result.trim().to_owned();
        if let Some(dimension) = dimension {
            let mut places = vec![];
            type_syntax::read(result.trim()).each(&mut |ty| {
                if let Some(Length::Named(name)) = ty.length_of_named_items() {
                    places.push(*name);
                }
            });
            for name in places.into_iter().rev() {
                let start = name.as_ptr() as usize - result.trim().as_ptr() as usize;
                if name == dimension {
                    output.replace_range(start..start + name.len(), "n");
                } else if name == "n" {
                    return Err(format!("{}: unbound output dimension 'n'", self.name.text));
                }
            }
        }
        let element = element.written;
        Ok(Some(VectorSignature {
            input: match dimension {
                Some(_) => format!("Vec {element} _"),
                None => format!("Vec {element} {length}"),
            },
            dimension: dimension.map(str::to_owned),
            result: output,
        }))
    }

    /// Resolve declaration-local operands before asking a particular backend
    /// to interpret the predicate. Predicate operators have no value binding.
    pub fn contract_references(&self) -> Result<Vec<ContractReference>, String> {
        self.scoped_contract_references(&[])
    }

    pub(super) fn scoped_contract_references(
        &self,
        calls: &[super::Reference],
    ) -> Result<Vec<ContractReference>, String> {
        let mut names = BTreeMap::new();
        let mut fields = std::collections::BTreeSet::new();
        let mut refs = vec![];
        if self.spec.is_none() {
            return Ok(refs);
        }
        for (i, p) in self.parameters.iter().flatten().enumerate() {
            for name in p.pattern_names() {
                if name.text == "result" {
                    return Err("parameter collides with contract result".into());
                }
                // Borrow the name from the parameter.
                let start = name.start - p.start;
                let name = &p.text[start..start + name.text.len()];
                names.insert(name, ContractBinding::Parameter(i));
            }
        }
        if self.parameters.is_none() {
            names.insert("input", ContractBinding::Parameter(0));
        }
        let mut output = false;
        for part in &self.signature {
            let tokens = crate::source::scan(&part.text).tokens;
            for (i, t) in tokens.iter().enumerate() {
                let name = &part.text[t.span.clone()];
                if name == "→" {
                    output = true;
                    continue;
                }
                if t.kind != crate::source::Kind::Name {
                    continue;
                }
                if tokens
                    .get(i + 1)
                    .is_some_and(|n| &part.text[n.span.clone()] == ":")
                {
                    if output {
                        fields.insert(name);
                    }
                    continue;
                }
                if !name.starts_with(char::is_lowercase) {
                    continue;
                }
                if output {
                    if !matches!(names.get(name), Some(ContractBinding::Dimension)) {
                        return Err(format!(
                            "line {}: unbound output dimension '{name}'",
                            part.line + 1
                        ));
                    }
                } else if name == "result"
                    || matches!(names.get(name), Some(ContractBinding::Parameter(_)))
                {
                    return Err(format!(
                        "line {}: dimension '{name}' collides with a parameter or result",
                        part.line + 1
                    ));
                } else {
                    names.insert(name, ContractBinding::Dimension);
                }
            }
        }
        for clause in &self.clauses {
            let tokens = crate::source::scan(&clause.text).tokens;
            let word = |i: usize| tokens.get(i).map(|t| &clause.text[t.span.clone()]);
            let post = word(0) == Some("ensures");
            let mut indices = std::collections::BTreeSet::new();
            if post
                && let Some(sum) = tokens
                    .iter()
                    .position(|t| &clause.text[t.span.clone()] == "∑")
            {
                let mut j = sum + 1;
                while tokens
                    .get(j)
                    .is_some_and(|t| t.kind == crate::source::Kind::Name)
                {
                    indices.insert(word(j).unwrap());
                    if word(j + 1) != Some(",") {
                        break;
                    }
                    j += 2;
                }
            }
            // A hyphenated predicate is one operator between operands.
            // Do not swallow names next to subtraction (e.g. `n - typo`).
            let op = clause.text.split_whitespace().nth(2).filter(|s| {
                matches!(
                    *s,
                    "positive-count"
                        | "distinct-count"
                        | "frequency-nonincreasing"
                        | "frequency-nondecreasing"
                        | "ties-by-first-occurrence"
                        | "smallest-of"
                        | "largest-of"
                        | "permutation-of"
                        | "submultiset-of"
                        | "most-frequent-of"
                        | "least-frequent-of"
                        | "sum-of"
                        | "count-of"
                        | "sum-of-squares-of"
                        | "product-of"
                        | "mean-of"
                        | "population-variance-of"
                )
            });
            let op_range = op.and_then(|s| {
                let start = clause.text.find(s)?;
                Some(start..start + s.len())
            });
            for (i, t) in tokens.iter().enumerate().skip(1) {
                if t.kind != crate::source::Kind::Name {
                    continue;
                }
                if op_range.as_ref().is_some_and(|r| r.contains(&t.column)) {
                    continue;
                }
                let text = word(i).unwrap();
                if calls.iter().any(|r| {
                    r.site.line == clause.line
                        && (r.site.start..r.site.end).contains(&(clause.start + t.column))
                }) {
                    continue;
                }
                if word(i - 1) == Some(".") && self.has_scalar_contract() {
                    // The type checker looks up the fields of a parameter.
                    let mut owner = i;
                    while owner >= 2 && word(owner - 1) == Some(".") {
                        owner -= 2;
                    }
                    let root = word(owner).unwrap_or_default();
                    if (post && root == "result")
                        || matches!(names.get(root), Some(ContractBinding::Parameter(_)))
                    {
                        continue;
                    }
                }
                let binding = if word(i - 1) == Some(".") {
                    if i < 2
                        || word(i - 2) != Some("result")
                        || !post
                        || (!self.signature.is_empty() && !fields.contains(text))
                    {
                        let owner = word(i.saturating_sub(2)).unwrap_or_default();
                        let line = clause.line + 1;
                        return Err(if i >= 2 && names.contains_key(owner) {
                            format!(
                                "line {line}: a contract cannot read a field of '{owner}' yet; call a function that reads it, as in 'requires isValid({owner})'"
                            )
                        } else {
                            format!("line {line}: unknown result field '{text}'")
                        });
                    }
                    ContractBinding::Field
                } else if indices.contains(text) {
                    ContractBinding::Index
                } else if post && text == "result" {
                    ContractBinding::Result
                } else if let Some(binding) = names.get(text) {
                    binding.clone()
                } else if (self.has_scalar_contract()
                    && (matches!(text, "if" | "then" | "else" | "and" | "or")
                        || super::stdlib::PRELUDE.contains(&text)))
                    || matches!(
                        text,
                        "length"
                            | "sum"
                            | "mean"
                            | "count"
                            | "positive"
                            | "nonnegative"
                            | "nonempty"
                            | "nondecreasing"
                            | "nonincreasing"
                            | "distinct"
                            | "smallestOf"
                            | "largestOf"
                            | "permutationOf"
                            | "submultisetOf"
                    )
                    || (i == 1 && text != "result" && word(i + 1) == Some("("))
                {
                    continue;
                } else {
                    return Err(format!(
                        "line {}: out-of-scope contract name '{text}'",
                        clause.line + 1
                    ));
                };
                refs.push(ContractReference {
                    site: Fragment {
                        text: text.into(),
                        line: clause.line,
                        start: clause.start + t.column,
                        end: clause.start + t.column + text.len(),
                    },
                    binding,
                });
            }
        }
        Ok(refs)
    }
}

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
    pub(crate) fn vector_signature(&self) -> Result<Option<(String, String)>, String> {
        let Some(VectorSignature {
            input,
            dimension: Some(dimension),
            result,
        }) = self.integer_vector()?
        else {
            return Ok(None);
        };
        if self.parameter_names().any(|p| p.text == dimension) || dimension == "result" {
            return Err(format!(
                "{}: dimension '{dimension}' collides with a parameter or result",
                self.name.text
            ));
        }
        Ok((input == "Vec Int _").then_some((dimension, result)))
    }

    /// Give a synthesized program the declared result shape, and check it.
    pub fn fit_candidate(&self, found: crate::Synthesis) -> Result<crate::Synthesis, String> {
        let found = match self.vector_signature()? {
            Some((_, result)) if !result.starts_with('⟨') => found.unwrap_report()?,
            _ => found,
        };
        self.validate_candidate(&found.graph)?;
        Ok(found)
    }

    pub fn validate_candidate(&self, graph: &crate::Graph) -> Result<(), String> {
        if let Some((_, result)) = self.vector_signature()? {
            crate::types::check_vector_result(graph, &result)?;
        }
        Ok(())
    }
    pub fn header(&self) -> Result<String, String> {
        self.contract_references()?;
        self.predicates(None).map(|lines| lines.join("\n"))
    }

    pub fn specification_claims(
        &self,
        field: Option<&str>,
    ) -> Result<crate::SpecificationClaims, String> {
        use crate::inference::spec::{SpecificationClaims, declaration_claims};
        match self.claims_header() {
            Ok(header) => declaration_claims(&header, field),
            Err(reason) => Ok(SpecificationClaims::unsupported(field, reason)),
        }
    }

    pub fn determination_claims(
        &self,
        selection: &str,
        input: Option<&[i64]>,
    ) -> Result<crate::SpecificationClaims, String> {
        use crate::inference::spec::{SpecificationClaims, determination_claims};
        match self.claims_header() {
            Ok(header) => determination_claims(&header, selection, input),
            Err(reason) => {
                let mut claims = SpecificationClaims::unsupported(None, reason);
                claims.selected_expression = Some(selection.into());
                Ok(claims)
            }
        }
    }

    pub fn check_specification_implementation(
        &self,
        claims: &mut crate::SpecificationClaims,
        project: impl FnOnce() -> Result<super::Project, String>,
    ) {
        use crate::{ClaimStatus, ImplementationClaims};
        claims.implementation = if self.is_hole() {
            ImplementationClaims::unavailable(
                ClaimStatus::Missing,
                "The selected definition has no body.",
            )
        } else {
            match project() {
                Ok(project) => {
                    project.specification_implementation(&self.name.text, &claims.domain)
                }
                Err(reason) => ImplementationClaims::unavailable(ClaimStatus::Inconclusive, reason),
            }
        };
    }

    pub(super) fn claims_header(&self) -> Result<String, String> {
        use crate::{Ty, inference::spec::declared};
        let mut header = self.header()?;
        if self.signature.is_empty() {
            return Ok(header);
        }
        let (_, result) = self
            .vector_signature()?
            .ok_or("Unsupported specification signature.")?;
        let result = type_syntax::read(&result);
        let whole = |ty: &Type<'_>| matches!(ty.written, "Int" | "I64");
        let extra = match crate::types::vector(&result) {
            Some((item, [length])) if whole(item) => match length {
                Length::Any => None,
                Length::Named("n") => Some("ensures result length = input".into()),
                Length::Fixed(length) => Some(format!("ensures result length = {length}")),
                _ => return Err("Unsupported specification result signature.".into()),
            },
            None if whole(&result) || result.written == "F64" => {
                let graph = declared(&header)?;
                let expected = if whole(&result) { Ty::Int } else { Ty::Real };
                if !matches!(graph.outputs.as_slice(), [(name, id)] if name == "result" && graph.ty(*id) == expected)
                {
                    return Err("Unsupported scalar specification signature.".into());
                }
                None
            }
            _ => return Err("Unsupported specification result signature.".into()),
        };
        if let Some(extra) = extra {
            if !header.is_empty() {
                header.push('\n');
            }
            header.push_str(&extra);
        }
        Ok(header)
    }

    pub(super) fn predicates(&self, helper: Option<&str>) -> Result<Vec<String>, String> {
        if self.clauses.is_empty() {
            return Ok(vec![]);
        }
        let vector = self.vector_signature()?;
        if !self.signature.is_empty() && vector.is_none() {
            let signature = self
                .signature
                .iter()
                .map(|part| part.text.trim())
                .collect::<Vec<_>>()
                .join(" ");
            let supported = if self.has_scalar_contract() {
                "synth and spec work only for functions from a list of integers for now"
            } else {
                "spec clauses are supported only for functions from a list of integers or without arrays for now"
            };
            return Err(format!(
                "{}: {supported}, such as `Vec Int n → Int`, not `{}`",
                self.name.text,
                signature.trim_start_matches(':').trim()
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
                // Relational report and rank expressions use the checker's
                // canonical input and field names. Rewrite operands by token.
                if post && (matches!(words.get(1), Some(&("=" | "∈"))) || expr.contains("count("))
                {
                    if helper.is_some() {
                        return Err(error());
                    }
                    let mut translated = expr.to_owned();
                    let tokens = crate::source::scan(expr).tokens;
                    for (i, t) in tokens.iter().enumerate().rev() {
                        let name = &expr[t.span.clone()];
                        if name == "result"
                            && tokens
                                .get(i + 1)
                                .is_some_and(|n| &expr[n.span.clone()] == ".")
                        {
                            translated.replace_range(t.span.start..tokens[i + 1].span.end, "");
                        } else if name == param
                            && (i == 0 || &expr[tokens[i - 1].span.clone()] != ".")
                        {
                            translated.replace_range(t.span.clone(), "input");
                        }
                    }
                    return Ok(format!("{kind} {translated}"));
                }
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
                    [x, "smallest-of", arg] if arg.strip_prefix("positive-") == Some(param) => {
                        (target(x)?, "smallest-of positive-input".into())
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
