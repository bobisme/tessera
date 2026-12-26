//! Random inputs for property tests over typed values, and their reduction.
use super::{Kind, Plan, Scalar, ScalarOp, runtime::Nominal, table_storage::Table};
use crate::{
    SourceSpan,
    modules::variants::LinkedTypes,
    random::{Distribution, Key, Label},
};
use std::sync::Arc;

mod lines;
mod order;

/// Names the drawing scheme. Change it when the same seed draws other values.
pub(crate) const VERSION: &str = "typed-values/1";
const LONGEST: usize = 8;
const DEEPEST: usize = 4;
const LONGEST_WORD: usize = 32;
const INTS: [i64; 5] = [0, 1, -1, i64::MIN, i64::MAX];
const REALS: [f64; 10] = [0.0, 1.0, -1.0, 0.5, -0.5, 0.1, 1e-300, 1e15, 1e300, -1e300];
/// Characters that parsers, printers and Unicode handling often get wrong.
const RUNES: [char; 24] = [
    'a', 'b', 'c', 'A', '0', '1', '-', ' ', ',', '.', ':', '"', '\'', '\\', '{', '\n', '\r', '\t',
    '\0', 'é', '\u{301}', '\u{feff}', '日', '😀',
];

/// A variant's case name and the types it holds.
type Case = (Arc<str>, Vec<Kind>);

/// What a property draws, with constants from the program that are worth
/// trying: a parser that looks for "--by" rarely sees it otherwise.
pub(crate) struct Domain<'a> {
    kinds: &'a [Kind],
    types: &'a LinkedTypes,
    words: Vec<Arc<str>>,
    ints: Vec<i64>,
    /// Only a search uses these: adding them to properties would change what
    /// a seed draws.
    reals: Vec<f64>,
    /// What given texts are made of, by input. Without it, texts vary by
    /// character.
    material: Vec<Option<lines::Material>>,
}

struct Source {
    key: Key,
    next: u64,
    size: usize,
    words: Vec<Arc<str>>,
    /// The input that is being varied.
    input: usize,
}

impl Source {
    /// A number in `0..count`.
    fn below(&mut self, count: usize) -> usize {
        self.between(0, count as i64) as usize
    }

    fn between(&mut self, lower: i64, upper: i64) -> i64 {
        self.next += 1;
        self.key
            .prepare(Distribution::UniformI64 { lower, upper })
            .and_then(|draw| draw.at(self.next))
            // Only an empty range or 256 rejections in a row can fail.
            .unwrap_or(lower)
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())].clone()
    }
}

impl Plan {
    /// Whether both entries take the same inputs.
    pub(crate) fn same_inputs(&self, other: &Self) -> bool {
        self.inputs == other.inputs
    }

    /// The inputs a property can draw, or why it cannot draw one of them.
    pub(crate) fn domain<'a>(&'a self, types: &'a LinkedTypes) -> Result<Domain<'a>, String> {
        if self.extent_signature.is_some() {
            return Err(
                "a property cannot draw an array with a named length here; use Seq instead of Vec"
                    .into(),
            );
        }
        let mut domain = Domain {
            kinds: &self.inputs,
            types,
            words: vec![],
            ints: vec![],
            reals: vec![],
            material: vec![],
        };
        for kind in domain.kinds {
            domain.check(kind, &mut vec![])?;
        }
        (domain.words, domain.ints) = self.constants(|_| true);
        Ok(domain)
    }

    /// Texts and whole numbers in the source, each once.
    fn constants(&self, own: impl Fn(&SourceSpan) -> bool) -> (Vec<Arc<str>>, Vec<i64>) {
        let (mut words, mut ints) = (vec![], vec![]);
        for step in &self.steps {
            if !step.origin.as_ref().is_none_or(&own) {
                continue;
            }
            match &step.op {
                ScalarOp::Constant(Scalar::String(word), _)
                    if (1..=LONGEST_WORD).contains(&word.len())
                        && !words.contains(&word.shared()) =>
                {
                    words.push(word.shared());
                }
                ScalarOp::Constant(Scalar::Rune(rune), _) => {
                    let word = rune.to_string().into();
                    if !words.contains(&word) {
                        words.push(word);
                    }
                }
                ScalarOp::Constant(Scalar::Int(value), _)
                    if let Ok(value) = value.word_or_error()
                        && !ints.contains(&value) =>
                {
                    ints.push(value);
                }
                _ => {}
            }
        }
        (words, ints)
    }

    /// As `domain`, and also draws the F64 constants of the program.
    pub(crate) fn search_domain<'a>(
        &'a self,
        types: &'a LinkedTypes,
    ) -> Result<Domain<'a>, String> {
        let mut domain = self.domain(types)?;
        for step in &self.steps {
            if let ScalarOp::Constant(Scalar::Real(value), _) = step.op
                && !domain.reals.contains(&value)
            {
                domain.reals.push(value);
            }
        }
        Ok(domain)
    }
}

/// Every text inside a value.
fn texts<'a>(value: &'a Scalar, found: &mut Vec<&'a str>) {
    match value {
        Scalar::String(text) => found.push(text),
        Scalar::Seq(items) => items.iter().for_each(|item| texts(item, found)),
        Scalar::Tuple(items) => items.iter().for_each(|item| texts(item, found)),
        Scalar::Record(fields) => fields.iter().for_each(|(_, item)| texts(item, found)),
        Scalar::Option(Some(item)) | Scalar::Result(Ok(item) | Err(item)) => texts(item, found),
        _ => {}
    }
}

impl Domain<'_> {
    /// Vary texts by the lines, words and numbers of these inputs, and by the
    /// constants that `own` says are in the source of the program itself.
    pub(crate) fn learn(
        &mut self,
        examples: &[Vec<Scalar>],
        plan: &Plan,
        own: impl Fn(&SourceSpan) -> bool,
    ) {
        (self.words, self.ints) = plan.constants(own);
        self.material = (0..self.kinds.len())
            .map(|at| {
                let mut found = vec![];
                for inputs in examples {
                    texts(&inputs[at], &mut found);
                }
                lines::Material::new(found.into_iter())
            })
            .collect();
    }

    fn cases(&self, id: &Nominal, kind: &Kind) -> Result<Vec<Case>, String> {
        self.types
            .cases
            .get(id)
            .ok_or_else(|| format!("{} values cannot be drawn", id.name))?
            .iter()
            .map(|case| {
                Ok((
                    case.case.as_str().into(),
                    case.payload_kinds(kind, &self.types.names)?,
                ))
            })
            .collect()
    }

    fn check(&self, kind: &Kind, seen: &mut Vec<Kind>) -> Result<(), String> {
        match kind {
            Kind::Int(_)
            | Kind::I64
            | Kind::U8
            | Kind::Real
            | Kind::F32
            | Kind::Bool
            | Kind::Unit
            | Kind::Rune
            | Kind::String
            | Kind::Bytes => Ok(()),
            Kind::Seq(item) | Kind::Set(item) | Kind::Option(item) => self.check(item, seen),
            Kind::Dense(cell, shape) if shape.iter().all(Option::is_some) => self.check(cell, seen),
            Kind::Map(a, b) | Kind::Result(a, b) => {
                self.check(a, seen)?;
                self.check(b, seen)
            }
            Kind::Tuple(items) => items.iter().try_for_each(|item| self.check(item, seen)),
            Kind::Record(fields) => fields
                .iter()
                .try_for_each(|(_, field)| self.check(field, seen)),
            Kind::Nominal(id) | Kind::Applied(id, _) if id.opaque => Err(format!(
                "{} is opaque, so a property cannot draw one; draw its parts and build it in the property",
                id.name
            )),
            Kind::Nominal(id) | Kind::Applied(id, _) if !id.secret => {
                if seen.contains(kind) {
                    return Ok(());
                }
                seen.push(kind.clone());
                for (_, payload) in self.cases(id, kind)? {
                    for item in &payload {
                        self.check(item, seen)?;
                    }
                }
                Ok(())
            }
            _ => Err(format!("a property cannot draw values of type {kind}")),
        }
    }

    /// The first draw is the simplest input. Later draws grow.
    pub(crate) fn draw(&self, seed: u64, draw: u32) -> Vec<Scalar> {
        if draw == 0 {
            return self.kinds.iter().map(|kind| self.simplest(kind)).collect();
        }
        let mut source = Source {
            key: Key::new(seed)
                .derive(Label::Text(VERSION.into()))
                .derive(Label::Int(draw.into())),
            next: 0,
            size: (1 + draw as usize / 8).min(LONGEST),
            words: vec![],
            input: 0,
        };
        self.kinds
            .iter()
            .map(|kind| self.value(&mut source, kind, 0))
            .collect()
    }

    /// Whether a value can be built without any of the variants in `avoid`.
    fn ends(&self, kind: &Kind, avoid: &mut Vec<Kind>) -> bool {
        match kind {
            Kind::Result(ok, error) => self.ends(ok, avoid) || self.ends(error, avoid),
            Kind::Dense(cell, _) => self.ends(cell, avoid),
            Kind::Tuple(items) => items.iter().all(|item| self.ends(item, avoid)),
            Kind::Record(fields) => fields.iter().all(|(_, item)| self.ends(item, avoid)),
            Kind::Nominal(id) | Kind::Applied(id, _) => {
                if avoid.contains(kind) {
                    return false;
                }
                avoid.push(kind.clone());
                let cases = self.cases(id, kind).expect("checked variant");
                let ends = cases
                    .iter()
                    .any(|(_, payload)| payload.iter().all(|item| self.ends(item, avoid)));
                avoid.pop();
                ends
            }
            _ => true,
        }
    }

    fn simplest(&self, kind: &Kind) -> Scalar {
        self.simplest_without(kind, &mut vec![])
    }

    /// The simplest value that has none of the variants in `avoid`, which
    /// grows on the way down, so a type that holds itself ends.
    fn simplest_without(&self, kind: &Kind, avoid: &mut Vec<Kind>) -> Scalar {
        match kind {
            Kind::I64 | Kind::U8 => Scalar::int(0),
            Kind::Int(range) => Scalar::int(range.map_or(0, |(low, high)| 0.clamp(low, high))),
            Kind::Real => Scalar::Real(0.0),
            Kind::F32 => Scalar::F32(0.0),
            Kind::Bool => Scalar::Bool(false),
            Kind::Unit => Scalar::Unit,
            Kind::Rune => Scalar::Rune('a'),
            Kind::String => Scalar::String("".into()),
            Kind::Bytes => Scalar::Bytes([].into()),
            Kind::Seq(_) => Scalar::Seq([].into()),
            Kind::Map(..) => Scalar::Map(Table::default().into()),
            Kind::Set(_) => Scalar::Set(Table::default().into()),
            Kind::Option(_) => Scalar::Option(None),
            Kind::Result(ok, error) => Scalar::Result(if self.ends(ok, avoid) {
                Ok(self.simplest_without(ok, avoid).into())
            } else {
                Err(self.simplest_without(error, avoid).into())
            }),
            Kind::Dense(cell, shape) => dense(shape, |_| self.simplest_without(cell, avoid)),
            Kind::Tuple(items) => Scalar::Tuple(
                items
                    .iter()
                    .map(|k| self.simplest_without(k, avoid))
                    .collect(),
            ),
            Kind::Record(fields) => Scalar::Record(
                fields
                    .iter()
                    .map(|(name, kind)| (name.as_str().into(), self.simplest_without(kind, avoid)))
                    .collect(),
            ),
            Kind::Nominal(id) | Kind::Applied(id, _) => {
                avoid.push(kind.clone());
                let (case, payload) = self
                    .cases(id, kind)
                    .expect("checked variant")
                    .into_iter()
                    .filter(|(_, payload)| payload.iter().all(|item| self.ends(item, avoid)))
                    .min_by_key(|(_, payload)| payload.len())
                    .expect("a variant has a finite value");
                let items = payload
                    .iter()
                    .map(|k| self.simplest_without(k, avoid))
                    .collect();
                avoid.pop();
                Scalar::Variant(id.clone(), case, items)
            }
            _ => unreachable!("checked property input"),
        }
    }

    fn value(&self, source: &mut Source, kind: &Kind, depth: usize) -> Scalar {
        if depth > DEEPEST {
            return self.simplest(kind);
        }
        let deeper = depth + 1;
        let length = |source: &mut Source| {
            let most = source.size >> depth.min(3);
            source.below(most + 1)
        };
        match kind {
            Kind::Int(_) | Kind::I64 | Kind::U8 => Scalar::int(self.int(source, kind.interval())),
            Kind::Real if !self.reals.is_empty() && source.below(4) == 0 => {
                let value = source.pick(&self.reals);
                Scalar::Real(if source.below(2) == 0 { value } else { -value })
            }
            Kind::Real => Scalar::Real(real(source)),
            Kind::F32 => Scalar::F32((real(source) as f32).clamp(f32::MIN, f32::MAX)),
            Kind::Bool => Scalar::Bool(source.below(2) == 1),
            Kind::Unit => Scalar::Unit,
            Kind::Rune => Scalar::Rune(source.pick(&RUNES)),
            Kind::String => {
                let word = self.string(source);
                source.words.push(word.clone());
                Scalar::String(word.into())
            }
            Kind::Bytes => {
                let length = length(source);
                Scalar::Bytes(match source.below(4) {
                    0 => (0..length).map(|_| source.between(0, 256) as u8).collect(),
                    // Most bytes in programs are text, sometimes damaged.
                    1 => {
                        let mut bytes = self.string(source).as_bytes().to_vec();
                        let at = source.below(bytes.len() + 1);
                        bytes.insert(at, source.between(128, 256) as u8);
                        bytes.into()
                    }
                    _ => self.string(source).as_bytes().into(),
                })
            }
            Kind::Seq(item) => {
                let length = length(source);
                Scalar::Seq(
                    (0..length)
                        .map(|_| self.value(source, item, deeper))
                        .collect(),
                )
            }
            Kind::Map(key, item) => {
                let mut table = Table::default();
                for _ in 0..length(source) {
                    let key = self.value(source, key, deeper);
                    let item = self.value(source, item, deeper);
                    if let Ok(key) = (&key).try_into() {
                        table.insert(key, item);
                    }
                }
                Scalar::Map(table.into())
            }
            Kind::Set(item) => {
                let mut table = Table::default();
                for _ in 0..length(source) {
                    if let Ok(key) = (&self.value(source, item, deeper)).try_into() {
                        table.insert(key, ());
                    }
                }
                Scalar::Set(table.into())
            }
            Kind::Option(item) => Scalar::Option(
                (source.below(4) > 0).then(|| self.value(source, item, deeper).into()),
            ),
            Kind::Result(ok, error) => Scalar::Result(if source.below(2) == 0 {
                Ok(self.value(source, ok, deeper).into())
            } else {
                Err(self.value(source, error, deeper).into())
            }),
            Kind::Dense(cell, shape) => dense(shape, |_| self.value(source, cell, deeper)),
            Kind::Tuple(items) => Scalar::Tuple(
                items
                    .iter()
                    .map(|k| self.value(source, k, deeper))
                    .collect(),
            ),
            Kind::Record(fields) => Scalar::Record(
                fields
                    .iter()
                    .map(|(name, kind)| (name.as_str().into(), self.value(source, kind, deeper)))
                    .collect(),
            ),
            Kind::Nominal(id) | Kind::Applied(id, _) => {
                let (case, payload) = source.pick(&self.cases(id, kind).expect("checked variant"));
                let items = payload
                    .iter()
                    .map(|k| self.value(source, k, deeper))
                    .collect();
                Scalar::Variant(id.clone(), case, items)
            }
            _ => unreachable!("checked property input"),
        }
    }

    /// One of `count` inputs to vary for this draw.
    pub(crate) fn pick(&self, seed: u64, draw: u32, count: usize) -> usize {
        let mut source = Source {
            key: Key::new(seed)
                .derive(Label::Text("bases/1".into()))
                .derive(Label::Int(draw.into())),
            next: 0,
            size: LONGEST,
            words: vec![],
            input: 0,
        };
        source.below(count)
    }

    /// Change some small parts of an input.
    pub(crate) fn vary(&self, seed: u64, draw: u32, inputs: &[Scalar]) -> Vec<Scalar> {
        let mut source = Source {
            key: Key::new(seed)
                .derive(Label::Text("variations/1".into()))
                .derive(Label::Int(draw.into())),
            next: 0,
            size: LONGEST,
            words: vec![],
            input: 0,
        };
        let mut inputs = inputs.to_vec();
        let changes = if self.material.is_empty() {
            1 + source.below(3)
        } else if source.below(2) == 0 {
            // A strict format refuses most texts with several changes.
            1
        } else {
            2 + source.below(5)
        };
        for _ in 0..changes {
            let at = source.below(inputs.len());
            source.input = at;
            inputs[at] = self.varied(&mut source, &self.kinds[at], &inputs[at], 0);
        }
        for (input, material) in inputs.iter_mut().zip(&self.material) {
            if let (Scalar::String(text), Some(material)) = (&*input, material) {
                *input = Scalar::String(material.repair(&mut source, text).into());
            }
        }
        inputs
    }

    fn varied(&self, source: &mut Source, kind: &Kind, value: &Scalar, depth: usize) -> Scalar {
        if let Scalar::String(text) = value
            && let Some(Some(material)) = self.material.get(source.input)
        {
            let text = material.vary(source, text, (&self.words, &self.ints));
            return Scalar::String(text.into());
        }
        if depth > DEEPEST || source.below(8) == 0 {
            return self.value(source, kind, depth);
        }
        let deeper = depth + 1;
        match (kind, value) {
            (Kind::Int(None) | Kind::I64, Scalar::Int(x))
                if let Ok(x) = x.word_or_error()
                    && source.below(2) == 0 =>
            {
                Scalar::int(x.saturating_add(source.pick(&[-1, 1])))
            }
            (_, Scalar::String(text)) => {
                let runes: Vec<_> = text.chars().collect();
                let runes = edited(source, &runes, |source, _| source.pick(&RUNES));
                Scalar::String(String::from_iter(runes).into())
            }
            (_, Scalar::Bytes(bytes)) => Scalar::Bytes(
                edited(source, bytes, |source, _| {
                    // Mostly ASCII, since most bytes in programs are text.
                    let rune = source.pick(&RUNES);
                    u8::try_from(rune).unwrap_or_else(|_| source.between(0, 256) as u8)
                })
                .into(),
            ),
            (Kind::Seq(item), Scalar::Seq(items)) => Scalar::Seq(
                edited(source, items, |source, old| match old {
                    Some(old) => self.varied(source, item, old, deeper),
                    None => self.value(source, item, deeper),
                })
                .into(),
            ),
            (Kind::Option(item), Scalar::Option(Some(x))) => {
                Scalar::Option(Some(self.varied(source, item, x, deeper).into()))
            }
            (Kind::Result(ok, _), Scalar::Result(Ok(x))) => {
                Scalar::Result(Ok(self.varied(source, ok, x, deeper).into()))
            }
            (Kind::Result(_, error), Scalar::Result(Err(x))) => {
                Scalar::Result(Err(self.varied(source, error, x, deeper).into()))
            }
            (Kind::Tuple(kinds), Scalar::Tuple(items)) if !items.is_empty() => {
                let i = source.below(items.len());
                let part = self.varied(source, &kinds[i], &items[i], deeper);
                Scalar::Tuple(replaced(items, i, part).into())
            }
            (Kind::Record(kinds), Scalar::Record(fields)) if !fields.is_empty() => {
                let i = source.below(fields.len());
                let (name, old) = &fields[i];
                let part = self.varied(source, &kinds[i].1, old, deeper);
                Scalar::Record(replaced(fields, i, (name.clone(), part)).into())
            }
            _ => self.value(source, kind, depth),
        }
    }

    fn int(&self, source: &mut Source, range: Option<(i64, i64)>) -> i64 {
        let value = match source.below(8) {
            // Small inputs come first, so that overflow does not hide other mistakes.
            0 | 3 | 4 if source.size < 3 => source.between(0, 9),
            0 => source.pick(&INTS),
            1 | 2 if !self.ints.is_empty() => {
                let near = source.between(-1, 2);
                source.pick(&self.ints).saturating_add(near)
            }
            3 => source.between(i64::MIN, i64::MAX),
            4 => source.between(-1000, 1001),
            5 => source.between(-8, 0),
            // Lengths and positions are usually small and not negative.
            _ => source.between(0, 9),
        };
        match range {
            Some((low, high)) if value < low || value > high => {
                let width = i128::from(high) - i128::from(low) + 1;
                (i128::from(low) + (i128::from(value) - i128::from(low)).rem_euclid(width)) as i64
            }
            _ => value,
        }
    }

    fn string(&self, source: &mut Source) -> Arc<str> {
        match source.below(8) {
            // Repeat a word, so that lookups and duplicates can match.
            0 | 1 if !source.words.is_empty() => {
                let index = source.below(source.words.len());
                return source.words[index].clone();
            }
            2 | 3 if !self.words.is_empty() => return source.pick(&self.words),
            _ => {}
        }
        let mut text = String::new();
        for _ in 0..source.below(source.size + 1) {
            match source.below(6) {
                0 if !self.words.is_empty() => text.push_str(&source.pick(&self.words)),
                1 | 2 => text.push(source.pick(&['a', 'b', '1'])),
                _ => text.push(source.pick(&RUNES)),
            }
        }
        text.into()
    }

    /// Reduce an input while `fails` holds, spending at most `budget` checks.
    pub(crate) fn shrink(
        &self,
        mut inputs: Vec<Scalar>,
        mut budget: u32,
        mut fails: impl FnMut(&[Scalar]) -> bool,
    ) -> Vec<Scalar> {
        loop {
            let mut reduced = false;
            for at in 0..inputs.len() {
                // Reduce one input as far as it goes before the next.
                'input: loop {
                    let candidates = match (&inputs[at], self.material.get(at)) {
                        (Scalar::String(text), Some(Some(material))) => {
                            lines::simpler(material, text)
                                .into_iter()
                                .map(|text| Scalar::String(text.into()))
                                .collect()
                        }
                        (value, _) => self.simpler(&self.kinds[at], value),
                    };
                    for candidate in candidates {
                        if budget == 0 {
                            return inputs;
                        }
                        budget -= 1;
                        let previous = std::mem::replace(&mut inputs[at], candidate);
                        if fails(&inputs) {
                            reduced = true;
                            continue 'input;
                        }
                        inputs[at] = previous;
                    }
                    break;
                }
            }
            if !reduced {
                return inputs;
            }
        }
    }

    /// Candidates to replace `value`, each strictly simpler than it.
    fn simpler(&self, kind: &Kind, value: &Scalar) -> Vec<Scalar> {
        let mut found = vec![self.simplest(kind)];
        match (kind, value) {
            (Kind::Int(_) | Kind::I64 | Kind::U8, Scalar::Int(x))
                if let Ok(x) = x.word_or_error() =>
            {
                found.extend(
                    // Halve the distance removed each time, to land on a boundary.
                    (1..63)
                        .map(move |k| x - x / (1 << k))
                        .take_while(move |&closer| closer != x)
                        .chain([x - x.signum(), x.saturating_neg()])
                        .filter(|x| {
                            kind.interval()
                                .is_none_or(|(low, high)| (low..=high).contains(x))
                        })
                        .map(Scalar::int),
                )
            }
            (Kind::Real, &Scalar::Real(x)) => {
                found.extend(simpler_real(x).map(Scalar::Real));
            }
            (Kind::F32, &Scalar::F32(x)) => {
                found.extend(simpler_real(x.into()).map(|x| Scalar::F32(x as f32)));
            }
            (_, Scalar::Rune(_)) => found.push(Scalar::Rune('b')),
            (_, Scalar::String(text)) => {
                let runes: Vec<char> = text.chars().collect();
                let whole = |runes: Vec<char>| Scalar::String(String::from_iter(runes).into());
                found.extend(shorter(&runes).map(whole));
                for i in 0..runes.len() {
                    found.push(whole(replaced(&runes, i, 'a')));
                }
            }
            (_, Scalar::Bytes(bytes)) => {
                found.extend(shorter(bytes).map(|part| Scalar::Bytes(part.into())));
                for i in 0..bytes.len() {
                    found.push(Scalar::Bytes(replaced(bytes, i, 0).into()));
                }
            }
            (Kind::Seq(item), Scalar::Seq(items)) => {
                found.extend(shorter(items).map(|part| Scalar::Seq(part.into())));
                for (i, x) in items.iter().enumerate() {
                    for simple in self.simpler(item, x) {
                        found.push(Scalar::Seq(replaced(items, i, simple).into()));
                    }
                }
            }
            (Kind::Dense(cell, _), Scalar::Dense { shape, cells }) => {
                for (i, x) in cells.iter().enumerate() {
                    for simple in self.simpler(cell, x) {
                        found.push(Scalar::Dense {
                            shape: shape.clone(),
                            cells: replaced(cells, i, simple).into(),
                        });
                    }
                }
            }
            (Kind::Map(_, item), Scalar::Map(table)) => {
                for (key, x) in table.iter() {
                    let mut smaller = (**table).clone();
                    smaller.remove(key);
                    found.push(Scalar::Map(smaller.into()));
                    let key = Scalar::from(key);
                    for simple in self.simpler(item, x) {
                        if let Ok(key) = (&key).try_into() {
                            let mut changed = (**table).clone();
                            changed.insert(key, simple);
                            found.push(Scalar::Map(changed.into()));
                        }
                    }
                }
            }
            (_, Scalar::Set(table)) => {
                for (key, ()) in table.iter() {
                    let mut smaller = (**table).clone();
                    smaller.remove(key);
                    found.push(Scalar::Set(smaller.into()));
                }
            }
            (Kind::Option(item), Scalar::Option(Some(x))) => found.extend(
                self.simpler(item, x)
                    .into_iter()
                    .map(|x| Scalar::Option(Some(x.into()))),
            ),
            (Kind::Result(ok, _), Scalar::Result(Ok(x))) => found.extend(
                self.simpler(ok, x)
                    .into_iter()
                    .map(|x| Scalar::Result(Ok(x.into()))),
            ),
            (Kind::Result(_, error), Scalar::Result(Err(x))) => found.extend(
                self.simpler(error, x)
                    .into_iter()
                    .map(|x| Scalar::Result(Err(x.into()))),
            ),
            (Kind::Tuple(kinds), Scalar::Tuple(items)) => {
                for (i, (kind, x)) in kinds.iter().zip(items.iter()).enumerate() {
                    for simple in self.simpler(kind, x) {
                        found.push(Scalar::Tuple(replaced(items, i, simple).into()));
                    }
                }
            }
            (Kind::Record(kinds), Scalar::Record(fields)) => {
                for (i, ((_, kind), (name, x))) in kinds.iter().zip(fields.iter()).enumerate() {
                    for simple in self.simpler(kind, x) {
                        let field = (name.clone(), simple);
                        found.push(Scalar::Record(replaced(fields, i, field).into()));
                    }
                }
            }
            (Kind::Nominal(_) | Kind::Applied(..), Scalar::Variant(id, case, items)) => {
                let cases = self.cases(id, kind).expect("checked variant");
                let (_, kinds) = cases
                    .iter()
                    .find(|(name, _)| name == case)
                    .expect("drawn case");
                for (i, (kind, x)) in kinds.iter().zip(items.iter()).enumerate() {
                    for simple in self.simpler(kind, x) {
                        let items = replaced(items, i, simple).into();
                        found.push(Scalar::Variant(id.clone(), case.clone(), items));
                    }
                }
            }
            _ => {}
        }
        let limit = cost(value);
        found.retain(|candidate| cost(candidate) < limit);
        found
    }
}

fn real(source: &mut Source) -> f64 {
    match source.below(4) {
        0 => source.pick(&REALS),
        1 => source.between(-8000, 8001) as f64 / 8.0,
        2 => source.between(-1_000_000, 1_000_001) as f64 / 1000.0,
        _ => source.between(-8, 9) as f64,
    }
}

fn simpler_real(x: f64) -> impl Iterator<Item = f64> {
    (1..63)
        .map(move |k| (x - x / (1u64 << k) as f64).trunc())
        .chain([x.trunc(), x.trunc() - x.signum(), -x])
}

fn dense(shape: &[Option<usize>], cell: impl FnMut(usize) -> Scalar) -> Scalar {
    let shape: Arc<[usize]> = shape.iter().map(|n| n.expect("checked extent")).collect();
    let cells = (0..shape.iter().product()).map(cell).collect();
    Scalar::Dense { shape, cells }
}

/// `items` without one block, trying large blocks first.
fn shorter<T: Clone>(items: &[T]) -> impl Iterator<Item = Vec<T>> {
    std::iter::successors(Some(items.len().div_ceil(2)), |width| Some(width / 2))
        .take_while(|width| *width > 0)
        .flat_map(move |width| {
            (0..=items.len() - width)
                .step_by(width)
                .map(move |at| [&items[..at], &items[at + width..]].concat())
        })
}

fn replaced<T: Clone>(items: &[T], at: usize, item: T) -> Vec<T> {
    let mut items = items.to_vec();
    items[at] = item;
    items
}

/// How large a value is, then how unusual its parts are.
fn cost(value: &Scalar) -> (usize, u128) {
    fn all(start: usize, parts: impl Iterator<Item = (usize, u128)>) -> (usize, u128) {
        parts.fold((start, 0), |(size, weight), (more, extra)| {
            (size + more, weight.saturating_add(extra))
        })
    }
    // Whole numbers are simpler than fractions, and positive than negative.
    fn number(x: f64) -> (usize, u128) {
        let fraction = u128::from(x.fract() != 0.0) << 110;
        let sign = u128::from(x.is_sign_negative());
        (0, fraction + (x.abs().min(1e30) * 2.0) as u128 + sign)
    }
    fn rune(c: char) -> u128 {
        match c {
            'a' => 0,
            'b' => 1,
            c => u128::from(u32::from(c)) + 2,
        }
    }
    match value {
        Scalar::Int(x) => match x.word_or_error() {
            Ok(x) => (0, u128::from(x.unsigned_abs()) * 2 + u128::from(x < 0)),
            Err(_) => (0, u128::MAX),
        },
        Scalar::Real(x) => number(*x),
        Scalar::F32(x) => number(f64::from(*x)),
        Scalar::Bool(x) => (0, u128::from(*x)),
        Scalar::Rune(c) => (0, rune(*c)),
        Scalar::String(text) => all(0, text.chars().map(|c| (1, rune(c)))),
        Scalar::Bytes(bytes) => all(0, bytes.iter().map(|&b| (1, b.into()))),
        Scalar::Seq(items) => all(items.len(), items.iter().map(cost)),
        Scalar::Dense { cells, .. } => all(0, cells.iter().map(cost)),
        Scalar::Map(table) => all(table.len(), table.iter().map(|(_, x)| cost(x))),
        Scalar::Set(table) => (table.len(), 0),
        Scalar::Option(Some(x)) | Scalar::Result(Err(x)) => all(1, std::iter::once(cost(x))),
        Scalar::Result(Ok(x)) => cost(x),
        Scalar::Tuple(items) => all(0, items.iter().map(cost)),
        Scalar::Record(fields) => all(0, fields.iter().map(|(_, x)| cost(x))),
        Scalar::Variant(_, _, items) => all(items.len(), items.iter().map(cost)),
        _ => (0, 0),
    }
}

/// Add, remove, repeat or change one item.
fn edited<T: Clone>(
    source: &mut Source,
    items: &[T],
    mut item: impl FnMut(&mut Source, Option<&T>) -> T,
) -> Vec<T> {
    let mut items = items.to_vec();
    if items.is_empty() || source.below(2) == 0 {
        let at = source.below(items.len() + 1);
        let new = item(source, None);
        items.insert(at, new);
        return items;
    }
    let at = source.below(items.len());
    match source.below(4) {
        0 => drop(items.remove(at)),
        1 => items.insert(at, items[at].clone()),
        _ => items[at] = item(source, Some(&items[at])),
    }
    items
}
