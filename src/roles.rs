//! What each argument of a built-in function is: the function that it calls, the
//! value that it works on, the start of a loop. An analysis that knows a
//! function by its name asks here for the place of an argument, so that the
//! order of arguments stands in one place (bn-13kws). `catalogue` has their names
//! for people, and `tests/callbacks.rs` runs a call of each that takes a function.
//!
//! Functions of one argument, operators and forms with a syntax of their own,
//! such as `if` and `for`, have no row.
use Role::{Count, Function, FunctionOrList, Other, Start, Subject};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The built-in calls it, with this many arguments.
    Function(usize),
    /// Such a function, or a list with its results.
    FunctionOrList(usize),
    /// The list, stream, map, text or other value that the call is about.
    Subject,
    /// The state before the first step.
    Start,
    /// How many steps, items or bytes at most.
    Count,
    /// Anything else, which no analysis asks for by its role.
    Other,
}

pub(crate) struct Call {
    name: &'static str,
    /// In the order in which a program writes them.
    order: &'static [Role],
}

const fn call(name: &'static str, order: &'static [Role]) -> Call {
    Call { name, order }
}

#[rustfmt::skip]
const BUILT_IN: &[Call] = &[
    call("map", &[Function(1), Subject]),
    call("mapRows", &[Function(1), Subject]),
    call("parMap", &[Function(1), Subject]),
    call("filter", &[FunctionOrList(1), Subject]),
    call("sortBy", &[FunctionOrList(1), Subject]),
    call("fold", &[Function(2), Start, Subject]),
    call("scan", &[Function(2), Start, Subject]),
    call("foldWhile", &[Function(2), Start, Subject]),
    call("tryFold", &[Function(2), Start, Subject]),
    call("reduceSegments", &[Function(2), Start, Other, Subject]),
    call("scanSegments", &[Function(2), Start, Other, Subject]),
    call("iterate", &[Function(1), Count, Start]),
    call("loopFuel", &[Function(1), Count, Start]),
    call("loopDecreasing", &[Start, Function(1), Function(1)]),
    call("mapErr", &[Function(1), Subject]),
    call("mapStream", &[Function(1), Subject]),
    call("unfoldStream", &[Function(1), Start]),
    call("takeUpTo", &[Count, Subject]),
    call("unicodeWordFrequencies", &[Other, Subject]),
    call("getOr", &[Subject, Other]),
    call("must", &[Subject]),
    call("take", &[Count, Subject]),
    call("slice", &[Other, Other, Subject]),
    call("keysByCount", &[Other, Subject]),
    call("selectRank", &[Other, Other, Subject]),
    call("lagDiff", &[Count, Subject]),
    call("windowSum", &[Count, Subject]),
    call("rowSum", &[Count, Subject]),
    call("equalEach", &[Subject, Other]),
    call("mapGet", &[Other, Subject]),
    call("mapInsert", &[Other, Other, Subject]),
    call("mapRemove", &[Other, Subject]),
    call("setInsert", &[Other, Subject]),
    call("setRemove", &[Other, Subject]),
    call("containsKey", &[Other, Subject]),
    call("quotient", &[Subject, Other]),
    call("quotientResult", &[Subject, Other]),
    call("swapAxes", &[Other, Other, Subject]),
    call("sliceAxis", &[Other, Other, Other, Subject]),
    call("reshape", &[Other, Subject]),
    call("sumAxis", &[Other, Subject]),
    call("softmax", &[Other, Subject]),
    call("layerNorm", &[Other, Subject]),
    call("matmul", &[Subject, Other]),
    call("attention", &[Subject, Other, Other]),
    call("pair", &[Subject, Other]),
    call("runeIds", &[Other, Subject]),
    call("utf8Or", &[Other, Subject]),
    call("randomDerive", &[Other, Subject]),
    call("randomSplit", &[Count, Subject]),
    call("randomInt", &[Other, Other, Subject]),
    call("randomUnitF64", &[Other, Subject]),
];

/// Functions of the library that Rust performs, by their module.
#[rustfmt::skip]
const LIBRARY: &[(&str, Call)] = &[
    ("fs", call("withFile", &[Subject, Other, Function(1)])),
    ("fs", call("readUpTo", &[Count, Subject])),
    ("fs", call("streamFile", &[Count, Subject])),
    ("task", call("scope", &[Function(1)])),
    ("task", call("spawn", &[Function(1), Other])),
    ("task", call("both", &[Function(1), Function(1), Other])),
    ("task", call("bothUntil", &[Function(1), Function(1), Other, Other])),
    ("task", call("mapConcurrent", &[Count, Function(1), Subject, Other])),
    ("task", call("mapConcurrentUntil", &[Count, Function(1), Subject, Other, Other])),
    ("task", call("runBracket", &[Function(1), Function(1)])),
    ("task", call("runServe", &[Function(1), Function(1)])),
];

/// A built-in function of two or more arguments.
pub(crate) fn built_in(name: &str) -> Option<&'static Call> {
    BUILT_IN.iter().find(|call| call.name == name)
}

/// A function of the library that Rust performs. `module` is its short name.
pub(crate) fn library(module: &str, name: &str) -> Option<&'static Call> {
    let mut rows = LIBRARY.iter();
    let row = rows.find(|(file, call)| *file == module && call.name == name);
    row.map(|(_, call)| call)
}

/// The arguments of a stage in a pipeline, with the value that flows into it. A
/// function that begins with the start of a loop takes it first, any other last.
pub(crate) fn with_flowing<T>(name: Option<&str>, mut args: Vec<T>, flowing: T) -> Vec<T> {
    let call = name.and_then(built_in);
    let first = call.is_some_and(|call| call.order.first() == Some(&Start));
    args.insert(if first { 0 } else { args.len() }, flowing);
    args
}

impl Call {
    pub(crate) fn arity(&self) -> usize {
        self.order.len()
    }

    /// The places of the functions that it calls, and how many arguments each
    /// gets.
    pub(crate) fn functions(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let mut order = self.order.iter().enumerate();
        std::iter::from_fn(move || {
            order.find_map(|(at, role)| match role {
                Function(takes) | FunctionOrList(takes) => Some((at, *takes)),
                _ => None,
            })
        })
    }

    /// Whether a list with the results can stand for the function.
    pub(crate) fn takes_list_for_function(&self) -> bool {
        let mut order = self.order.iter();
        order.any(|role| matches!(role, FunctionOrList(_)))
    }

    /// The argument with a role, if the call has all of its arguments.
    pub(crate) fn argument<'a, T>(&self, args: &'a [T], role: Role) -> Option<&'a T> {
        let at = self.order.iter().position(|&other| other == role)?;
        (args.len() == self.arity()).then(|| &args[at])
    }

    /// The function that it calls, if the call has all of its arguments.
    pub(crate) fn function<'a, T>(&self, args: &'a [T]) -> Option<&'a T> {
        let (at, _) = self.functions().next()?;
        (args.len() == self.arity()).then(|| &args[at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::PRIMITIVES;
    use std::collections::BTreeSet;

    /// Operators and forms of the language, private operations that only the
    /// library calls with a fixed order, and functions of values that no
    /// analysis tells apart.
    const WITHOUT_ROLES: &[&str] = &[
        "equality",
        "order",
        "if",
        "and",
        "or",
        "for",
        "index",
        "add",
        "subtract",
        "multiply",
        "divide",
        "byteFind",
        "bytePushChunk",
        "byteJoinChunks",
        "byteDecodeChunk",
        "jsonLook",
        "jsonToken",
        "jsonQuote",
        "jsonPush",
        "jsonRemember",
        "jsonFinish",
        "jsonEntry",
        "unicodeIs",
        "intAnd",
        "f64Call",
        "unicodeNormalize",
        "unicodeSliceBytes",
        "regexSpans",
        "unicodeSplitLiteral",
        "unicodeJoinLiteral",
        "channel",
        "send",
        "readFile",
        "joinUntil",
        "receiveUntil",
        "drainUntil",
        "addDuration",
        "subtractDuration",
        "after",
        "since",
        "reached",
        "formatTimestamp",
        "join",
    ];

    /// `einsum` has no row, because it takes one or two.
    #[test]
    fn each_function_of_two_arguments_has_a_row_of_the_same_length() {
        let rows = || BUILT_IN.iter().chain(LIBRARY.iter().map(|(_, call)| call));
        let names: BTreeSet<_> = rows().map(|call| call.name).collect();
        assert_eq!(names.len(), rows().count(), "a name has two rows");
        for call in rows() {
            for listed in PRIMITIVES.iter().filter(|p| p.name == call.name) {
                assert_eq!(listed.arity, call.arity(), "{}", call.name);
            }
        }
        let missing: Vec<_> = (PRIMITIVES.iter())
            .filter(|p| p.arity > 1 && !p.name.contains('.') && p.name != "einsum")
            .map(|p| p.name)
            .filter(|name| !names.contains(name) && !WITHOUT_ROLES.contains(name))
            .collect();
        assert!(missing.is_empty(), "no roles for {missing:?}");
        for name in WITHOUT_ROLES {
            assert!(!names.contains(name), "{name} has roles now");
            assert!(PRIMITIVES.iter().any(|p| p.name == *name), "{name} is gone");
        }
    }

    /// The catalogue has a function, and the start of a loop, in the same places.
    #[test]
    fn functions_and_starts_stand_where_the_catalogue_has_them() {
        for listed in PRIMITIVES {
            let call = built_in(listed.name).or_else(|| {
                let mut rows = LIBRARY.iter().map(|(_, call)| call);
                rows.find(|call| call.name == listed.name)
            });
            let Some(call) = call else { continue };
            // Some say in words what they take.
            let arguments = listed.signature.split_once('(');
            let inner = arguments.map_or("", |(_, inner)| inner);
            let (mut depth, mut at, mut found) = (0, 0, BTreeSet::new());
            for c in inner.chars() {
                match c {
                    ')' if depth == 0 => break,
                    '(' | '[' | '⟨' => depth += 1,
                    ')' | ']' | '⟩' => depth -= 1,
                    ',' if depth == 0 => at += 1,
                    '→' | '↦' => {
                        found.insert(at);
                    }
                    _ => {}
                }
            }
            let places: BTreeSet<_> = call.functions().map(|(at, _)| at).collect();
            assert_eq!(places, found, "{}: {}", listed.name, listed.signature);
            let named = |at: &usize| matches!(listed.arguments[*at], "seed" | "initial");
            for at in 0..call.arity() {
                assert_eq!(call.order[at] == Start, named(&at), "{}", listed.name);
            }
        }
    }
}
