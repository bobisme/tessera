//! Which numbers stopped a native build because a result needs more than 64
//! bits. An I64 stops there in every build. An Int stops only in native and
//! stock builds, since `tessera run` has larger ones (bn-1rkna), so it has a
//! class and words of its own. The two must stay apart: a check that is removed
//! as a duplicate has to be one of the same number.
use crate::FailureClass;

#[cfg(not(feature = "evaluator"))]
pub(crate) use crate::native_ssa::launcher::wire::INT_LIMIT;
/// Nothing stops there in the evaluator.
#[cfg(feature = "evaluator")]
pub(crate) const INT_LIMIT: &str = "";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Beyond {
    Int,
    I64,
}

impl Beyond {
    pub(crate) fn sized(sized: bool) -> Self {
        if sized { Self::I64 } else { Self::Int }
    }

    /// What an Int reports instead of an overflow.
    pub(crate) fn instead(self) -> Option<(FailureClass, &'static str)> {
        (self == Self::Int).then_some((FailureClass::ResourceLimit, INT_LIMIT))
    }

    pub(crate) fn class(self, overflow: FailureClass) -> FailureClass {
        self.instead().map_or(overflow, |(class, _)| class)
    }

    pub(crate) fn says(self, overflow: &'static str) -> &'static str {
        self.instead().map_or(overflow, |(_, words)| words)
    }
}

/// For tests that compare native code with a reference.
#[cfg(test)]
pub(crate) mod testing {
    use super::INT_LIMIT;
    use crate::{ExecutionFailure, FailureClass};

    /// How a build reports the overflow of a reference on words: the same step,
    /// place and index, with the words and class of the limit.
    pub(crate) fn limited(mut overflow: ExecutionFailure) -> ExecutionFailure {
        if overflow.class != FailureClass::Arithmetic || !overflow.message.contains("overflow") {
            return overflow;
        }
        let text = &overflow.message;
        let start = text.find("line ").map_or(0, |line| {
            line + text[line..].find(": ").expect("a line and its message") + 2
        });
        let end = [" at logical index", " in result ", " (from "]
            .iter()
            .filter_map(|tail| text.find(tail))
            .min()
            .unwrap_or(text.len());
        overflow.message = format!("{}{INT_LIMIT}{}", &text[..start], &text[end..]);
        overflow.class = FailureClass::ResourceLimit;
        overflow
    }

    /// Whether native code stopped at its limit. An exact reference goes on.
    pub(crate) fn stopped(failure: &ExecutionFailure) -> bool {
        let limit = failure.message.contains(INT_LIMIT);
        assert_eq!(
            limit,
            limit && failure.class == FailureClass::ResourceLimit,
            "{failure:?}"
        );
        limit
    }
}

#[cfg(test)]
mod tests {
    use super::INT_LIMIT;
    use crate::modules::Project;

    #[test]
    fn stock_and_native_builds_say_the_same() {
        assert!(include_str!("native_failure.rs").contains(INT_LIMIT));
    }

    fn sites(source: &str) -> Vec<(String, crate::FailureClass, Option<String>)> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.tes");
        std::fs::write(&path, format!("{source}\n")).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        linked
            .with_native_launcher(true, false, |module, _, _| {
                let sites = module.failure_sites.iter();
                sites
                    .map(|site| (site.operation.clone(), site.class, site.message.clone()))
                    .collect()
            })
            .unwrap_or_else(|error| panic!("{source}: {error}"))
    }

    /// Every way to leave 64 bits in scalar code is marked for Int and not for
    /// I64 or U8.
    #[test]
    fn native_code_tells_an_int_from_an_i64() {
        for (body, inputs, result) in [
            ("a + b", "a: N, b: N", "N"),
            ("a - b", "a: N, b: N", "N"),
            ("a × b", "a: N, b: N", "N"),
            ("quotient(a, b)", "a: N, b: N", "N"),
            ("-a", "a: N, b: N", "N"),
            ("sum(xs)", "xs: Seq N", "N"),
            ("product(xs)", "xs: Seq N", "N"),
            ("map(x ↦ x + 1, xs)", "xs: Seq N", "Seq N"),
            ("xs + xs", "xs: Seq N", "Seq N"),
            ("fold((a, x) ↦ a × x, 1, xs)", "xs: Seq N", "N"),
            ("scan((a, x) ↦ a + x, 0, xs)", "xs: Seq N", "Seq N"),
        ] {
            for (number, marked) in [("Int", 1), ("I64", 0), ("U8", 0)] {
                // A negative U8 does not check, and 0 and 1 are no U8 seeds.
                if number == "U8" && (body == "-a" || body.contains("(a, x)")) {
                    continue;
                }
                let write = |text: &str| text.replace('N', number);
                let source = format!("main({}) → {} ← {body}", write(inputs), write(result));
                let found = sites(&source);
                let count = found
                    .iter()
                    .filter(|(_, class, message)| {
                        *class == crate::FailureClass::ResourceLimit
                            && message
                                .as_ref()
                                .is_some_and(|text| text.starts_with(INT_LIMIT))
                    })
                    .count();
                assert_eq!(count, marked, "{source}: {found:?}");
            }
        }
    }

    /// The same for arrays, whose messages come from the plan and not from the
    /// sites of a module.
    #[test]
    fn native_arrays_tell_an_int_from_an_i64() {
        for (body, inputs) in [
            ("sum(a)", "Vec N n → N"),
            ("a + a", "Vec N n → Vec N n"),
            ("product(a)", "Vec N n → N"),
            ("a → abs", "Vec N n → Vec N n"),
            ("a → scanSum", "Vec N n → Vec N n"),
            ("a → windowSum 2", "Vec N n → Vec N _"),
            ("∑i,j (a[i] - a[j])²", "Vec N n → N"),
            ("sum(a)", "Matrix N m n → N"),
            ("a @ a", "Matrix N 2 2 → Matrix N 2 2"),
        ] {
            for (number, marked) in [("Int", true), ("I64", false)] {
                let source = format!("main(a) : {} ← {body}", inputs.replace('N', number));
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("main.tes");
                std::fs::write(&path, format!("{source}\n")).unwrap();
                let linked = Project::load(&path).unwrap().link().unwrap();
                let found = linked.with_native_launcher(true, false, |module, launcher, _| {
                    module.dump(None).contains(INT_LIMIT) || launcher.mentions(INT_LIMIT)
                });
                let found = found.unwrap_or_else(|error| panic!("{source}: {error}"));
                assert_eq!(found, marked, "{source}");
            }
        }
    }
}
