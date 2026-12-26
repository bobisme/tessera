//! Emit Rust futures only for entries that use the structured host runtime.
use super::super::native::CpuArtifact;
use super::{
    Block, HostOp, Kind, Plan, ScalarOp, ScalarRust, Step, TaskGroup, TaskOp, TaskPair,
    rust_check_from,
};
use crate::modules::{ChannelOp, NetworkOp, TimeOp};
use std::fmt::Write;

pub(super) fn supports(op: &ScalarOp) -> bool {
    matches!(
        op,
        ScalarOp::Task(..)
            | ScalarOp::TaskGroup(_)
            | ScalarOp::TaskPair(_)
            | ScalarOp::Channel(
                ChannelOp::Channel
                    | ChannelOp::Send
                    | ChannelOp::Receive
                    | ChannelOp::CloseSend
                    | ChannelOp::CloseReceive
                    | ChannelOp::JoinUntil
                    | ChannelOp::ReceiveUntil
                    | ChannelOp::DrainUntil,
                _
            )
            | ScalarOp::Host(HostOp::Time(_) | HostOp::Network(_), _)
    )
}

impl Plan {
    pub(super) fn native_tasks(&self) -> bool {
        self.steps.iter().any(|step| supports(&step.op))
    }

    /// Whether the program does something before it stops: it has a bracket or
    /// a serve loop.
    pub(crate) fn handles_stop(&self) -> bool {
        let pair = |step: &Step| matches!(step.op, ScalarOp::TaskPair(_));
        self.steps.iter().any(pair)
    }

    /// Whether a task that runs these steps can have something to release.
    pub(super) fn brackets_in(&self, steps: std::ops::Range<usize>) -> bool {
        self.steps[steps]
            .iter()
            .any(|step| matches!(&step.op, ScalarOp::TaskPair(pair) if !pair.op.serves()))
    }

    pub(super) fn native_network(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Host(HostOp::Network(_), _)))
    }

    pub(super) fn rust_task_step(
        &self,
        i: usize,
        code: &mut String,
        functions: &mut String,
        sites: &ScalarRust<'_, '_>,
        site: &str,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        match &step.op {
            ScalarOp::Task(TaskOp::Scope, Some(body)) => {
                write!(code, "host.scope({site}, async {{").unwrap();
                self.rust_task_body(i, body, code, functions, sites);
                code.push_str("})?");
            }
            ScalarOp::Task(TaskOp::Spawn, Some(body)) => {
                let captures = self.task_captures(body);
                let receivers = captures
                    .iter()
                    .filter(|&&slot| matches!(self.slots[slot], super::Kind::Receiver(_)))
                    .map(|id| format!("&v{id}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(code, "{{ let child = host.clone(); let receives = [{receivers}]; let rights = &v{src};").unwrap();
                for id in captures {
                    writeln!(code, "let v{id} = v{id}.clone();").unwrap();
                }
                writeln!(
                    code,
                    "host.spawn(rights, &receives, {}, {site}, async move {{ let host = child;",
                    self.continuations.unread(i)
                )
                .unwrap();
                self.rust_task_body(i, body, code, functions, sites);
                code.push_str("})? }");
            }
            ScalarOp::Task(TaskOp::Join, _) => write!(code, "host.join(&v{src}, {site})?").unwrap(),
            ScalarOp::Task(TaskOp::Cancel, _) => {
                write!(code, "host.cancel(&v{src}, {site})?").unwrap()
            }
            ScalarOp::Task(TaskOp::Yield, _) => {
                write!(code, "host.yield_now({site}).await?").unwrap()
            }
            ScalarOp::Task(TaskOp::RequestStop, _) => code.push_str("host.request_stop()"),
            ScalarOp::TaskGroup(group) => self.rust_group(i, group, code, functions, sites, site),
            ScalarOp::TaskPair(TaskPair {
                op: TaskOp::Serve,
                blocks: [next, work],
                input,
            }) => {
                code.push_str("{ let serving = host.serve();\n");
                code.push_str("while let Some(item) = host.intake(async {\n");
                self.rust_task_body(i, next, code, functions, sites);
                writeln!(
                    code,
                    "}}).await? {{\nlet v{input} = item;\nhost.work(async {{"
                )
                .unwrap();
                self.rust_task_body(i, work, code, functions, sites);
                code.push_str("}).await?;\n}\ndrop(serving);\nhost.stop_reason() }");
            }
            ScalarOp::TaskPair(bracket) => {
                let [body, release] = &bracket.blocks;
                writeln!(
                    code,
                    "{{ let ended = std::cell::Cell::new(Scalar::Unit);\nhost.bracket({site}, &ended, async {{"
                )
                .unwrap();
                self.rust_task_body(i, body, code, functions, sites);
                writeln!(
                    code,
                    "}}, async {{\nlet v{} = ended.replace(Scalar::Unit);",
                    bracket.input
                )
                .unwrap();
                self.rust_task_body(i, release, code, functions, sites);
                code.push_str("}).await? }");
            }
            ScalarOp::Channel(op, second) => {
                let expr = match op {
                    ChannelOp::Channel => format!("host.channel(&v{src}, {site})?"),
                    ChannelOp::Send => {
                        let message = second.unwrap();
                        let Kind::Sender(item) = &self.slots[src] else {
                            unreachable!("typed channel endpoint")
                        };
                        let failure = format!("{site}.fail(FailureClass::Precondition, e)");
                        let actual = &self.slots[message];
                        let value = format!("&v{message}");
                        let check = rust_check_from(actual, &value, item, &failure);
                        let send = format!(
                            "host.exchange(&v{src}, Some(v{message}.clone()), {site}).await?"
                        );
                        if check.is_empty() {
                            send
                        } else {
                            format!("{{{check} {send}}}")
                        }
                    }
                    ChannelOp::Receive => format!("host.exchange(&v{src}, None, {site}).await?"),
                    ChannelOp::CloseSend | ChannelOp::CloseReceive => format!(
                        "host.close_channel(&v{src}, {}, {site})?",
                        matches!(op, ChannelOp::CloseSend)
                    ),
                    ChannelOp::JoinUntil | ChannelOp::ReceiveUntil | ChannelOp::DrainUntil => {
                        format!(
                            "host.deadline(&v{src}, &v{}, {}, {site})?",
                            second.unwrap(),
                            matches!(op, ChannelOp::DrainUntil)
                        )
                    }
                    _ => unreachable!("validated native channel operation"),
                };
                code.push_str(&expr);
            }
            ScalarOp::Host(HostOp::Time(op), args) => emit_time(code, *op, src, *args, site),
            ScalarOp::Host(HostOp::Network(op), args) => emit_network(code, *op, src, *args, site),
            _ => unreachable!("validated structured native operation"),
        }
    }

    fn rust_group(
        &self,
        i: usize,
        group: &TaskGroup,
        code: &mut String,
        functions: &mut String,
        sites: &ScalarRust<'_, '_>,
        site: &str,
    ) {
        let optional =
            |slot: Option<usize>| slot.map_or("None".into(), |slot| format!("Some(&v{slot})"));
        let limit = optional(group.limit);
        let deadline = optional(group.deadline);
        let src = self.steps[i].src;
        let rights = group.rights;
        code.push_str("{\n");
        if group.item.is_some() {
            writeln!(code, "let items = value_ops::linear_items(&v{src});").unwrap();
        }
        let count = if group.item.is_some() {
            "items.len()"
        } else {
            "2"
        };
        let brackets = group
            .bodies
            .iter()
            .any(|body| self.brackets_in(body.steps.clone()));
        writeln!(code, "host.group({count}, {limit}, &v{rights}, {deadline}, {brackets}, {site}, |index| -> native_tasks::Body<'_> {{ match index {{").unwrap();
        for (index, body) in group.bodies.iter().enumerate() {
            if let Some(item) = group.item {
                writeln!(code, "index => {{ let v{item} = items[index].clone();").unwrap();
            } else {
                writeln!(code, "{index} => {{").unwrap();
            }
            for capture in self.task_captures(body) {
                writeln!(code, "let v{capture} = v{capture}.clone();").unwrap();
            }
            code.push_str("let host = host.clone(); Box::pin(async move {\n");
            self.rust_task_body(i, body, code, functions, sites);
            code.push_str("}) }\n");
        }
        if group.item.is_none() {
            code.push_str("_ => unreachable!(\"pair group index\"),\n");
        }
        code.push_str("}}).await? }");
    }

    fn rust_task_body(
        &self,
        i: usize,
        body: &Block,
        code: &mut String,
        functions: &mut String,
        sites: &ScalarRust<'_, '_>,
    ) {
        writeln!(code, "Ok('result{i}: {{").unwrap();
        self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
        writeln!(code, "v{}.clone()\n}})", body.result).unwrap();
    }
}

fn emit_time(code: &mut String, op: TimeOp, src: usize, args: [Option<usize>; 2], site: &str) {
    use TimeOp::*;
    let first = format!("v{src}");
    let second = || format!("v{}", args[0].unwrap());
    let third = || format!("v{}", args[1].unwrap());
    let checked = |expr: String| format!("({expr}).map_err(|failure| failure.at_site({site}))?");
    let clock = |capability: &str, call: &str| {
        format!(
            "host.with_binding(|host| {{ host.allow_clock(crate::modules::Capability::{capability}, {site})?; host.provider.{call}().map_err(|failure| failure.at_site({site})) }})?"
        )
    };
    let duration = |value: &str| {
        format!(
            "{{ let Scalar::Duration(value) = {value}.clone() else {{ unreachable!() }}; value }}"
        )
    };
    let instant = |value: &str| {
        format!("{{ let Scalar::Instant(value) = &{value} else {{ unreachable!() }}; value }}")
    };
    let timestamp = |value: &str| {
        format!(
            "{{ let Scalar::Timestamp(value) = {value}.clone() else {{ unreachable!() }}; value }}"
        )
    };
    let integer =
        format!("{{ let Scalar::Int(value) = {first}.clone() else {{ unreachable!() }}; value }}");
    let text = |value: String| {
        format!(
            "{{ let Scalar::String(value) = &{value} else {{ unreachable!() }}; value.as_ref() }}"
        )
    };
    let expr = match op {
        Nanoseconds => {
            format!("Scalar::Duration(crate::time_values::Duration::from_nanos({integer}))")
        }
        Milliseconds | Seconds => {
            let units = if matches!(op, Milliseconds) {
                "millis"
            } else {
                "seconds"
            };
            format!(
                "Scalar::Duration({})",
                checked(format!(
                    "crate::time_values::Duration::from_{units}({integer})"
                ))
            )
        }
        AsNanoseconds => format!("Scalar::Int({}.as_nanos())", duration(&first)),
        AddDuration | SubtractDuration => {
            let method = if matches!(op, AddDuration) {
                "checked_add"
            } else {
                "checked_sub"
            };
            format!(
                "Scalar::Duration({})",
                checked(format!(
                    "{}.{method}({})",
                    duration(&first),
                    duration(&second())
                ))
            )
        }
        After => format!(
            "Scalar::Instant({})",
            checked(format!(
                "{}.checked_add({})",
                instant(&first),
                duration(&second())
            ))
        ),
        Since => format!(
            "Scalar::Duration({})",
            checked(format!("{}.since({})", instant(&first), instant(&second())))
        ),
        Reached => format!(
            "Scalar::Bool({})",
            checked(format!(
                "{}.reached({})",
                instant(&first),
                instant(&second())
            ))
        ),
        FromUnixNanoseconds => {
            format!("Scalar::Timestamp(crate::time_values::Timestamp::from_unix_nanos({integer}))")
        }
        UnixNanoseconds => format!("Scalar::Int({}.unix_nanos())", timestamp(&first)),
        FormatTimestamp => format!(
            "Scalar::String({}.into())",
            checked(format!(
                "{}.format({}, {})",
                timestamp(&first),
                text(second()),
                text(third())
            ))
        ),
        MonotonicNow => format!(
            "Scalar::Instant({})",
            clock("MonotonicClock", "monotonic_now")
        ),
        WallNow => format!("Scalar::Timestamp({})", clock("WallClock", "wall_now")),
        Sleep | SleepUntil => format!("host.sleep(&{first}, {site}).await?"),
    };
    code.push_str(&expr);
}

fn emit_network(
    code: &mut String,
    op: NetworkOp,
    src: usize,
    args: [Option<usize>; 2],
    site: &str,
) {
    use NetworkOp::*;
    let capability = op.capability().expect("network capability");
    let text = format!("ordered::text(&v{src})");
    let handle =
        format!("{{let Scalar::NetHandle(handle) = v{src} else {{ unreachable!() }}; handle}}");
    let integer = || format!("ordered::int(&v{})", args[0].unwrap());
    let bytes = |arg: usize| {
        format!(
            "{{let Scalar::Bytes(bytes) = &v{} else {{ unreachable!() }}; bytes}}",
            args[arg].unwrap()
        )
    };
    let expr = match op {
        Resolve => format!(
            "Scalar::Seq(net.resolve({text}, {})?.into_iter().map(|endpoint| Scalar::String(endpoint.to_string().into())).collect())",
            integer()
        ),
        Connect => format!("Scalar::NetHandle(net.connect({text})?)"),
        Listen => format!("Scalar::NetHandle(net.listen({text})?)"),
        Accept => format!("Scalar::NetHandle(net.accept({handle})?)"),
        Close => format!("{{net.close({handle})?; Scalar::Unit}}"),
        Read => format!("Scalar::Bytes(net.read({handle}, {})?.into())", integer()),
        Write => format!("{{net.write({handle}, {})?; Scalar::Unit}}", bytes(0)),
        HttpGet => format!(
            "{{let reply = net.get({text}, {})?;
            Scalar::Record([(\"status\".into(), Scalar::Int(reply.status.into())),
            (\"body\".into(), Scalar::Bytes(reply.body.into()))].into())}}",
            integer()
        ),
        Receive => format!(
            "{{let (request, reply) = net.receive({handle}, {})?;
            Scalar::Record([(\"method\".into(), Scalar::String(request.method.into())),
            (\"target\".into(), Scalar::String(request.target.into())),
            (\"body\".into(), Scalar::Bytes(request.body.into())),
            (\"reply\".into(), Scalar::NetHandle(reply))].into())}}",
            integer()
        ),
        Respond => format!(
            "{{net.respond({handle}, {}, {})?; Scalar::Unit}}",
            integer(),
            bytes(1)
        ),
    };
    let receives = op.receives();
    write!(code, "ordered::modeled(host.network(crate::modules::Capability::{capability:?}, {receives}, {site}, |net| Ok({expr})).await?, {site})").unwrap();
}

pub(super) fn include_scheduler(artifact: &mut CpuArtifact) {
    artifact.include("structured_tasks", &[
        "\ntype ExecutionFailure = NativeFailure;\nmod simulation {pub type Timer = u64;}\nmod task {\n",
        "use std::{collections::{BTreeMap, VecDeque}, fmt};\nuse crate::{ExecutionFailure, FailureClass, simulation::Timer};\n",
        include_str!("../../task/path.rs"),
        "\ntask_path!();\n",
        include_str!("../../task/scope.rs"),
        "\npub(crate) mod fifo {\n",
        include_str!("../../task/fifo.rs"),
        "\n}}\n",
    ]);
}

pub(super) fn include_network(artifact: &mut CpuArtifact) {
    artifact.include(
        "loopback_network",
        &[
            "macro_rules! network_provider_contract { () => {}; }\npub(crate) mod network {\n",
            include_str!("../../modules/network.rs"),
            "\n}\nmod http {\n",
            include_str!("../../modules/http.rs"),
            "\n}\npub(crate) mod network_state {\n",
            include_str!("../../modules/network_state.rs"),
            "\n}\nmod network_client {\n",
            include_str!("../../modules/network_client.rs"),
            "\n}\nmod network_grants {\n",
            include_str!("../../modules/network_grants.rs"),
            "\n}\n",
            include_str!("native_network_runtime.rs"),
        ],
    );
}
