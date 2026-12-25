//! Recognize ordered marker maps: any present, all absent, or one of each.
mod scan;
use super::super::{
    Binary, Block, Evaluation, Exit, Kind, Layout, Plan, Scalar, ScalarOp, Step, Sum, TextOp,
    bytes::ByteOp,
    patterns::{Pattern, Projection, SumCase},
    sums,
};
use memchr::memmem::Finder;
use scan::Markers;

pub(in crate::composite::scalars) struct Search {
    source: Source,
    // For an ordered pair this describes the first test; the second is opposite.
    exclude: bool,
}

enum Source {
    Literals(Markers),
    OrderedPair(Box<[Finder<'static>; 2]>),
    QueryPair([usize; 2]),
    Captured {
        slot: usize,
        forbidden: Option<Box<Finder<'static>>>,
    },
}

impl Search {
    pub(in crate::composite::scalars) fn explanation(&self) -> &'static str {
        match &self.source {
            Source::QueryPair(_) if self.exclude => " [two runtime queries; exclude then require]",
            Source::QueryPair(_) => " [two runtime queries; require then exclude]",
            Source::OrderedPair(_) if self.exclude => {
                " [ordered literal pair; exclude then require]"
            }
            Source::OrderedPair(_) => " [ordered literal pair; require then exclude]",
            Source::Captured {
                forbidden: Some(_), ..
            } if self.exclude => " [query and literal; exclude then require]",
            Source::Captured {
                forbidden: Some(_), ..
            } => " [query and literal; require then exclude]",
            Source::Captured { .. } if self.exclude => " [prepared query per map; exclude matches]",
            Source::Literals(m) if self.exclude && !m.is_single() => {
                " [shared literal search; exclude matches]"
            }
            Source::Literals(_) if self.exclude => " [prepared literal search; exclude matches]",
            Source::Captured { .. } => " [prepared query per map]",
            Source::Literals(m) if m.is_single() => " [prepared literal search]",
            Source::Literals(_) => " [shared literal search]",
        }
    }

    pub(in crate::composite::scalars) fn evaluate(
        &self,
        plan: &Plan,
        map: usize,
        run: &Evaluation<'_, '_, '_>,
    ) -> Result<(Option<usize>, Scalar), Exit> {
        match &self.source {
            Source::QueryPair(slots) => scan_queries(plan, map, run, *slots, self.exclude),
            Source::OrderedPair(pair) => {
                let min = pair[0].needle().len();
                scan(plan, map, run, |line| {
                    let found = line.len() >= min && pair[0].find(line).is_some();
                    (found != self.exclude) && (pair[1].find(line).is_some() == self.exclude)
                })
            }
            Source::Literals(markers) => scan(plan, map, run, |line| {
                markers.contains(line) != self.exclude
            }),
            Source::Captured { slot, forbidden } => {
                let mut found = lazy_query(&run.values[*slot]);
                match forbidden {
                    None => scan(plan, map, run, |line| found(line) != self.exclude),
                    Some(no) if self.exclude => scan(plan, map, run, |line| {
                        no.find(line).is_none() && found(line)
                    }),
                    Some(no) => scan(plan, map, run, |line| {
                        found(line) && no.find(line).is_none()
                    }),
                }
            }
        }
    }
}

// Keep the two on-stack finders out of the common literal dispatch frame.
#[inline(never)]
fn scan_queries(
    plan: &Plan,
    map: usize,
    run: &Evaluation<'_, '_, '_>,
    [left, right]: [usize; 2],
    exclude: bool,
) -> Result<(Option<usize>, Scalar), Exit> {
    let mut first = lazy_query(&run.values[left]);
    let mut second = lazy_query(&run.values[right]);
    scan(plan, map, run, |line| {
        (first(line) != exclude) && (second(line) == exclude)
    })
}

// Borrow only for this map invocation. Short-circuiting or short rows can
// avoid preprocessing a query altogether, even inside a nested map.
fn lazy_query(value: &Scalar) -> impl FnMut(&[u8]) -> bool + '_ {
    let Scalar::String(query) = value else {
        unreachable!("checked search query")
    };
    let mut finder = None;
    move |line| {
        line.len() >= query.len()
            && finder
                .get_or_insert_with(|| Finder::new(query.as_bytes()))
                .find(line)
                .is_some()
    }
}

enum Operand<'a> {
    Literal(&'a str),
    Query(usize),
}

// The same checked expansion consumes 33 steps for a captured string and
// 34 for a literal. Neither the map item nor the join belongs to the range.
fn operand(plan: &Plan, item: usize, steps: std::ops::Range<usize>) -> Option<(Operand<'_>, bool)> {
    match steps.len() {
        33 => {
            let (slot, exclude) = captured(plan, steps.start.checked_sub(1)?, item)?;
            Some((Operand::Query(slot), exclude))
        }
        34 => {
            let (literal, exclude) = predicate(&plan.steps, steps.start, item)?;
            Some((Operand::Literal(literal), exclude))
        }
        _ => None,
    }
}

fn pair(plan: &Plan, item: usize, end: usize) -> Option<Search> {
    let join = &plan.steps[end - 1];
    let ScalarOp::Logical { rhs, and } = &join.op else {
        return None;
    };
    if join.src != rhs.steps.start || rhs.steps.end != end - 1 || rhs.result != end - 1 {
        return None;
    }
    let (left, exclude) = operand(plan, item, item..join.src)?;
    let (right, other) = operand(plan, item, rhs.steps.clone())?;
    use Operand::{Literal, Query};
    let source = match (left, right) {
        (Literal(a), Literal(b)) if exclude == other && *and == exclude => {
            Source::Literals(Markers::new(&[a, b]))
        }
        _ if !*and || exclude == other => return None,
        (Literal(a), Literal(b)) => {
            Source::OrderedPair(Box::new([a, b].map(|s| Finder::new(s).into_owned())))
        }
        (Query(a), Query(b)) => Source::QueryPair([a, b]),
        (Literal(s), Query(slot)) if exclude => Source::Captured {
            slot,
            forbidden: Some(Box::new(Finder::new(s).into_owned())),
        },
        (Query(slot), Literal(s)) if other => Source::Captured {
            slot,
            forbidden: Some(Box::new(Finder::new(s).into_owned())),
        },
        _ => return None,
    };
    Some(Search { source, exclude })
}

pub(super) fn recognize(plan: &Plan, item: usize, body: &Block) -> Option<Search> {
    let mut base = body.steps.start;
    // Each literal predicate has 34 steps plus a MapItem or lazy connective.
    // A captured query omits the literal step.
    if !matches!(body.steps.len(), 34 | 35 | 68..=70 | 105)
        || item != base + 1
        || body.result != body.steps.end
        || !matches!(plan.steps[base].op, ScalarOp::MapItem)
        || !matches!(plan.slots[item], Kind::String)
    {
        return None;
    }
    if body.steps.len() == 34 {
        let (slot, exclude) = captured(plan, base, item)?;
        return Some(Search {
            source: Source::Captured {
                slot,
                forbidden: None,
            },
            exclude,
        });
    }
    if matches!(body.steps.len(), 68..=70) {
        return pair(plan, item, body.steps.end);
    }
    base += 1;
    let mut literals = [""; 3];
    let (first, exclude) = predicate(&plan.steps, base, item)?;
    literals[0] = first;
    let mut count = 1;
    base += 34;
    while base < body.steps.end {
        let join = &plan.steps[base + 34];
        let ScalarOp::Logical { rhs, and } = &join.op else {
            return None;
        };
        if join.src != base || rhs.steps != (base..base + 34) || rhs.result != base + 34 {
            return None;
        }
        let (literal, next_exclude) = predicate(&plan.steps, base, item)?;
        // Only OR of presence tests and AND of absence tests reduce to
        // one existential search, with the latter negating its result.
        if *and != exclude || next_exclude != exclude {
            return None;
        }
        literals[count] = literal;
        count += 1;
        base += 35;
    }
    Some(Search {
        source: Source::Literals(Markers::new(&literals[..count])),
        exclude,
    })
}

// A captured predicate omits relative slot 1. Even in a right-hand
// branch the query must precede the whole map body, including MapItem.
fn captured(plan: &Plan, base: usize, item: usize) -> Option<(usize, bool)> {
    let slot = plan.steps[base + 2].src;
    if slot >= item || !matches!(plan.slots[slot], Kind::String) {
        return None;
    }
    Some((slot, comparison(&plan.steps, base, item, slot)?))
}

fn predicate(steps: &[Step], base: usize, item: usize) -> Option<(&str, bool)> {
    let ScalarOp::Constant(Scalar::String(literal), _) = &steps[base].op else {
        return None;
    };
    Some((literal, comparison(steps, base, item, base + 1)?))
}

// Relative slots 2..34 are common to both forms. Check the complete
// expansion, including both matches: a guard, changed projection or extra
// checked operation must fall back to the source interpreter.
// Return whether the comparison excludes matches.
fn comparison(steps: &[Step], base: usize, item: usize, query: usize) -> Option<bool> {
    let at = |n: usize| &steps[base + n - 1];
    let op = |n| &at(n).op;
    let src = |n| at(n).src;
    let cast = |n, from| src(n) == from && matches!(op(n), ScalarOp::Ascribe(_, None));
    if !cast(2, item)
        || !cast(3, query)
        || ![
            (6, 5),
            (9, 6),
            (10, 7),
            (11, 8),
            (13, 12),
            (15, 14),
            (16, 15),
            (17, 16),
            (18, 4),
            (19, 17),
            (22, 21),
            (24, 23),
            (32, 31),
        ]
        .iter()
        .all(|&(n, s)| cast(n, base + s))
    {
        return None;
    }
    let record = |n, fields: &[(&str, usize)]| {
        matches!(op(n),ScalarOp::Product(Layout::Record(layout),_)
        if layout.len()==fields.len() && layout.iter().zip(fields).all(|((name,id),(key,s))|
            name==key && matches!(id,Layout::Leaf(i) if *i==base+s)))
    };
    if !matches!(op(4), ScalarOp::Text(TextOp::Encode, _))
        || src(4) != base + 3
        || !matches!(op(5), ScalarOp::Text(TextOp::Encode, _))
        || src(5) != base + 2
        || !matches!(op(7), ScalarOp::Constant(Scalar::Int(n), _) if n.word_or_error() == Ok(0))
        || !matches!(op(8), ScalarOp::Text(TextOp::Length, _))
        || src(8) != base + 6
        || !record(12, &[("source", 9), ("at", 10), ("end", 11)])
    {
        return None;
    }
    let ScalarOp::Construct(view, args) = op(14) else {
        return None;
    };
    let ScalarOp::Match(unpack) = op(21) else {
        return None;
    };
    let [arm] = unpack.arms.as_slice() else {
        return None;
    };
    let blocks = |blocks: &[Block], expected: &[(usize, usize, usize)]| {
        blocks.len() == expected.len()
            && blocks
                .iter()
                .zip(expected)
                .all(|(b, &(lo, hi, r))| b.steps == (base + lo..base + hi) && b.result == base + r)
    };
    if args.as_slice() != [base + 13]
        || src(20) != base + 19
        || src(21) != base + 19
        || !matches!(op(20),ScalarOp::MatchProject(Projection::Payload(c,0)) if c.case==view.case && c.nominal==view.nominal)
        || arm.guarded
        || !matches!(&arm.pattern,Pattern::Case(c,p) if c.case==view.case && c.nominal==view.nominal && matches!(p.as_slice(),[Pattern::Any]))
        || !blocks(&unpack.blocks, &[(19, 20, 19), (20, 20, 20)])
        || !matches!(op(23),ScalarOp::Text(TextOp::ByteStorage(ByteOp::Find),[Some(arg),None]) if *arg==base+18)
        || src(23) != base + 22
    {
        return None;
    }
    // For a successful byteFind, offset + needle length <= line byte
    // length, which fits Int on supported Rust targets.
    let ScalarOp::Match(span) = op(31) else {
        return None;
    };
    let [none, some] = span.arms.as_slice() else {
        return None;
    };
    if none.guarded
        || some.guarded
        || !matches!(&none.pattern,Pattern::Sum(SumCase::None,p) if p.is_empty())
        || !matches!(&some.pattern,Pattern::Sum(SumCase::Some,p) if matches!(p.as_slice(),[Pattern::Any]))
        || !blocks(
            &span.blocks,
            &[(24, 24, 24), (24, 25, 25), (25, 26, 24), (26, 30, 30)],
        )
        || src(31) != base + 24
        || !matches!(op(25), ScalarOp::Sum(Sum::None))
        || !matches!(
            op(26),
            ScalarOp::MatchProject(Projection::SumPayload(SumCase::Some))
        )
        || src(26) != base + 24
        || !matches!(op(27), ScalarOp::Text(TextOp::Length, _))
        || src(27) != base + 4
        || !matches!(op(28),ScalarOp::Binary(Binary::Add,r) if *r==base+27)
        || src(28) != base + 26
        || !record(29, &[("start", 26), ("end", 28)])
        || !matches!(op(30), ScalarOp::Sum(Sum::Some))
        || src(30) != base + 29
        || !matches!(op(33), ScalarOp::Sum(Sum::None))
        || src(34) != base + 32
    {
        return None;
    }
    match op(34) {
        ScalarOp::Binary(Binary::Equal, r) if *r == base + 33 => Some(true),
        ScalarOp::Binary(Binary::Unequal, r) if *r == base + 33 => Some(false),
        _ => None,
    }
}

// A fused filter or count forwards its result to the consumer's slot.
// A standalone map returns the Boolean sequence at the current step.
fn scan(
    plan: &Plan,
    i: usize,
    run: &Evaluation<'_, '_, '_>,
    mut keep: impl FnMut(&[u8]) -> bool,
) -> Result<(Option<usize>, Scalar), Exit> {
    let values = &run.values;
    let step = &plan.steps[i];
    let select = plan.data.filters.get(&i).copied();
    let count_only = select.is_some_and(|s| plan.data.marker_counts.contains(&(s + 1)));
    let mut count = 0i64;
    let mut output = Vec::new();
    if let Some(&(text, sep)) = plan.data.borrowed_records.get(&i) {
        let (Scalar::String(log), Scalar::String(separator)) = (&values[text], &values[sep]) else {
            unreachable!("checked literal split")
        };
        let mut visit = |line: &str| -> Result<(), Exit> {
            run.tasks.check_cancelled()?;
            let hit = keep(line.as_bytes());
            if count_only {
                count += i64::from(hit);
            } else if hit {
                output.push(Scalar::String(line.into()));
            }
            Ok(())
        };
        if let [byte] = separator.as_bytes() {
            let mut start = 0;
            for end in memchr::memchr_iter(*byte, log.as_bytes()) {
                visit(&log[start..end])?;
                start = end + 1;
            }
            visit(&log[start..])?;
        } else if (2..=4).contains(&separator.len()) {
            short_records(log, separator, visit)?;
        } else {
            log.split(separator.as_ref()).try_for_each(visit)?;
        }
    } else {
        let rows = sums::linear_items(&values[step.src]);
        if select.is_none() {
            output.reserve_exact(rows.len());
        }
        for row in rows.iter() {
            run.tasks.check_cancelled()?;
            let Scalar::String(line) = row else {
                unreachable!("checked text map")
            };
            let hit = keep(line.as_bytes());
            if count_only {
                // Bounded by the length of the input slice.
                count += i64::from(hit);
            } else if select.is_none() {
                output.push(Scalar::Bool(hit));
            } else if hit {
                output.push(row.clone());
            }
        }
    }

    if count_only {
        Ok((select.map(|s| s + 2), Scalar::int(count)))
    } else {
        Ok((select.map(|s| s + 1), Scalar::Seq(output.into())))
    }
}

// Only complete UTF-8 matches become slice boundaries. Probe the less
// common endpoint in a bounded sample, then check at most four bytes per
// candidate. Longer separators retain str::split's linear search.
fn short_records(
    log: &str,
    separator: &str,
    mut visit: impl FnMut(&str) -> Result<(), Exit>,
) -> Result<(), Exit> {
    let bytes = log.as_bytes();
    let needle = separator.as_bytes();
    let last = needle.len() - 1;
    let sample = &bytes[..bytes.len().min(128)];
    let frequency = |i: usize| memchr::memchr_iter(needle[i], sample).count();
    let offset = if frequency(last) < frequency(0) {
        last
    } else {
        0
    };
    let mut start = 0;
    for pos in memchr::memchr_iter(needle[offset], bytes) {
        let Some(end) = pos.checked_sub(offset) else {
            continue;
        };
        if end >= start && bytes[end..].starts_with(needle) {
            visit(&log[start..end])?;
            start = end + needle.len();
        }
    }
    visit(&log[start..])
}
