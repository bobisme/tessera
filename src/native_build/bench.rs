//! The program of `tessera bench`: one function that makes the inputs, one that
//! is timed, and a launcher that calls them (`runtime/native_cpu/launcher_bench.rs`).
use super::*;
use crate::{
    composite::scalars::{self, bench as lowering},
    native_ssa::{
        self, SiteId,
        launcher::{flat::fill, wire::BENCH_FAILURE},
    },
};

/// A benchmark that native backends can compile.
pub struct Bench {
    linked: Linked,
    lowered: lowering::Lowered,
}

/// Why native backends cannot compile one.
pub struct BenchRefused {
    /// The line in a file of the user.
    pub place: String,
    pub reason: String,
}

impl Bench {
    /// An error is no refusal: something is wrong with the compiler.
    pub(crate) fn lower(
        linked: Linked,
        setup: scalars::Plan,
        measured: scalars::Plan,
        source: &str,
    ) -> Result<Result<Self, BenchRefused>, String> {
        match lowering::lower(&linked, setup, measured) {
            Ok(lowered) => Ok(Ok(Self { linked, lowered })),
            Err(failure) if refusal::of_program(&failure) => {
                let refused = refusal::Refused {
                    linked: &linked,
                    source,
                    flag: None,
                    rust: None,
                };
                let (_, place, reason) = refused.reason(failure, "the last line of a bench");
                Ok(Err(BenchRefused { place, reason }))
            }
            Err(failure) => Err(linked.execution_failure(failure).to_string()),
        }
    }

    /// Write the program to a new file.
    pub fn build(&self, backend: Backend, destination: &Path) -> Result<(), ExecutionFailure> {
        let options = Options {
            backend,
            destination,
            runtime: Runtime::Contained,
            dump_ssa: None,
            source_root: None,
            linker: LinkerChoice::Auto,
            symbols: false,
            large_ints: false,
        };
        build_entry(&self.linked, &options, Mode::Bench(self)).map(|_| ())
    }

    /// The message for what the program printed when it failed, if it was a
    /// failure of the benchmark itself.
    pub fn failure(&self, printed: &str) -> Option<String> {
        let words = printed.strip_prefix(BENCH_FAILURE)?.split_whitespace();
        let words: Vec<u64> = words.map(str::parse).collect::<Result<_, _>>().ok()?;
        let [site, count, lanes @ ..] = &words[..] else {
            return None;
        };
        let lanes = lanes.get(..usize::try_from(*count).ok()?)?;
        let site = SiteId(usize::try_from(*site).ok()?);
        let module = self.lowered.module.verify().ok()?;
        let holes = module.failure_sites.get(site.0)?.holes();
        if holes == 0 {
            let failure = self.linked.native_sequence_failure(module, site, lanes)?;
            return Some(failure.to_string());
        }
        let failure = self.linked.execution_failure(module.static_failure(site)?);
        fill(&failure.to_string(), lanes)
    }

    pub(super) fn with_launcher<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let wrong = |error: &dyn std::fmt::Display| {
            ExecutionFailure::new(
                crate::FailureClass::Diagnostic,
                "native SSA",
                error.to_string(),
            )
        };
        let lowering::Lowered {
            module,
            contracts,
            setup,
            measured,
        } = &self.lowered;
        let verified = module.verify().map_err(|error| wrong(&error))?;
        let verified = verified
            .verify_storage(contracts)
            .map_err(|error| wrong(&error))?;
        let launcher = native_ssa::launcher::Launcher::bench(verified, [*setup, *measured])?;
        Ok(consume(verified.ssa(), launcher))
    }
}
