//! Entry root for the separately selected task launcher object.
#[path = "task_plan_v1.rs"]
mod plan;
#[path = "task_continuations_v1.rs"]
mod runtime;
#[path = "launcher_task_wire.rs"]
mod task_wire;

use super::{
    Failure, Options, Rejection, launch, metadata, read_input, snapshot_unavailable, wire,
};
use plan::{Program, Value};
use std::{
    ffi::{c_char, c_int},
    fmt::Write,
    slice,
};
use task_wire::Metadata;

unsafe extern "C" {
    static tessera_task_entries_v1: [runtime::Kernel; 0];
    static tessera_task_entry_count_v1: u64;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_task_launcher_main_v1(
    argc: c_int,
    argv: *const *const c_char,
) -> c_int {
    unsafe { launch(argc, argv, run) }
}

fn run(options: Options<'_>) -> Result<String, Rejection<'static>> {
    if options.snapshot.is_some() {
        return Err(snapshot_unavailable().into());
    }
    if options.dims.is_some() {
        return Err(Failure::diagnostic("--dims requires an array signature").into());
    }
    if options.limited() {
        return Err(Failure::unsupported(
            "execution limits",
            "native-ssa",
            "execution limits are not supported by the native task launcher",
        )
        .into());
    }
    // Both symbols are emitted by the trusted compiler from the same verified
    // dense function table; the wire decoder also checks every kernel index.
    let count = unsafe { tessera_task_entry_count_v1 } as usize;
    let metadata = Metadata::decode(metadata()?, count)
        .ok_or_else(|| Failure::internal("invalid native task launcher metadata"))?;
    let entries =
        unsafe { slice::from_raw_parts((&raw const tessera_task_entries_v1).cast(), count) };
    let raw = read_input(options.input.unwrap_or("-"))?;
    let input = admit(&metadata, &raw)?;
    // The continuation driver intersects this physical cap with each
    // declared map limit. Ordinary scope owner turns still execute serially.
    let width = std::thread::available_parallelism().map_or(1, |n| n.get().min(64));
    let result = unsafe {
        runtime::run(
            &metadata.program,
            entries,
            &metadata.literals,
            &input,
            width,
        )
    }
    .map_err(|error| task_failure(&metadata, error))?;
    let mut output = String::from("⟨result: ");
    format_value(&mut output, result);
    output.push_str("⟩\n");
    Ok(output)
}

fn admit(metadata: &Metadata<'static>, raw: &str) -> Result<Vec<i64>, Failure<'static>> {
    let precondition = |message: String| Failure {
        declaration: metadata.declaration,
        ..Failure::new("precondition", "input", message)
    };
    if matches!(metadata.program, Program::Scope { .. }) {
        let count = raw.split_whitespace().count();
        return if count == 0 {
            Ok(vec![])
        } else {
            Err(precondition(format!(
                "expected 0 scalar arguments, got {count}"
            )))
        };
    }
    let args: Vec<serde_json::Value> = serde_json::from_str(raw)
        .map_err(|error| precondition(format!("expected a JSON argument array: {error}")))?;
    let [arg] = args.as_slice() else {
        return Err(precondition(format!(
            "expected 1 scalar arguments, got {}",
            args.len()
        )));
    };
    let items = arg
        .as_array()
        .ok_or_else(|| precondition("argument 1: expected Seq Int".into()))?;
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            item.as_i64()
                .ok_or_else(|| precondition(format!("argument 1: element {}: expected Int", i + 1)))
        })
        .collect()
}

fn task_failure(metadata: &Metadata<'static>, error: runtime::Error) -> Rejection<'static> {
    let (record, paths) = match error {
        runtime::Error::Child { record, paths } => (record, paths),
        runtime::Error::InvalidPlan => {
            return Failure::internal("invalid native task continuation").into();
        }
        runtime::Error::Runtime(status) => {
            return Failure::new(
                "host_abort",
                "native task scheduler",
                format!("native task scheduler status {status}"),
            )
            .into();
        }
    };
    if record.kind != 2 || record.has_lane != 0 {
        return Failure::internal("native task worker did not return a static checked failure")
            .into();
    }
    let Some(&(message, json)) = metadata.sites.get(record.site as usize) else {
        return Failure::internal("invalid native task failure site").into();
    };
    let Ok(mut failure) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(json)
    else {
        return Failure::internal("invalid native task failure diagnostic").into();
    };
    let mut message = message.to_owned();
    for path in paths {
        message.push_str(" [task root");
        for ordinal in path {
            write!(message, "/{ordinal}").unwrap();
        }
        message.push(']');
    }
    failure.insert("message".into(), serde_json::Value::String(message.clone()));
    Rejection::Formatted {
        message,
        json: serde_json::Value::Object(failure).to_string(),
    }
}

fn format_value(output: &mut String, result: Value) {
    match result {
        Value::Ints(items) => {
            output.push('[');
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    output.push_str(", ");
                }
                write!(output, "{item}").unwrap();
            }
            output.push(']');
        }
        Value::Pair(label, other) => {
            write!(output, "({label:?}, ").unwrap();
            format_value(output, *other);
            output.push(')');
        }
        Value::Joined(Some(value)) => write!(output, "Some({value})").unwrap(),
        Value::Joined(None) => output.push_str("None"),
    }
}
