//! Whether a native program contains the evaluator of `tessera run`, to start over with
//! it when an Int leaves 64 bits (bn-ox7c5). This is the exception to commitment 9 of
//! DESIGN.md, so every build says which of these it is.
use super::*;
use crate::composite::beyond::INT_LIMIT;
use crate::native_ssa::{SiteId, launcher::object::SecondRun};

/// The plain launcher with the evaluator.
pub const SECOND_RUN_COMPONENT: &str = "native-second-run-v1";
/// Of a runtime that has that launcher.
pub const SECOND_RUN_FEATURE: &str = "second-run-v1";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LargeInts {
    /// No Int of this program can leave 64 bits.
    #[default]
    NotNeeded,
    Included {
        /// The first place that may leave 64 bits, if the compiler knows one.
        place: Option<String>,
        /// What this adds to the program, about.
        bytes: usize,
    },
    /// The program stops at 64 bits.
    LeftOut { place: Option<String>, why: String },
}

impl LargeInts {
    /// For the output of a build. Nothing to say if nothing is special.
    pub fn line(&self) -> Option<String> {
        let at = |place: &Option<String>| {
            let place = place.as_ref().map(|place| format!(" at {place}"));
            place.unwrap_or_default()
        };
        match self {
            Self::NotNeeded => None,
            Self::Included { place, bytes } => Some(format!(
                "An Int may need more than 64 bits{}, so the program also contains the evaluator of tessera run ({:.1} MB). To leave it out, use --no-large-int",
                at(place),
                *bytes as f64 / 1e6
            )),
            Self::LeftOut { place, why } => Some(format!(
                "An Int may need more than 64 bits{}, and there the program stops with an error: {why}",
                at(place)
            )),
        }
    }

    pub fn json(&self) -> serde_json::Value {
        match self {
            Self::NotNeeded => serde_json::json!({ "evaluator": "not_needed" }),
            Self::Included { place, bytes } => serde_json::json!({
                "evaluator": "included", "about_bytes": bytes, "first_place": place,
            }),
            Self::LeftOut { place, why } => serde_json::json!({
                "evaluator": "left_out", "reason": why, "first_place": place,
            }),
        }
    }
}

/// Where an Int may leave 64 bits first, or nothing if it cannot. The place is that of
/// a failure which is left in the code. Array kernels have theirs in the metadata.
fn first_limit(
    linked: &Linked,
    module: Verified<'_>,
    launcher: &Launcher,
) -> Option<Option<String>> {
    let site = module.failure_sites.iter().position(|site| {
        let message = site.message.as_deref();
        message.is_some_and(|message| message.contains(INT_LIMIT))
    });
    let Some(site) = site else {
        return launcher.mentions(INT_LIMIT).then_some(None);
    };
    let failure = module.static_failure(SiteId(site));
    let failure = failure.map(|failure| linked.execution_failure(failure));
    let span = failure.and_then(|failure| failure.call.or(failure.declaration));
    Some(span.map(|span| {
        let file = span.file.as_deref().map(Path::display);
        file.map_or_else(
            || format!("line {}", span.line),
            |file| format!("{file}:{}", span.line),
        )
    }))
}

/// Decide, and make what the program then contains. `ordinary` says whether this build
/// has the plain launcher and nothing that a second run lacks. `offered` tells what the
/// runtime adds with the evaluator, or that it has none.
pub(super) fn decide(
    linked: &Linked,
    module: Verified<'_>,
    launcher: &Launcher,
    wanted: bool,
    ordinary: Result<(), &str>,
    offered: impl FnOnce() -> Result<usize, String>,
) -> (LargeInts, Option<SecondRun>) {
    let Some(place) = first_limit(linked, module, launcher) else {
        return (LargeInts::NotNeeded, None);
    };
    let second = || {
        if !wanted {
            return Err("large Ints are turned off for this build".to_owned());
        }
        ordinary.map_err(|what| format!("{what} cannot start over with large Ints yet"))?;
        let second = linked.second_run().map_err(|what| {
            format!("{what}: such a program cannot start over with large Ints yet")
        })?;
        Ok((offered()?, second))
    };
    match second() {
        Ok((bytes, second)) => {
            let bytes = bytes + second.plan.len();
            (LargeInts::Included { place, bytes }, Some(second))
        }
        Err(why) => (LargeInts::LeftOut { place, why }, None),
    }
}
