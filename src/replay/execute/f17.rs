use super::{Channel, Fault, Observation, Policy, Request};
use crate::{
    ExecutionFailure, FailureClass,
    modules::{IoError, OrderedPlan},
    simulation::{Operation, Outcome, Stop, World},
};
use serde::Deserialize;
use serde_json::{Value, json};

mod preamble;

pub(super) const CHECK: &str = "harness.check_preservation";
pub(super) const OBLIGATION: &str = "preserve_previous_after_disk_full";
pub(super) const OPEN: &str = "fs.open_truncate";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Fixture {
    pub path: String,
    replacement: String,
    pub faults: Vec<Fault>,
    #[serde(default = "diagnostic_read")]
    diagnostic_read: bool,
    #[serde(default)]
    preamble: Vec<preamble::Step>,
}

fn diagnostic_read() -> bool {
    true
}

impl Fixture {
    pub(super) fn has_required_inputs(&self, previous: &str) -> bool {
        !previous.is_empty() && !self.replacement.is_empty() && previous != self.replacement
    }

    pub(super) fn expected_events(&self) -> usize {
        6 + usize::from(self.diagnostic_read)
            + self
                .preamble
                .iter()
                .map(preamble::Step::event_count)
                .sum::<usize>()
    }
}

fn boundary<T>(
    channel: &mut dyn Channel,
    world: &mut World,
    site: &str,
    arguments: Value,
    apply: impl FnOnce(&mut World) -> Outcome<(T, Value)>,
) -> Outcome<T> {
    let request = Request {
        site: site.into(),
        task: world.task().0,
        tick: world.now(),
        attempt: 1,
        arguments,
    };
    let active = channel.active();
    if active {
        channel.before(&request)?;
    }
    let result = apply(world);
    if active {
        let outcome = match &result {
            Ok((_, outcome)) => outcome.clone(),
            Err(Stop::Failed(error)) => json!({"failed": error}),
            Err(Stop::Inconclusive(limit)) => json!({"inconclusive": format!("{limit:?}")}),
            Err(Stop::Crashed(injection)) => json!({"crashed": injection}),
        };
        channel.after(Observation {
            request,
            outcome,
            state: world.replay_state(),
        })?;
    }
    result.map(|(value, _)| value)
}

fn error(operation: &str, message: &str) -> Stop {
    ExecutionFailure::new(FailureClass::Precondition, operation, message).into()
}

fn run_read(
    world: &mut World,
    plan: &OrderedPlan<'_>,
    policy: &Policy,
    raw: &str,
    path: &str,
    channel: &mut dyn Channel,
) -> Outcome<()> {
    let start = world.transitions().len();
    world.run_with_channel(plan, raw, false, policy.grants(), Some(channel))?;
    if !matches!(&world.transitions()[start..], [transition]
        if matches!(&transition.operation, Operation::ReadText(key) if key == path))
    {
        return Err(error(
            "F17",
            "expected one modeled read of the configuration",
        ));
    }
    Ok(())
}

pub(super) fn run(
    fixture: &Fixture,
    mut world: World,
    plan: &OrderedPlan<'_>,
    policy: &Policy,
    raw: &str,
    channel: &mut dyn Channel,
) -> Outcome<bool> {
    let path = &fixture.path;
    let previous = world
        .file_bytes(path)
        .expect("validated initial file")
        .to_vec();
    for step in &fixture.preamble {
        step.run(&mut world, channel)?;
    }
    if fixture.diagnostic_read {
        run_read(&mut world, plan, policy, raw, path, channel)?;
    }

    let writer = boundary(channel, &mut world, OPEN, json!([path]), |world| {
        let handle = world
            .open_truncate(path, policy.grants())?
            .map_err(|_| error(OPEN, "configuration writer did not open"))?;
        let id = handle.replay_id();
        Ok((handle, json!({"handle": id})))
    })?;
    let result = boundary(
        channel,
        &mut world,
        "fs.write_handle",
        json!([writer.replay_id(), &fixture.replacement]),
        |world| {
            let result = world.write_handle(&writer, fixture.replacement.as_bytes())?;
            let outcome = match result {
                Ok(()) => json!({"written": fixture.replacement.len()}),
                Err(error) => json!({"error": error.code(), "written": 0}),
            };
            Ok((result, outcome))
        },
    )?;
    boundary(
        channel,
        &mut world,
        "entry.return",
        json!(["updateConfig"]),
        |world| {
            world.acknowledge("updateConfig", result)?;
            Ok((
                (),
                match result {
                    Ok(()) => json!({"ok": null}),
                    Err(error) => json!({"error": error.code()}),
                },
            ))
        },
    )?;
    boundary(
        channel,
        &mut world,
        "process.restart",
        Value::Null,
        |world| {
            let task = world.restart()?;
            Ok(((), json!({"task": task.0})))
        },
    )?;
    run_read(&mut world, plan, policy, raw, path, channel)?;

    boundary(channel, &mut world, CHECK, json!([OBLIGATION]), |world| {
        let triggered = world.acknowledgments().iter().any(|ack| {
            ack.label == "updateConfig" && ack.task.0 == 0 && ack.result == Err(IoError::DiskFull)
        });
        let result = world.expect(OBLIGATION, |world| {
            if !triggered || world.file_bytes(path) == Some(previous.as_slice()) {
                Ok(())
            } else {
                Err("previous configuration missing after restart".into())
            }
        });
        match result {
            Ok(()) if !triggered => Ok((false, json!({"triggered": false}))),
            Ok(()) => Ok((false, json!({"preserved": true}))),
            Err(Stop::Failed(ref failure)) if failure.class == FailureClass::Postcondition => {
                Ok((true, json!({"preserved": false, "failure": OBLIGATION})))
            }
            Err(stop) => Err(stop),
        }
    })
}
