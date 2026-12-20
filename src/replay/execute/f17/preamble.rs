use super::{Channel, Outcome, World, boundary, error};
use crate::simulation::ChoiceStream;
use serde::Deserialize;
use serde_json::{Value, json};
use std::num::NonZeroU32;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Step {
    Timer {
        source: u64,
        delay: i64,
    },
    Choice {
        index: u64,
        alternatives: NonZeroU32,
    },
}

impl Step {
    pub(super) fn event_count(&self) -> usize {
        match self {
            Self::Timer { .. } => 2,
            Self::Choice { .. } => 1,
        }
    }

    /// Each timer and its dependent delivery form one reducible unit. The
    /// choice uses the scheduler stream, independent of application draws.
    pub(super) fn run(&self, world: &mut World, channel: &mut dyn Channel) -> Outcome<()> {
        match *self {
            Self::Timer { source, delay } => {
                let timer = boundary(
                    channel,
                    world,
                    "harness.schedule_timer",
                    json!([source, delay]),
                    |world| {
                        let timer = world.schedule_timer(source, delay)?;
                        Ok((timer, json!({"tick": timer.tick, "ordinal": timer.ordinal})))
                    },
                )?;
                boundary(
                    channel,
                    world,
                    "harness.deliver_timer",
                    Value::Null,
                    |world| {
                        if world.advance_to_next_timer()? != [timer] {
                            return Err(error(
                                "harness.deliver_timer",
                                "expected the scheduled timer",
                            ));
                        }
                        Ok((
                            (),
                            json!({"tick": timer.tick, "source": source, "ordinal": timer.ordinal}),
                        ))
                    },
                )
            }
            Self::Choice {
                index,
                alternatives,
            } => boundary(
                channel,
                world,
                "harness.scheduler_choice",
                json!([index, alternatives]),
                |world| {
                    let selected = world.choose(ChoiceStream::Scheduler, index, alternatives)?;
                    Ok(((), json!({"selected": selected})))
                },
            ),
        }
    }
}
