//! Required integer extents use only checked, host-independent operations.
use super::{Fragment, Project, Reference, Resolved, Target, resolve::location};
use crate::source::{self, Kind, Token};
use std::{collections::BTreeMap, path::Path};

const VERSION: &str = "extent/1";
const MAX_DEPTH: usize = 48;
const MAX_BYTES: usize = 65536;
const MAX_STEPS: usize = 65536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetWidth {
    Bits32,
    Bits64,
}

#[derive(Debug)]
pub struct Extent {
    pub value: u64,
    pub cache_key: blake3::Hash,
}

struct Evaluator<'a> {
    project: &'a Project,
    fuel: usize,
    bytes: usize,
    hash: blake3::Hasher,
}

/// Whether a definition such as `limit ← 100` stands beside others, or one is
/// written or used in a way that needs a message. Only the linker knows these values.
pub(super) fn used(text: &str) -> bool {
    let mut bare = false;
    let mut typed = false;
    let mut lambda = false;
    let mut count = 0;
    for line in text.lines() {
        let name = source::name_len(line);
        if name == 0 || line.starts_with("requires ") || line.starts_with("ensures ") {
            continue;
        }
        count += 1;
        let rest = line[name..].trim_start();
        bare |= rest.starts_with('←');
        // `main ← x ↦ x + 1` can stand alone.
        lambda |= rest.starts_with(['←', ':'])
            && rest
                .split_once('←')
                .is_some_and(|(_, body)| body.contains('↦'));
        typed |= rest.starts_with(':')
            && rest
                .split_once('←')
                .is_some_and(|(ty, _)| crate::products::arrow(ty).is_none());
    }
    typed
        || (bare || lambda)
            && match Project::trial(text.into()) {
                Ok(project) => project.files.values().any(|file| {
                    let module = &file.module;
                    !super::in_library(&module.file)
                        && (count > 1 || lambda)
                        && module
                            .definitions
                            .iter()
                            .any(|def| def.constant || def.gives > 0)
                }),
                Err(message) => {
                    message.contains(" is a value, ")
                        || message.contains(" is a function; write ")
                        || message.contains(" combines functions ")
                }
            }
}

/// Refuse `limit(xs)` and `limit()` for a value `limit ← 100`.
pub(super) fn refuse_call(
    file: &Path,
    reference: &Reference,
    parts: &[Fragment],
) -> Result<(), String> {
    let site = &reference.site;
    let called = || {
        parts.iter().any(|part| {
            // A part can have several lines; its first starts at `start`.
            let row = site.line.checked_sub(part.line);
            let line = row.and_then(|row| part.text.lines().nth(row));
            let offset = if row == Some(0) { part.start } else { 0 };
            let rest = line.and_then(|line| line.get(site.end.checked_sub(offset)?..));
            rest.is_some_and(|rest| rest.trim_start().starts_with('('))
        })
    };
    if reference.constant && called() {
        return Err(called_value(&location(file, site), &site.text));
    }
    Ok(())
}

pub(super) fn called_value(at: &str, name: &str) -> String {
    format!("{at}: '{name}' is a value, not a function; write '{name}' without parentheses")
}

impl Project {
    /// Record which definitions without a parameter list are values, in the
    /// definitions and in the references to them.
    pub(super) fn mark_constants(&self, file: &mut Resolved) -> Result<(), String> {
        for def in &mut file.module.definitions {
            let summary = &file.effects[&def.name.text];
            (def.constant, def.gives) = (summary.constant, summary.gives);
        }
        let definitions = &file.module.definitions;
        let constant = |target: &Target| {
            let own = target.module == file.module.file;
            let mut own = definitions
                .iter()
                .filter(|d| own && Some(&d.name.text) == target.definition.as_ref());
            own.next()
                .or_else(|| self.definition(target))
                .is_some_and(|d| d.constant)
        };
        for def in definitions {
            for reference in file
                .references
                .get_mut(&def.name.text)
                .into_iter()
                .flatten()
            {
                reference.constant = constant(&reference.target);
                refuse_call(&file.module.file, reference, &def.clauses)?;
            }
        }
        Ok(())
    }

    /// Evaluate one closed expression, without its surrounding `extent(...)`.
    pub fn required_extent(
        &self,
        file: &Path,
        expression: &str,
        width: TargetWidth,
        steps: usize,
    ) -> Result<Extent, String> {
        let module = self.files.get(file).ok_or("unknown extent module")?;
        let steps = steps.min(MAX_STEPS);
        if expression.len() > MAX_BYTES {
            return Err("constant expression byte limit exceeded".into());
        }
        let mut hash = blake3::Hasher::new_derive_key("tessera required extent");
        hash.update(VERSION.as_bytes());
        hash.update(&[match width {
            TargetWidth::Bits32 => 32,
            TargetWidth::Bits64 => 64,
        }]);
        for n in [steps, MAX_BYTES, MAX_DEPTH, expression.len()] {
            hash.update(&(n as u64).to_le_bytes());
        }
        hash.update(module.snapshot.as_bytes());
        hash.update(expression.as_bytes());
        let mut eval = Evaluator {
            project: self,
            fuel: steps,
            bytes: MAX_BYTES,
            hash,
        };
        let result = eval.eval(file, expression, &BTreeMap::new(), 0)?;
        let value = u64::try_from(result).map_err(|_| "negative constant extent")?;
        if width == TargetWidth::Bits32 && value > u32::MAX as u64 {
            return Err("extent exceeds 32-bit target width".into());
        }
        Ok(Extent {
            value,
            cache_key: eval.hash.finalize(),
        })
    }

    pub(super) fn expand_extents(
        &self,
        file: &Path,
        part: &Fragment,
    ) -> Result<Option<Fragment>, String> {
        if !part.text.contains("extent") {
            return Ok(None);
        }
        let tokens = source::scan(&part.text).tokens;
        let word = |i: usize| &part.text[tokens[i].span.clone()];
        let mut result = String::new();
        let mut cursor = 0;
        let mut i = 0;
        while i + 1 < tokens.len() {
            if word(i) != "extent" || word(i + 1) != "(" {
                i += 1;
                continue;
            }
            let start = tokens[i].span.start;
            let expr = tokens[i + 1].span.end;
            let mut depth = 1;
            i += 2;
            while i < tokens.len() {
                match word(i) {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
                i += 1;
            }
            let at = format!(
                "{}:{}:{}",
                file.display(),
                part.position(start).0 + 1,
                part.position(start).1 + 1
            );
            let end = tokens
                .get(i)
                .ok_or_else(|| format!("{at}: unclosed extent"))?;
            let width = if cfg!(target_pointer_width = "32") {
                TargetWidth::Bits32
            } else {
                TargetWidth::Bits64
            };
            let extent = self
                .required_extent(file, &part.text[expr..end.span.start], width, MAX_STEPS)
                .map_err(|err| format!("{at}: required extent: {err}"))?;
            result.push_str(&part.text[cursor..start]);
            result.push_str(&extent.value.to_string());
            cursor = end.span.end;
            i += 1;
        }
        if cursor == 0 {
            return Ok(None);
        }
        result.push_str(&part.text[cursor..]);
        Ok(Some(Fragment {
            text: result,
            ..part.clone()
        }))
    }
}

impl Evaluator<'_> {
    fn step(&mut self, depth: usize) -> Result<(), String> {
        if depth >= MAX_DEPTH {
            return Err("constant nesting limit exceeded".into());
        }
        self.fuel = self
            .fuel
            .checked_sub(1)
            .ok_or("constant step limit exceeded")?;
        Ok(())
    }

    fn eval(
        &mut self,
        file: &Path,
        text: &str,
        locals: &BTreeMap<String, i64>,
        depth: usize,
    ) -> Result<i64, String> {
        self.bytes = self
            .bytes
            .checked_sub(text.len())
            .ok_or("constant expression byte limit exceeded")?;
        let scan = source::scan(text);
        if let Some(error) = scan.problems.first() {
            return Err(error.to_string());
        }
        let mut p = Parser {
            file,
            text,
            tokens: &scan.tokens,
            i: 0,
            locals,
        };
        let value = p.expression(self, depth, 0)?;
        if p.i != p.tokens.len() {
            return Err("unsupported operation in required constant".into());
        }
        Ok(value)
    }

    fn call(&mut self, target: &Target, args: &[i64], depth: usize) -> Result<i64, String> {
        self.step(depth)?;
        let def = self
            .project
            .definition(target)
            .ok_or("missing constant definition")?;
        let owner = &self.project.files[&target.module];
        let effects = &owner.effects[&def.name.text];
        let at = format!("{} {}", location(&target.module, &def.name), def.name.text);
        if !effects.inferred.is_empty()
            || effects.unresolved_callback
            || !effects.callback_variables.is_empty()
        {
            return Err(format!("{at}: effectful call in required constant"));
        }
        let params = def.parameters.as_deref().unwrap_or_default();
        if params.len() != args.len()
            || def.is_type_declaration()
            || def.is_hole()
            || !def.clauses.is_empty()
        {
            return Err(format!(
                "{at}: expected a defined integer helper of matching arity without contracts"
            ));
        }
        if !def.signature.is_empty() {
            let signature = def
                .signature
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
                .split_whitespace()
                .collect::<String>();
            let expected = if params.is_empty() {
                "()".to_owned()
            } else {
                vec!["Int"; params.len()].join("×")
            };
            let signature = signature.trim_start_matches(':').replace("I64", "Int");
            if signature != format!("{expected}→Int") && !(def.constant && signature == "Int") {
                return Err(format!(
                    "{at}: constant helper must have Int inputs and result"
                ));
            }
        }
        self.hash.update(owner.snapshot.as_bytes());
        self.hash.update(&(def.name.line as u64).to_le_bytes());
        let mut locals: BTreeMap<_, _> = params
            .iter()
            .zip(args)
            .map(|(p, v)| (p.text.clone(), *v))
            .collect();
        let Some((body, bindings)) = def.body.split_last() else {
            return Err(format!("{at}: expected an integer expression"));
        };
        for binding in bindings {
            let Some((name, rhs)) = binding.text.split_once('←') else {
                return Err(format!("{at}: expected immutable local binding"));
            };
            let name = name.trim();
            if !source::identifier(name) || locals.contains_key(name) {
                return Err(format!("{at}: invalid or duplicate local binding"));
            }
            let v = self
                .eval(&target.module, rhs, &locals, depth + 1)
                .map_err(|e| format!("{at} → {name}: {e}"))?;
            locals.insert(name.into(), v);
        }
        self.eval(&target.module, &body.text, &locals, depth + 1)
            .map_err(|e| format!("{at} → {e}"))
    }
}

struct Parser<'a> {
    file: &'a Path,
    text: &'a str,
    tokens: &'a [Token],
    i: usize,
    locals: &'a BTreeMap<String, i64>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        self.tokens
            .get(self.i)
            .map_or("", |t| &self.text[t.span.clone()])
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == s {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<(), String> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected '{s}' in constant"))
        }
    }
    fn target(&mut self, eval: &Evaluator<'_>) -> Result<Target, String> {
        let mut path = vec![];
        loop {
            let t = self
                .tokens
                .get(self.i)
                .filter(|t| t.kind == Kind::Name)
                .ok_or("expected constant helper name")?;
            path.push(Fragment {
                text: self.peek().into(),
                line: t.line,
                start: t.span.start,
                end: t.span.end,
            });
            self.i += 1;
            if !self.eat(".") {
                break;
            }
        }
        let reference = eval
            .project
            .value_reference(&eval.project.files[self.file], &path)?
            .ok_or("unsupported primitive in constant")?;
        if reference.site.end != path.last().unwrap().end {
            return Err("constant projections unsupported".into());
        }
        Ok(reference.target)
    }
    fn expression(
        &mut self,
        eval: &mut Evaluator<'_>,
        depth: usize,
        min: u8,
    ) -> Result<i64, String> {
        eval.step(depth)?;
        let negative = self.eat("-") || self.eat("−");
        let name = self.peek();
        let mut value = if self
            .tokens
            .get(self.i)
            .is_some_and(|t| t.kind == Kind::Number)
        {
            self.i += 1;
            source::signed_int(&format!("{}{name}", if negative { "-" } else { "" }))?
        } else if negative {
            self.expression(eval, depth + 1, 3)?
                .checked_neg()
                .ok_or("constant negation overflow")?
        } else if self.eat("(") {
            let v = self.expression(eval, depth + 1, 0)?;
            self.expect(")")?;
            v
        } else if let Some(v) = self.locals.get(name) {
            self.i += 1;
            *v
        } else if matches!(name, "iterate" | "exactDiv")
            && !eval.project.files[self.file].bindings.contains_key(name)
        {
            self.i += 1;
            self.expect("(")?;
            let a = self.expression(eval, depth + 1, 0)?;
            self.expect(",")?;
            let b = self.expression(eval, depth + 1, 0)?;
            if name == "iterate" {
                self.expect(",")?;
                let target = self.target(eval)?;
                self.expect(")")?;
                if a <= 0 {
                    return Err("constant iterate requires a positive count".into());
                }
                let mut v = b;
                for _ in 0..a {
                    v = eval.call(&target, &[v], depth + 1)?;
                }
                v
            } else {
                self.expect(")")?;
                let v = a
                    .checked_div(b)
                    .ok_or("constant division by zero or overflow")?;
                if a % b != 0 {
                    return Err("non-integral exactDiv in extent".into());
                }
                v
            }
        } else {
            let target = self.target(eval)?;
            let mut args = vec![];
            if self.eat("(") && !self.eat(")") {
                loop {
                    args.push(self.expression(eval, depth + 1, 0)?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(")")?;
            }
            eval.call(&target, &args, depth + 1)?
        };
        loop {
            let op = self.peek();
            let level = match op {
                "+" | "-" | "−" => 1,
                "*" | "×" => 2,
                "/" | "÷" => {
                    return Err("F64 division cannot bind an integer extent; use exactDiv".into());
                }
                _ => break,
            };
            if level < min {
                break;
            }
            self.i += 1;
            let rhs = self.expression(eval, depth + 1, level + 1)?;
            value = match op {
                "+" => value.checked_add(rhs),
                "-" | "−" => value.checked_sub(rhs),
                _ => value.checked_mul(rhs),
            }
            .ok_or("constant integer overflow")?;
        }
        Ok(value)
    }
}
