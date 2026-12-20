//! A seed and a validated recipe identify the exact input across runs.
use super::{Feature, Input, JsonExample, MAX_ITEMS};
use crate::random::{Distribution, Draw, Key, Label};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const BYTE_EDGES: &[&[u8]] = &[
    b"",
    b"\0A\x7f",
    &[0xc2, 0x80, 0xdf, 0xbf],
    &[0xe0, 0xa0, 0x80, 0xed, 0x9f, 0xbf, 0xee, 0x80, 0x80],
    &[0xf0, 0x90, 0x80, 0x80, 0xf4, 0x8f, 0xbf, 0xbf],
    &[0x80],
    &[b'a', 0xc2, b'b'],
    &[0xe2, 0x82],
    &[0xe0, 0x9f, 0xbf],
    &[0xed, 0xa0, 0x80],
    &[0xf4, 0x90, 0x80, 0x80],
];
const SCALARS: &[char] = &[
    '\0',
    '\n',
    '"',
    '\\',
    '\u{7f}',
    '\u{80}',
    '\u{7ff}',
    '\u{800}',
    '\u{d7ff}',
    '\u{e000}',
    '\u{ffff}',
    '\u{10000}',
    '\u{10ffff}',
    'λ',
    '🙂',
    'e',
    '\u{301}',
];
const FIXED: usize = BYTE_EDGES.len() + JsonExample::ALL.len() + 1;
const MAX_RECIPE: usize = 4;

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Recipe(Vec<u32>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bytes,
    Text,
    Json,
}

fn kind(draw: u32) -> Kind {
    match draw as usize {
        draw if draw < BYTE_EDGES.len() => Kind::Bytes,
        draw if draw + 1 < FIXED => Kind::Json,
        draw if draw + 1 == FIXED => Kind::Text,
        draw if (draw - FIXED).is_multiple_of(2) => Kind::Bytes,
        _ => Kind::Text,
    }
}

fn guided(draw: u32) -> bool {
    draw as usize >= FIXED && (draw as usize - FIXED) % 4 >= 2
}

pub(super) fn choose(
    draw: u32,
    parents: &BTreeMap<Feature, Recipe>,
    coverage: &BTreeMap<Feature, u32>,
) -> Recipe {
    let mut steps = Vec::new();
    if guided(draw)
        && let Some((_, parent)) = parents
            .iter()
            .filter(|(_, parent)| kind(parent.0[0]) == kind(draw) && parent.0.len() < MAX_RECIPE)
            .min_by_key(|(feature, _)| coverage[feature])
    {
        steps.extend_from_slice(&parent.0);
    }
    steps.push(draw);
    Recipe(steps)
}

impl Recipe {
    pub(super) fn validate(&self, draws: u32) -> Result<u32, &'static str> {
        let Some((&first, rest)) = self.0.split_first() else {
            return Err("empty round-trip generator recipe");
        };
        let last = *self.0.last().expect("nonempty recipe");
        if self.0.len() > MAX_RECIPE
            || last >= draws
            || !self.0.windows(2).all(|pair| pair[0] < pair[1])
            || !rest
                .iter()
                .all(|&draw| guided(draw) && kind(draw) == kind(first))
        {
            return Err("invalid round-trip generator recipe");
        }
        Ok(last)
    }

    pub(super) fn input(&self, seed: u64) -> Input {
        let first = self.0[0];
        let index = first as usize;
        let mut input = match kind(first) {
            Kind::Bytes if index < BYTE_EDGES.len() => Input::Bytes(BYTE_EDGES[index].to_vec()),
            Kind::Json => Input::Json(JsonExample::ALL[index - BYTE_EDGES.len()]),
            Kind::Text if index + 1 == FIXED => Input::Text(SCALARS.to_vec()),
            kind => {
                let mut sample = Sampler::new(seed, first);
                let len = sample.below(MAX_ITEMS + 1);
                match kind {
                    Kind::Bytes => Input::Bytes((0..len).map(|_| sample.byte()).collect()),
                    Kind::Text => Input::Text((0..len).map(|_| sample.scalar()).collect()),
                    Kind::Json => unreachable!("fixed JSON oracle"),
                }
            }
        };
        for &draw in &self.0[1..] {
            let mut sample = Sampler::new(seed, draw);
            match &mut input {
                Input::Bytes(bytes) => {
                    let value = sample.byte();
                    sample.edit(bytes, value);
                }
                Input::Text(chars) => {
                    let value = sample.scalar();
                    sample.edit(chars, value);
                }
                Input::Json(_) => unreachable!("JSON examples have no mutation recipe"),
            }
        }
        input
    }
}

struct Sampler {
    draw: Draw,
    next: u64,
}

impl Sampler {
    fn new(seed: u64, draw: u32) -> Self {
        let draw = Key::new(seed)
            .derive(Label::Text("local-roundtrip/1".into()))
            .derive(Label::Int(draw.into()))
            .prepare(Distribution::UniformI64 {
                lower: 0,
                upper: 1 << 32,
            })
            .expect("fixed generator interval");
        Self { draw, next: 0 }
    }

    fn below(&mut self, upper: usize) -> usize {
        let n = self.draw.at(self.next).expect("power-of-two sampler") as usize;
        self.next += 1;
        n % upper
    }

    fn byte(&mut self) -> u8 {
        self.below(256) as u8
    }

    fn scalar(&mut self) -> char {
        if self.below(2) == 0 {
            return SCALARS[self.below(SCALARS.len())];
        }
        let n = self.below(0x110000 - 0x800) as u32;
        char::from_u32(if n < 0xd800 { n } else { n + 0x800 }).expect("Unicode scalar")
    }

    fn edit<T>(&mut self, items: &mut Vec<T>, value: T) {
        let at = self.below(items.len() + 1);
        match self.below(3) {
            0 if at < items.len() => {
                items.remove(at);
            }
            1 if at < items.len() => items[at] = value,
            _ if items.len() < MAX_ITEMS => items.insert(at, value),
            _ => {}
        }
    }
}
