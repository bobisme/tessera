//! Which numbers stopped a native build because a result needs more than 64
//! bits. An I64 stops there in every build. An Int will stop only in native
//! builds, once `run` has larger ones (diff 5 of bn-1rkna), and then has a
//! class and words of its own. Today both have those of an overflow, so the
//! two make the same code.
use crate::FailureClass;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Beyond {
    Int,
    I64,
}

impl Beyond {
    pub(crate) fn sized(sized: bool) -> Self {
        if sized { Self::I64 } else { Self::Int }
    }

    /// What an Int reports instead of an overflow. This is the one place that
    /// diff 5 changes for native builds.
    pub(crate) fn instead(self) -> Option<(FailureClass, &'static str)> {
        #[cfg(test)]
        if self == Self::Int && tests::MARKED.get() {
            return Some((FailureClass::ResourceLimit, tests::MARK));
        }
        None
    }

    pub(crate) fn class(self, overflow: FailureClass) -> FailureClass {
        self.instead().map_or(overflow, |(class, _)| class)
    }

    pub(crate) fn says(self, overflow: &'static str) -> &'static str {
        self.instead().map_or(overflow, |(_, words)| words)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::modules::Project;
    use std::cell::Cell;

    pub(crate) const MARK: &str = "an Int beyond one word";
    thread_local! {
        /// Ints report `MARK`, as they will report the limit of native builds.
        pub(crate) static MARKED: Cell<bool> = const { Cell::new(false) };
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
    /// I64 or U8, and nothing is marked today.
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
                let plain = sites(&source);
                assert!(plain.iter().all(|site| site.2.as_deref() != Some(MARK)));
                MARKED.set(true);
                let found = sites(&source);
                MARKED.set(false);
                let count = found
                    .iter()
                    .filter(|(_, class, message)| {
                        *class == crate::FailureClass::ResourceLimit
                            && message.as_ref().is_some_and(|text| text.starts_with(MARK))
                    })
                    .count();
                assert_eq!(count, marked, "{source}: {found:?}");
                // Only these sites differ.
                let same = plain.iter().zip(&found).filter(|(a, b)| a == b).count();
                assert_eq!(same + marked, plain.len(), "{source}");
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
                let words = |mark| {
                    MARKED.set(mark);
                    let dir = tempfile::tempdir().unwrap();
                    let path = dir.path().join("main.tes");
                    std::fs::write(&path, format!("{source}\n")).unwrap();
                    let linked = Project::load(&path).unwrap().link().unwrap();
                    let found = linked.with_native_launcher(true, false, |module, launcher, _| {
                        module.dump(None).contains(MARK) || launcher.mentions(MARK)
                    });
                    MARKED.set(false);
                    found.unwrap_or_else(|error| panic!("{source}: {error}"))
                };
                assert!(!words(false), "{source}");
                assert_eq!(words(true), marked, "{source}");
            }
        }
    }
}
