use super::{Kind, Plan, ScalarOp, tasks::step_reads};
use crate::{
    SourceSpan,
    durable::{Codec, Continuation, Ineligible, Lowering, Refusal},
    modules::{HostOp, TimeOp},
};
use std::collections::{BTreeMap, BTreeSet};

type Failure = Box<Ineligible>;

impl Plan {
    pub(crate) fn check_durable(
        &self,
        workflow: &str,
        version: u32,
        span: impl Fn(&SourceSpan) -> SourceSpan,
    ) -> Result<crate::durable::Plan, Failure> {
        let diagnostic = |reason, message, acquire, park, next| {
            let at = |site: Option<&SourceSpan>| site.map(&span);
            Box::new(Ineligible {
                reason,
                message,
                acquisition: at(acquire),
                suspension: at(park),
                next_use: at(next),
            })
        };
        if workflow.is_empty() || workflow.trim() != workflow || version == 0 {
            return Err(diagnostic(
                Refusal::InvalidIdentity,
                "a nonempty workflow identity and positive schema version are required".into(),
                self.signature.as_ref(),
                None,
                None,
            ));
        }

        let parks: Vec<_> = self
            .steps
            .iter()
            .enumerate()
            .filter_map(|(i, step)| {
                matches!(
                    step.op,
                    ScalarOp::Host(HostOp::Time(TimeOp::Sleep | TimeOp::SleepUntil), _)
                )
                .then_some(i)
            })
            .collect();
        let root: BTreeSet<_> = self.block_steps(0..self.steps.len()).collect();
        let site = |index: usize| self.steps[index].origin.as_ref();
        let use_site = |index| {
            if index == self.steps.len() {
                self.durable_output.as_ref()
            } else {
                site(index)
            }
        };
        let use_of = |slot, start| {
            (start..self.steps.len())
                .find(|&i| step_reads(&self.steps[i]).any(|read| read == slot))
                .and_then(site)
                .or_else(|| {
                    self.outputs
                        .iter()
                        .any(|(_, output)| *output == slot)
                        .then_some(self.durable_output.as_ref())
                        .flatten()
                })
        };
        let nearest_park = |index| {
            let next = parks.partition_point(|&park| park < index);
            parks
                .get(next)
                .or_else(|| parks.last())
                .and_then(|&park| site(park))
        };

        // Work backwards once over the same reads as the in-memory frame
        // lowering. Results are written on completion, so a park's own
        // result is absent; the timer request is a separate command operand.
        let mut live = BTreeMap::new();
        for (_, slot) in &self.outputs {
            live.insert(*slot, self.steps.len());
        }
        let mut layouts = BTreeMap::new();
        let mut layout_refusal = None;
        for (i, step) in self.steps.iter().enumerate().rev() {
            live.remove(&(i + 1));
            if let ScalarOp::Host(HostOp::Time(time @ (TimeOp::Sleep | TimeOp::SleepUntil)), _) =
                step.op
            {
                if !root.contains(&i)
                    && let Some((open, loan, body)) = self
                        .steps
                        .iter()
                        .enumerate()
                        .skip(i + 1)
                        .find_map(|(open, step)| match &step.op {
                            ScalarOp::WithFile { scope, body } if body.steps.contains(&i) => {
                                Some((open, *scope, body))
                            }
                            _ => None,
                        })
                {
                    let next = (i + 1..body.steps.end).find(|&j| {
                        matches!(self.steps[j].op, ScalarOp::ReadUpTo { scope } if scope == loan)
                    }).and_then(site).or_else(|| site(open)); // implicit release
                    return Err(diagnostic(
                        Refusal::LiveBorrow,
                        "borrowed file remains open across the suspension".into(),
                        site(open),
                        site(i),
                        next,
                    ));
                }

                let slot_refusal = |slot, reason: Refusal, next_use| {
                    let acquire = self.durable_acquisition(slot, reason);
                    diagnostic(
                        reason,
                        reason.describe().into(),
                        acquire
                            .checked_sub(1)
                            .and_then(site)
                            .or(self.signature.as_ref()),
                        site(i),
                        next_use,
                    )
                };
                // Diagnose resources before rejecting unsupported placement
                // or ordinary effects elsewhere in the entry.
                for (&slot, &next) in &live {
                    if let Some(reason) = resource(&self.slots[slot]) {
                        return Err(slot_refusal(slot, reason, use_site(next)));
                    }
                }
                if matches!(time, TimeOp::SleepUntil) {
                    return Err(slot_refusal(step.src, Refusal::VolatileIdentity, site(i)));
                }

                let layout = || {
                    if !root.contains(&i) {
                        return Err(diagnostic(
                            Refusal::NestedSuspension,
                            "durable timers must occur in the entry's direct statement sequence"
                                .into(),
                            None,
                            site(i),
                            None,
                        ));
                    }
                    let name = self.durable_names.get(&(i + 1)).ok_or_else(|| {
                        diagnostic(
                        Refusal::UnnamedSuspension,
                        "bind the timer result to a name to give it a logical suspension identity"
                            .into(),
                        None,
                        site(i),
                        None,
                    )
                    })?;
                    let mut live_slots = BTreeMap::new();
                    let mut fields = BTreeMap::new();
                    for (&slot, &next) in &live {
                        let ty = codec(&self.slots[slot], 0)
                            .map_err(|reason| slot_refusal(slot, reason, use_site(next)))?;
                        let field = match slot.checked_sub(1).map(|index| &self.steps[index].op) {
                            // Entry parameter positions are part of the calling interface,
                            // independent of scalar instruction or operand offsets.
                            None => "arg:0".into(),
                            Some(ScalarOp::Argument(index)) => format!("arg:{index}"),
                            _ => self
                                .durable_names
                                .get(&slot)
                                .map(|name| format!("local:{name}"))
                                .ok_or_else(|| {
                                    diagnostic(
                                    Refusal::UnnamedSlot,
                                    "bind the live value to an entry-local name before the timer"
                                        .into(),
                                    site(slot - 1),
                                    site(i),
                                    use_site(next),
                                )
                                })?,
                        };
                        if live_slots.insert(field.clone(), slot).is_some() {
                            return Err(diagnostic(
                                Refusal::UnnamedSlot,
                                format!("ambiguous live field '{field}'"),
                                site(slot - 1),
                                site(i),
                                use_site(next),
                            ));
                        }
                        fields.insert(field, ty);
                    }
                    Ok((name, fields, live_slots))
                };
                match layout() {
                    Err(error) => layout_refusal = Some(error),
                    Ok((name, fields, live_slots)) => {
                        if layouts
                            .insert(
                                name.clone(),
                                (
                                    Continuation::relative_timer(fields),
                                    Lowering {
                                        statement: i,
                                        request_slot: step.src,
                                        completion_slot: i + 1,
                                        live_slots,
                                    },
                                ),
                            )
                            .is_some()
                        {
                            layout_refusal = Some(diagnostic(
                                Refusal::AmbiguousSuspension,
                                format!("duplicate logical suspension '{name}'"),
                                None,
                                site(i),
                                None,
                            ));
                        }
                    }
                }
            }
            for slot in
                step_reads(step).filter(|&slot| slot <= i && (slot != 0 || !self.inputs.is_empty()))
            {
                live.insert(slot, i);
            }
        }

        // Without a persistence policy, even a dead secret cannot be
        // admitted: reaching a checkpoint can disclose control dependencies.
        if self.has_secret_data {
            let slot = self
                .slots
                .iter()
                .position(Kind::is_secret)
                .or_else(|| self.inputs.iter().position(Kind::is_secret).map(|_| 0))
                .unwrap_or(0);
            let acquire = slot.checked_sub(1);
            return Err(diagnostic(
                Refusal::SecretWithoutPolicy,
                Refusal::SecretWithoutPolicy.describe().into(),
                acquire.and_then(site).or(self.signature.as_ref()),
                nearest_park(acquire.unwrap_or(0)),
                use_of(slot, slot),
            ));
        }

        for (i, step) in self.steps.iter().enumerate() {
            if matches!(step.op, ScalarOp::Host(HostOp::Time(TimeOp::Sleep), _)) {
                continue;
            }
            let effect = Self::required_capabilities(step)
                .next()
                .map(|cap| cap.name())
                .or(step.op.effect())
                .or(matches!(step.op, ScalarOp::Stream(_)).then_some("stream"));
            if let Some(effect) = effect {
                return Err(diagnostic(
                    Refusal::UnclassifiedEffect,
                    format!("{} has unclassified effect '{effect}'", step.op.name()),
                    site(i),
                    nearest_park(i).or_else(|| site(i)),
                    use_of(i + 1, i + 1),
                ));
            }
        }
        if let Some(error) = layout_refusal {
            return Err(error);
        }
        if layouts.is_empty() {
            return Err(diagnostic(
                Refusal::MissingSuspension,
                "entry has no durable suspension".into(),
                None,
                None,
                None,
            ));
        }
        if self.extent_signature.is_some() {
            return Err(diagnostic(
                Refusal::DynamicExtents,
                "durable continuations do not yet preserve the entry's runtime extent witnesses"
                    .into(),
                self.signature.as_ref(),
                parks.first().and_then(|&i| site(i)),
                self.durable_output.as_ref(),
            ));
        }
        crate::durable::Plan::new(workflow, version, layouts).map_err(|message| {
            diagnostic(
                Refusal::SchemaTooLarge,
                message.into(),
                self.signature.as_ref(),
                None,
                None,
            )
        })
    }

    fn durable_acquisition(&self, slot: usize, reason: Refusal) -> usize {
        // E.g. the live Socket slot may be produced by `?`; point to the
        // connect which produced Result Socket, rather than the unwrap.
        let mut acquire = slot;
        let mut pending = vec![slot];
        let mut visited = BTreeSet::new();
        while let Some(current) = pending.pop() {
            if current != 0 && visited.insert(current) {
                for source in step_reads(&self.steps[current - 1])
                    .filter(|&id| id < current && resource(&self.slots[id]) == Some(reason))
                {
                    acquire = acquire.min(source);
                    pending.push(source);
                }
            }
        }
        acquire
    }
}

impl Refusal {
    fn describe(self) -> &'static str {
        match self {
            Self::LiveSocket => "live socket cannot cross a durable suspension",
            Self::LiveBorrow => "live file resource cannot cross a durable suspension",
            Self::VolatileIdentity => {
                "live process-local identity cannot cross a durable suspension"
            }
            Self::SecretWithoutPolicy => {
                "classified data requires a persistence policy; none is supported"
            }
            _ => "live value has no durable codec",
        }
    }
}

fn resource(kind: &Kind) -> Option<Refusal> {
    use Kind::*;
    if kind.is_secret() {
        return Some(Refusal::SecretWithoutPolicy);
    }
    match kind {
        NetHandle => Some(Refusal::LiveSocket),
        OwnedFile => Some(Refusal::LiveBorrow),
        Instant | Branded(..) | Task(_) | Sender(_) | Receiver(_) | Stream(..) => {
            Some(Refusal::VolatileIdentity)
        }
        Seq(item) | Dense(item, _) | Set(item) | Option(item) => resource(item),
        Map(a, b) | Result(a, b) | Transition(a, b) => resource(a).or_else(|| resource(b)),
        Tuple(items) | Applied(_, items) => items.iter().find_map(resource),
        Record(fields) => fields.iter().find_map(|(_, field)| resource(field)),
        _ => None,
    }
}

pub(super) fn codec(kind: &Kind, depth: usize) -> Result<Codec, Refusal> {
    if depth >= 24 {
        return Err(Refusal::MissingCodec);
    }
    let sub = |kind: &Kind| codec(kind, depth + 1);
    let boxed = |kind: &Kind| sub(kind).map(Box::new);
    Ok(match kind {
        Kind::Unit => Codec::Unit,
        Kind::Bool => Codec::Bool,
        Kind::Int(bounds) => Codec::Int { bounds: *bounds },
        Kind::I64 => Codec::I64,
        // As frames had it when a byte was an Int with these bounds.
        Kind::U8 => Codec::Int {
            bounds: kind.interval(),
        },
        Kind::Real => Codec::Real,
        Kind::Rune => Codec::Rune,
        Kind::String => Codec::String,
        Kind::Bytes => Codec::Bytes,
        Kind::Duration => Codec::Duration,
        Kind::Timestamp => Codec::Timestamp,
        Kind::Seq(item) => Codec::Seq { item: boxed(item)? },
        Kind::Option(some) => Codec::Option { some: boxed(some)? },
        Kind::Result(ok, err) => Codec::Result {
            ok: boxed(ok)?,
            err: boxed(err)?,
        },
        Kind::Tuple(items) => Codec::Tuple {
            fields: items.iter().map(sub).collect::<Result<_, _>>()?,
        },
        Kind::Record(fields) => Codec::Record {
            fields: fields
                .iter()
                .map(|(name, kind)| Ok((name.clone(), sub(kind)?)))
                .collect::<Result<_, _>>()?,
        },
        Kind::Bottom => Codec::Never,
        _ => return Err(resource(kind).unwrap_or(Refusal::MissingCodec)),
    })
}
