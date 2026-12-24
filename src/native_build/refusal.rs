//! What a user reads when native builds cannot compile a program: where, what,
//! and the command that builds it with Rust instead, if there is one.
use super::*;
use crate::{FailureClass, SourceSpan};

/// A build that native backends refused.
pub struct Refused<'a> {
    pub linked: &'a Linked,
    /// The program as the user named it.
    pub source: &'a str,
    /// The option that does not work with the effects of the program.
    pub flag: Option<&'a str>,
    /// The same build with `--backend rust`, if that backend can translate the
    /// program.
    pub rust: Option<String>,
}

/// Whether native backends refused the program itself, and not its flags, the
/// runtime package or the toolchain.
pub fn of_program(failure: &ExecutionFailure) -> bool {
    failure.class == FailureClass::UnsupportedTarget
        && failure.target.as_deref() == Some("native-ssa")
        // The user chose a mode that does not fit the program.
        && !failure.message.contains("--native-")
}

/// Whether a mode without effects refused an effect or a task.
pub fn of_effects(failure: &ExecutionFailure) -> bool {
    failure.message == "ordered host effects are not supported by native SSA"
}

/// The refusal of every program on a platform without native builds.
pub fn platform() -> ExecutionFailure {
    let (arch, os) = (std::env::consts::ARCH, std::env::consts::OS);
    ExecutionFailure::unsupported_target(
        "build",
        "native-ssa",
        format!("native builds do not support this platform ({arch} {os}), only x86-64 GNU/Linux"),
    )
}

impl Refused<'_> {
    /// Say it in the words of the user. Class, operation, target and spans of
    /// the failure stay as they are.
    pub fn explain(&self, failure: ExecutionFailure) -> ExecutionFailure {
        let mut failure = self.located(failure);
        let place = self.place(&failure);
        let operation = failure.operation.as_deref().unwrap_or("entry");
        let reason = if let Some(flag) = self.flag {
            format!("{flag} does not support effects or tasks ('{operation}'); leave it out")
        } else {
            let entry = self.linked.entry_name.as_deref().unwrap_or("main");
            sentence(operation, &without_paths(&failure.message), entry)
        };
        failure.message = format!("{place}: {reason}");
        if let Some(command) = &self.rust {
            failure.message +=
                &format!(". To build with Rust instead, which needs rustc: {command}");
        }
        failure
    }

    /// Some refusals have no place, or one in the linked text. Those of a
    /// whole entry are at its signature.
    fn located(&self, failure: ExecutionFailure) -> ExecutionFailure {
        let message = failure.message.clone();
        let mut failure = failure;
        if failure.declaration.is_none()
            && failure.call.is_none()
            && let Ok(plan) = self.linked.scalar_plan()
        {
            failure.declaration = plan.scalar_plan().entry_span().map(Box::new);
        }
        let mut failure = self.linked.remap_execution_failure(failure);
        failure.message = message;
        failure
    }

    /// The line in a file of the user, if the operation has one. An operation
    /// inside `std` is reported where it was called.
    fn place(&self, failure: &ExecutionFailure) -> String {
        let spans = [&failure.declaration, &failure.call];
        let own = |span: &&SourceSpan| {
            let file = span.file.as_deref();
            file.is_some_and(|file| !file.to_string_lossy().starts_with("tessera-std:"))
        };
        match spans.into_iter().flatten().map(|span| &**span).find(own) {
            Some(span) => format!(
                "{}:{}",
                self.shown(span.file.as_deref().unwrap()),
                span.line
            ),
            None => self.source.to_owned(),
        }
    }

    /// A path relative to what the user typed.
    fn shown(&self, file: &Path) -> String {
        let source = Path::new(self.source);
        let Ok(full) = source.canonicalize() else {
            return file.display().to_string();
        };
        if full == file {
            return self.source.to_owned();
        }
        let (typed, full) = if full.is_dir() {
            (Some(source), Some(full.as_path()))
        } else {
            (source.parent(), full.parent())
        };
        match (typed, full.and_then(|full| file.strip_prefix(full).ok())) {
            (Some(typed), Some(rest)) => typed.join(rest).display().to_string(),
            _ => file.display().to_string(),
        }
    }
}

/// Types print as `Name@/path/of/its/file.tes`. Leave out the path.
fn without_paths(message: &str) -> String {
    let mut parts = message.split('@');
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let named = text.ends_with(|c: char| c.is_alphanumeric() || c == '_');
        match part.find(".tes") {
            Some(end) if named => text.push_str(&part[end + ".tes".len()..]),
            _ => {
                text.push('@');
                text.push_str(part);
            }
        }
    }
    text
}

const NETWORK: [&str; 10] = [
    "resolve", "connect", "listen", "accept", "read", "write", "close", "get", "receive", "respond",
];

/// What native builds do not support, from the message of the lowering.
fn sentence(operation: &str, message: &str, entry: &str) -> String {
    // A record type has colons too, and the reason after it has none.
    let typed = |prefix: &str| message.strip_prefix(prefix)?.rsplit_once(": ");
    // Some already are sentences about native builds.
    if message.starts_with("native builds ") {
        return message.to_owned();
    }
    let reason = if message.starts_with("standalone native effects support") {
        if NETWORK.contains(&operation) {
            format!("network operations ('{operation}')")
        } else {
            format!("the operation '{operation}'")
        }
    } else if message.starts_with("packaged tasks support") {
        format!("the operation '{operation}'")
    } else if message.starts_with("a packaged program that opens a task scope") {
        format!("'{operation}' in a program that opens a task scope; read files with 'readBytes'")
    } else if message.starts_with("a packaged file stream must be made at most once") {
        format!("a file stream that is made more than once or in a loop ('{operation}')")
    } else if let Some((name, why)) = (message
        .strip_prefix("native SSA does not support scalar operation '"))
    .and_then(|rest| rest.split_once("': "))
    {
        if why.starts_with("native builds ") {
            return why.to_owned();
        }
        let what = if name == "recursive call" {
            "this recursive call".to_owned()
        } else {
            format!("the operation '{name}'")
        };
        if why == "operation is outside the native scalar subset" {
            what
        } else {
            format!("{what} here: {why}")
        }
    } else if let Some(kind) = message.strip_prefix("native SSA does not support input type ") {
        format!("the type {kind} as input of {entry}")
    } else if let Some(kind) = message.strip_prefix("native SSA does not support result type ") {
        format!("the type {kind} as result of {entry}")
    } else if let Some((kind, why)) = typed("native SSA input type ") {
        format!("the type {kind} as input of {entry}: {why}")
    } else if let Some((kind, why)) = typed("native SSA result type ") {
        format!("the type {kind} as result of {entry}: {why}")
    } else if let Some(kind) =
        message.strip_prefix("unsupported packaged flat collection boundary type ")
    {
        format!("the type {kind} as input or result of {entry}")
    } else {
        format!("this program: {message}")
    };
    format!("native builds do not support {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_of_the_lowering_become_reasons() {
        for (operation, message, expected) in [
            (
                "streamFile",
                "a packaged file stream must be made at most once, outside loops",
                "native builds do not support a file stream that is made more than once or in a loop ('streamFile')",
            ),
            (
                "distinct",
                "native SSA does not support scalar operation 'distinct': tables need: other keys",
                "native builds do not support the operation 'distinct' here: tables need: other keys",
            ),
            (
                "array_call",
                "native SSA does not support scalar operation 'array_call': native builds cannot call it",
                "native builds cannot call it",
            ),
            (
                "entry",
                "native SSA result type ⟨a: Set Id@/my apps/x.tes ∥ b: T@/y.tes⟩: too deep",
                "native builds do not support the type ⟨a: Set Id ∥ b: T⟩ as result of f: too deep",
            ),
            (
                "entry",
                "native SSA does not support input type Seq Int",
                "native builds do not support the type Seq Int as input of f",
            ),
            (
                "launcher",
                "unsupported packaged flat collection boundary type T@/y.tes",
                "native builds do not support the type T as input or result of f",
            ),
            (
                "entry",
                "a row layout exceeds the descriptor limits",
                "native builds do not support this program: a row layout exceeds the descriptor limits",
            ),
        ] {
            assert_eq!(sentence(operation, &without_paths(message), "f"), expected);
        }
        // A matrix product is no type.
        assert_eq!(without_paths("a @ b in c.tes"), "a @ b in c.tes");
    }

    #[test]
    fn only_refusals_of_the_program_are_explained() {
        let refused = |target, message: &str| {
            of_program(&ExecutionFailure::unsupported_target(
                "entry", target, message,
            ))
        };
        assert!(refused("native-ssa", "a reason"));
        assert!(!refused("cpu", "cranelift backend unavailable: no text"));
        assert!(!refused(
            "native-ssa",
            "--native-effects requires an ordered host entry"
        ));
        assert!(!of_program(&ExecutionFailure::from("native SSA is broken")));
    }
}
