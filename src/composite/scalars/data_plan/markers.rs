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
    Captured {
        slot: usize,
        forbidden: Option<Box<Finder<'static>>>,
    },
}

impl Search {
    pub(in crate::composite::scalars) fn explanation(&self) -> &'static str {
        match &self.source {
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
            Source::OrderedPair(pair) => scan(plan, map, run, |line| {
                let first = pair[0].find(line).is_some() != self.exclude;
                first && (pair[1].find(line).is_some() == self.exclude)
            }),
            Source::Literals(markers) => scan(plan, map, run, |line| {
                markers.contains(line) != self.exclude
            }),
            Source::Captured { slot, forbidden } => {
                let Scalar::String(query) = &run.values[*slot] else {
                    unreachable!("checked search query")
                };
                // Borrow from this invocation only. A surrounding map can
                // supply a different query each time this body executes.
                // Wait for a row long enough to match before paying the
                // preprocessing cost of a potentially very long query.
                let mut finder = None;
                let mut found = |line: &[u8]| {
                    line.len() >= query.len()
                        && finder
                            .get_or_insert_with(|| Finder::new(query.as_bytes()))
                            .find(line)
                            .is_some()
                };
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

pub(super) fn recognize(plan: &Plan, item: usize, body: &Block) -> Option<Search> {
    let mut base = body.steps.start;
    // Each literal predicate has 34 steps plus a MapItem or lazy connective.
    // A captured query omits the literal step.
    if !matches!(body.steps.len(), 34 | 35 | 69 | 70 | 105)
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
    if body.steps.len() == 69 {
        // The captured comparison has 33 steps, the literal has 34.
        // Check the lazy block boundary before interpreting either side.
        let join = &plan.steps[base + 68];
        let ScalarOp::Logical { rhs, and: true } = &join.op else {
            return None;
        };
        if join.src != rhs.steps.start || rhs.steps.end != base + 68 || rhs.result != base + 68 {
            return None;
        }
        let (literal_base, query_base, exclude) = match join.src.checked_sub(base)? {
            34 => (base + 34, base, false),
            35 => (base + 1, base + 34, true),
            _ => return None,
        };
        let (slot, false) = captured(plan, query_base, item)? else {
            return None;
        };
        let (literal, true) = predicate(&plan.steps, literal_base, item)? else {
            return None;
        };
        return Some(Search {
            source: Source::Captured {
                slot,
                forbidden: Some(Box::new(Finder::new(literal).into_owned())),
            },
            exclude,
        });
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
        // A mixed conjunction must consume the entire body. Never skip a
        // later branch, even when the first two comparisons are eligible.
        if body.steps.len() == 70 && *and && next_exclude != exclude {
            let pair = [first, literal].map(|s| Finder::new(s).into_owned());
            return Some(Search {
                source: Source::OrderedPair(Box::new(pair)),
                exclude,
            });
        }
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
        || !matches!(op(7), ScalarOp::Constant(Scalar::Int(0), _))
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
        for line in log.split(separator.as_ref()) {
            run.tasks.check_cancelled()?;
            let hit = keep(line.as_bytes());
            if count_only {
                count += i64::from(hit);
            } else if hit {
                output.push(Scalar::String(line.into()));
            }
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
        Ok((select.map(|s| s + 2), Scalar::Int(count)))
    } else {
        Ok((select.map(|s| s + 1), Scalar::Seq(output.into())))
    }
}
