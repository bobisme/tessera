//! Where a build may differ from `tessera run`: an Int beyond 64 bits.
use std::process::Output;

/// Why a build stops where `tessera run` has a larger Int (bn-1rkna).
pub const INT_LIMIT: &str =
    "this Int needs more than 64 bits, the limit of native builds; tessera run has no such limit";

/// Whether a build stopped at its limit, and nothing else is different: it
/// failed with the class and the words of the limit, and what it had written is
/// how the output of `run` begins. `run` itself must not have stopped for the
/// size of a number.
pub fn stopped_at_limit(actual: &Output, run: &Output, json: bool) -> bool {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let class = || {
        let failure: serde_json::Value = serde_json::from_slice(&actual.stderr)
            .unwrap_or_else(|error| panic!("no JSON diagnostic: {error}\n{actual:?}"));
        failure["class"] == "resource_limit"
    };
    actual.status.code() == Some(1)
        && text(&actual.stderr).contains(INT_LIMIT)
        && (!json || class())
        && run.stdout.starts_with(&actual.stdout)
        && !text(&run.stderr).contains("overflow")
        && !text(&run.stderr).contains(INT_LIMIT)
}
