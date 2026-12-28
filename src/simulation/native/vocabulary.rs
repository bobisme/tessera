//! What each word of a native `sim "title"` scenario means, for editors.
//! [`parse`](super::parse) decides what is accepted; a test keeps this
//! catalogue covering every directive, action, selector and inspector it
//! matches.

use crate::language::Language;

/// Where a word appears in a scenario, which decides what it means: `stdout()`
/// selects an operation after `next` but reads captured output after `sim.`
/// in `expect`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// `setup`, `fault`, `run` or `expect`.
    Section,
    /// Scenario grammar: `sim`, `seed`, `next`, `fails`, `is`, …
    Keyword,
    /// `sim.…` in `setup`.
    Setup,
    /// `sim.…` in `run`.
    Run,
    /// `sim.…` in `expect`.
    Inspect,
    /// The application operation a `fault` rule or `after` check selects.
    Operation,
    /// `Ok`, `Err`, `Crashed` or `None` in `expect`.
    Outcome,
    /// The I/O error a `fault` rule injects or an `expect` compares.
    Error,
}

/// One word of the scenario vocabulary.
pub struct Entry {
    pub role: Role,
    pub name: &'static str,
    /// How it is written.
    pub usage: &'static str,
    pub doc: &'static str,
}

impl Entry {
    /// Hover text: the usage, the role and the explanation.
    pub fn describe(&self) -> String {
        let role = match self.role {
            Role::Section => "scenario section",
            Role::Keyword => "scenario keyword",
            Role::Setup => "setup directive",
            Role::Run => "run action",
            Role::Inspect => "expect inspector",
            Role::Operation => "operation selector",
            Role::Outcome => "outcome pattern",
            Role::Error => "modeled I/O error",
        };
        format!("{} — {role}\n\n{}", self.usage, self.doc)
    }
}

/// The entry for `name` in `role`.
pub fn entry(role: Role, name: &str) -> Option<&'static Entry> {
    VOCABULARY.iter().find(|e| e.role == role && e.name == name)
}

macro_rules! entries {
    ($($role:ident $name:literal $usage:literal $doc:literal;)*) => {
        &[$(Entry { role: Role::$role, name: $name, usage: $usage, doc: $doc }),*]
    };
}

pub const VOCABULARY: &[Entry] = entries! {
    Section "setup" "setup"
        "Configure a fresh world before the application runs: select models with `sim.model`, supply initial files, streams, arguments and environment, and grant each capability separately.";
    Section "fault" "fault"
        "Arm I/O faults. Each rule selects an application operation by its kind and exact virtual key and fires once. Required rules always arm; `optional` rules are chosen by a fault mask.";
    Section "run" "run [\"schedule\"]"
        "The ordered harness actions: `binding ← main(...)` calls and world directives. A quoted name on an additional `run` declares another schedule.";
    Section "expect" "expect"
        "Assertions after the run: outcomes of run bindings, `sim.…` state inspectors, and `always` or `after OPERATION` checks at effect boundaries.";

    Keyword "sim" "sim \"title\""
        "A native simulation scenario for the `main` of this file. Run it with `tessera sim FILE` or `tessera test --sim FILE`. Scenarios are omitted from production builds; the application never receives harness bindings.";
    Keyword "seed" "seed N"
        "The scenario's base seed for scheduler, fault and application choices.";
    Keyword "optional" "optional next OP(...) …"
        "Make a fault rule selectable by a fault mask instead of always armed.";
    Keyword "task" "task N next OP(...) …"
        "Match a fault only in process epoch N. The default is zero; `sim.restart()` starts a new epoch.";
    Keyword "next" "next OP(key) fails ERROR"
        "Fault the next admitted occurrence of the selected operation. Denied or skipped calls do not count.";
    Keyword "at" "at N OP(key) fails ERROR"
        "Fault the Nth admitted occurrence of the selected operation, counting from one.";
    Keyword "fails" "… fails ERROR"
        "The modeled error the selected operation returns. A scripted failure skips the provider, so a failed write commits zero bytes and a failed rename changes no keys.";
    Keyword "with" "next replaceFileAtomic(key) with({...})"
        "A replacement fault script: `writes` steps (`{\"limit\":N}`, `\"interrupted\"`, `\"disk_full\"`), an optional `crash` with its checkpoint, and `fail_directory_sync`.";
    Keyword "always" "always INSPECTOR = VALUE"
        "Check virtual state after every application effect.";
    Keyword "after" "after OP(key) INSPECTOR = VALUE"
        "Check virtual state right after the selected operation completes.";
    Keyword "check" "check FUNCTION(INSPECTOR, ...)"
        "Call a Tessera function from this file that returns `Bool`. It must hold in the undisturbed run and in every run of `--interrupt`. `sim.output(binding)` and `sim.file(path)` are `Option String` here: None if the call failed or the file does not exist.";
    Keyword "is" "binding is Ok | Err | Crashed"
        "Compare the outcome of a run binding by its constructor.";

    Setup "model" "sim.model(\"NAME\")"
        "Select a versioned world model: `text-files/1`, `read-files/1`, `files/1`, `files/2`, `process/1`, `stdout/1`, `stderr/1`, `arguments/1`, `environment/1`, `random-system/1` or `virtual-monotonic/1`. A model the application needs but the scenario lacks fails preflight, even on untaken branches.";
    Setup "atomicRename" "sim.atomicRename(\"POLICY\")"
        "With `files/2`, when a rename becomes durable: `persists_on_directory_sync` or `persists_on_rename`.";
    Setup "writeFile" "sim.writeFile(path, text)"
        "An initial virtual file with text contents.";
    Setup "writeBytes" "sim.writeBytes(path, bytes)"
        "An initial virtual file with byte contents.";
    Setup "stdin" "sim.stdin(data)"
        "Initial virtual standard input.";
    Setup "env" "sim.env(key, value)"
        "One virtual environment variable.";
    Setup "args" "sim.args(text, ...)"
        "The virtual command-line arguments.";
    Setup "epoch" "sim.epoch(nanoseconds)"
        "The initial signed wall-clock epoch, separate from the monotonic tick.";
    Setup "limits" "sim.limits(fuel, events, horizon)"
        "Override the budgets: 100,000 scalar instructions, 1,024 events and a 60-second horizon in nanoseconds. Exceeding one makes the trial inconclusive.";
    Setup "grantRead" "sim.grantRead(path)" "Grant reading one virtual path.";
    Setup "grantWrite" "sim.grantWrite(path)" "Grant writing one virtual path.";
    Setup "grantStdout" "sim.grantStdout()" "Grant writing standard output.";
    Setup "grantStderr" "sim.grantStderr()" "Grant writing standard error.";
    Setup "grantStdin" "sim.grantStdin()" "Grant reading standard input.";
    Setup "grantArgs" "sim.grantArgs()" "Grant reading the command-line arguments.";
    Setup "grantEnv" "sim.grantEnv(key)" "Grant reading one environment variable.";
    Setup "grantRandomSystem" "sim.grantRandomSystem()"
        "Grant system seed requests, served by the world's virtual seed provider.";
    Setup "grantMonotonic" "sim.grantMonotonic()" "Grant reading the virtual monotonic clock.";
    Setup "grantTimer" "sim.grantTimer()" "Grant scheduling virtual timers.";

    Run "timer" "sim.timer(source, delay)"
        "Schedule a virtual timer from a numbered source after `delay` nanoseconds.";
    Run "advance" "sim.advance()"
        "Jump to the next timer tick and admit every timer due then, in (tick, source, ordinal) order.";
    Run "correctWall" "sim.correctWall(timestamp)"
        "Correct the virtual wall clock without moving the monotonic tick.";
    Run "restart" "sim.restart()"
        "Restart the process: close handles, discard pending timers and start a new epoch at the next `main` call. Files, stream state and acknowledgments survive.";
    Run "powerLoss" "sim.powerLoss()"
        "Lose power and run recovery: only durable file state survives.";
    Run "syncDirectory" "sim.syncDirectory()"
        "Persist the current name mappings.";
    Run "acknowledge" "sim.acknowledge(\"binding\")"
        "Retain a prior call or handle operation's I/O outcome outside the application, for `sim.acknowledged` in `expect`.";
    Run "openTruncate" "handle ← sim.openTruncate(path)"
        "Open a writable virtual handle, committing truncation immediately. Pass the binding's name as text to the handle actions.";
    Run "writeHandle" "binding ← sim.writeHandle(\"handle\", data)"
        "Write through an open handle. A failed write commits zero bytes.";
    Run "writePrefix" "binding ← sim.writePrefix(\"handle\", data, limit)"
        "Write at most `limit` bytes through a handle and record the accepted count.";
    Run "bufferWrite" "binding ← sim.bufferWrite(\"handle\", data, limit)"
        "Buffer at most `limit` bytes; `flushHandle` makes them visible.";
    Run "flushHandle" "binding ← sim.flushHandle(\"handle\")"
        "Publish a handle's buffered bytes.";
    Run "syncFile" "binding ← sim.syncFile(\"handle\")"
        "Persist a handle's visible bytes.";
    Run "closeHandle" "binding ← sim.closeHandle(\"handle\")"
        "Close an open handle.";

    Inspect "file" "sim.file(path) = text | None"
        "The visible text of a virtual file. A missing file equals `None`.";
    Inspect "durableFile" "sim.durableFile(path) = text | None"
        "The text persisted at a durable directory entry, as recovery after power loss would see it.";
    Inspect "stdout" "sim.stdout() = text" "Captured virtual standard output.";
    Inspect "stderr" "sim.stderr() = text" "Captured virtual standard error.";
    Inspect "task" "sim.task() = N" "The current process epoch.";
    Inspect "acknowledged" "sim.acknowledged(\"binding\") = text"
        "The outcome retained by `sim.acknowledge` for a run binding.";
    Inspect "now" "sim.now() = tick" "The virtual monotonic nanosecond tick.";
    Inspect "wallNow" "sim.wallNow() = nanoseconds" "The signed virtual wall-clock time.";
    Inspect "output" "sim.output(binding) = \"rendered\""
        "The rendered entry result of a run binding, as `tessera run` would print it.";

    Operation "readText" "readText(path)" "Reading a virtual file as text. Can fail with `NotFound` or `Unavailable`.";
    Operation "writeText" "writeText(path)" "Writing a virtual file as text. Can fail with `Unavailable` or `DiskFull`.";
    Operation "rename" "rename(source, destination)" "Renaming a virtual file; both keys must match. Can fail with `NotFound` or `Unavailable`.";
    Operation "stdout" "stdout()" "Writing standard output. Can fail with `Unavailable` or `BrokenPipe`.";
    Operation "stderr" "stderr()" "Writing standard error. Can fail with `Unavailable` or `BrokenPipe`.";
    Operation "stdin" "stdin()" "Reading standard input.";
    Operation "openTruncate" "openTruncate(path)" "Opening a writable handle. Can fail with `Unavailable` or `DiskFull`.";
    Operation "writeHandle" "writeHandle(path)" "Writing through a handle on the path. Can fail with `Unavailable` or `DiskFull`.";
    Operation "writePrefix" "writePrefix(path)" "A bounded write through a handle on the path.";
    Operation "bufferWrite" "bufferWrite(path)" "A buffered write through a handle on the path.";
    Operation "flushHandle" "flushHandle(path)" "Flushing a handle's buffered bytes.";
    Operation "syncFile" "syncFile(path)" "Persisting a handle's visible bytes.";
    Operation "syncDirectory" "syncDirectory()" "Persisting the directory's name mappings.";
    Operation "closeHandle" "closeHandle(path)" "Closing a handle on the path.";
    Operation "replaceFileAtomic" "replaceFileAtomic(path)"
        "`std.fs` atomic replacement: staged writes, rename and directory sync. Script its steps with `with({...})`.";
    Operation "args" "args()" "Reading the command-line arguments.";
    Operation "env" "env(key)" "Reading one environment variable.";
    Operation "systemSeed" "systemSeed()" "A system seed request. Recorded, but the I/O script cannot fault it.";
    Operation "wallNow" "wallNow()" "Reading the wall clock.";

    Outcome "Ok" "binding is Ok" "The call returned `Ok`.";
    Outcome "Err" "binding is Err | binding = Err(ERROR)"
        "The call returned `Err`, optionally a specific modeled error. A returned `Err` is data for the harness; a checked execution failure stops the trial.";
    Outcome "Crashed" "binding is Crashed"
        "An injected crash stopped the call, and the harness may continue without a returned result.";
    Outcome "None" "sim.file(path) = None" "The file does not exist.";

    Error "NotFound" "NotFound" "The key does not exist. Read and rename can fail this way.";
    Error "Unavailable" "Unavailable" "The provider is unavailable. Any modeled operation can fail this way.";
    Error "DiskFull" "DiskFull" "No space: open and file writes can fail this way, committing zero bytes.";
    Error "BrokenPipe" "BrokenPipe" "The stream's reader is gone. Standard output and error can fail this way.";
};

/// The role and name of the scenario word at `col` (bytes) on zero-based
/// `line`, or None outside a scenario or for a name the resolver handles:
/// `main` and run bindings.
pub fn word_at(source: &str, language: Language, line: usize, col: usize) -> Option<(Role, &str)> {
    let block = crate::names::scenario_lines(source, language)
        .into_iter()
        .find(|lines| lines.contains(&line))?;
    let lines: Vec<&str> = source.lines().collect();
    let text = lines.get(line)?;
    let words = words(text);
    let index = words
        .iter()
        .position(|&(start, word)| (start..=start + word.len()).contains(&col))?;
    let (start, word) = words[index];
    let before = |n: usize| index.checked_sub(n).map(|i| words[i].1);
    let after_dot = text[..start].trim_end().ends_with('.');
    let section = lines[block.start + 1..=line]
        .iter()
        .rev()
        .map(|l| l.trim_start())
        .find_map(|l| {
            ["setup", "fault", "run", "expect"].into_iter().find(|s| {
                l.strip_prefix(s).is_some_and(|title| {
                    title.is_empty() || title.starts_with(" \"") || title.starts_with(" r\"")
                })
            })
        })
        .unwrap_or("");
    let role = if line == block.start || word == "sim" && !after_dot {
        (word == "sim").then_some(Role::Keyword)?
    } else if index == 0 && text.trim_start() == word || index == 0 && section == word {
        Role::Section
    } else if after_dot && before(1) == Some("sim") {
        match section {
            "setup" => Role::Setup,
            "run" => Role::Run,
            _ => Role::Inspect,
        }
    } else if before(1) == Some("fails")
        || matches!(before(1), Some("Err")) && text[..start].trim_end().ends_with('(')
    {
        Role::Error
    } else if before(1) == Some("is") || section == "expect" && entry(Role::Outcome, word).is_some()
    {
        Role::Outcome
    } else if section == "fault" && entry(Role::Keyword, word).is_some()
        || section == "expect" && matches!(word, "always" | "after" | "check" | "is")
        || section.is_empty() && word == "seed"
    {
        Role::Keyword
    } else if matches!(before(1), Some("next" | "after")) || before(2) == Some("at") {
        Role::Operation
    } else {
        return None;
    };
    entry(role, word).map(|e| (role, e.name))
}

/// Identifier-like words with their byte offsets, skipping string literals.
fn words(text: &str) -> Vec<(usize, &str)> {
    let mut out = vec![];
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c == '"' {
            while let Some((_, c)) = chars.next() {
                match c {
                    '\\' => {
                        chars.next();
                    }
                    '"' => break,
                    _ => {}
                }
            }
        } else if c.is_alphanumeric() || c == '_' {
            let mut end = at + c.len_utf8();
            while let Some(&(next, c)) = chars.peek() {
                if !(c.is_alphanumeric() || c == '_') {
                    break;
                }
                end = next + c.len_utf8();
                chars.next();
            }
            if &text[at..end] == "r" && chars.next_if(|&(_, c)| c == '"').is_some() {
                chars.by_ref().find(|&(_, c)| c == '"');
                continue;
            }
            out.push((at, &text[at..end]));
        }
    }
    out
}

/// The callee of a run binding's value: `main` for `x ← main(...)`,
/// `openTruncate` for `h ← sim.openTruncate(path)`.
pub fn binding_value(source: &str, line: usize) -> Option<&str> {
    let text = source.lines().nth(line)?;
    let (_, value) = text.split_once('←')?;
    let value = value.trim_start();
    let value = value.strip_prefix("sim.").unwrap_or(value);
    let end = value.find('(')?;
    Some(value[..end].trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every name a `("name", …)` arm of these parser functions accepts.
    fn accepted(function: &str) -> Vec<&'static str> {
        let parser = include_str!("parse.rs");
        let start = parser.find(&format!("\nfn {function}(")).unwrap();
        let body = &parser[start + 1..];
        let body = &body[..body.find("\nfn ").unwrap_or(body.len())];
        let mut names = vec![];
        for (at, _) in body.match_indices("(\"") {
            let rest = &body[at + 2..];
            let end = rest.find('"').unwrap();
            if rest[end..].starts_with("\",") || rest[end..].starts_with("\" |") {
                names.push(&rest[..end]);
            }
        }
        names
    }

    #[test]
    fn every_parser_word_is_documented() {
        for (function, role) in [
            ("setup", Role::Setup),
            ("add_schedule", Role::Run),
            ("operation", Role::Operation),
            ("state_check", Role::Inspect),
        ] {
            let names = accepted(function);
            assert!(names.len() > 3, "{function}: {names:?}");
            for name in names {
                if name == "main" {
                    continue;
                }
                assert!(
                    entry(role, name).is_some(),
                    "{function}: {name} has no {role:?} entry"
                );
            }
        }
    }

    const SCENARIO: &str = "main(path) ← path\n\nsim \"retry\"\n  seed 3\n  setup\n    sim.model(\"files/2\")\n    sim.stdin(\"x\")\n  fault\n    optional task 1 next writeText(\"a\") fails DiskFull\n    at 2 stdout() fails BrokenPipe\n  run\n    out ← main(\"a\")\n    sim.restart()\n  expect\n    out is Crashed\n    after writeText(\"a\") sim.stdout() = \"next\"\n    out = Err(Unavailable)\n";

    fn role(line: usize, word: &str) -> Option<(Role, &'static str)> {
        let text = SCENARIO.lines().nth(line).unwrap();
        word_at(SCENARIO, Language::Today, line, text.find(word).unwrap())
            .map(|(r, n)| (r, entry(r, n).unwrap().name))
    }

    #[test]
    fn words_take_their_role_from_the_section() {
        assert_eq!(role(2, "sim"), Some((Role::Keyword, "sim")));
        assert_eq!(role(3, "seed"), Some((Role::Keyword, "seed")));
        assert_eq!(role(4, "setup"), Some((Role::Section, "setup")));
        assert_eq!(role(5, "model"), Some((Role::Setup, "model")));
        assert_eq!(role(6, "stdin"), Some((Role::Setup, "stdin")));
        assert_eq!(role(8, "optional"), Some((Role::Keyword, "optional")));
        assert_eq!(role(8, "task"), Some((Role::Keyword, "task")));
        assert_eq!(role(8, "writeText"), Some((Role::Operation, "writeText")));
        assert_eq!(role(8, "DiskFull"), Some((Role::Error, "DiskFull")));
        assert_eq!(role(9, "stdout"), Some((Role::Operation, "stdout")));
        assert_eq!(role(12, "restart"), Some((Role::Run, "restart")));
        assert_eq!(role(14, "Crashed"), Some((Role::Outcome, "Crashed")));
        assert_eq!(role(15, "after"), Some((Role::Keyword, "after")));
        assert_eq!(role(15, "writeText"), Some((Role::Operation, "writeText")));
        assert_eq!(role(15, "stdout"), Some((Role::Inspect, "stdout")));
        assert_eq!(role(16, "Unavailable"), Some((Role::Error, "Unavailable")));
        // Left to the resolver, and text inside strings.
        assert_eq!(role(11, "main"), None);
        assert_eq!(role(11, "out"), None);
        assert_eq!(role(0, "main"), None);
        assert_eq!(binding_value(SCENARIO, 11), Some("main"));
    }
}
