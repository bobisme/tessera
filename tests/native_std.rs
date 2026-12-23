//! Every public function of five std modules in packaged Cranelift and LLVM
//! builds: either a program here compares it with the interpreter, or its
//! refusal is pinned with the bone that will lift it (bn-2khyj).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, diagnostic, each, limited, text};
use serde_json::json;
use std::{collections::BTreeSet, fmt::Write, fs, path::Path, process::Command};
use tessera::modules::Project;

const URLS: &[&str] = &[
    r#"["http://u@h.x:80/p%20q?a=1&b=2#f"]"#,
    r#"["a=%zz&é&b="]"#,
    r#"["//[::1]:8/a%2Fb"]"#,
];
const JSON: &[&str] = &[
    r#"["{\"a\":[1,2.5,null,true,\"é\"]}"]"#,
    r#"["12.5"]"#,
    r#"["7"]"#,
    r#"["[1,"]"#,
];

/// A program is named after its module, and calls each function as `module.name(…)` and returns its result.
const COMPARED: [(&str, &str, &[&str]); 9] = [
    (
        "text",
        include_str!("fixtures/native-std/text.tes"),
        &[
            r#"["aéb,b a\nc","b","12",7]"#,
            r#"["Σ","","ff",0]"#,
            r#"["ab","ab","-9e3",65]"#,
            r#"["\t 42\u2003","\t","x",233]"#,
        ],
    ),
    (
        "bytes",
        include_str!("fixtures/native-std/bytes.tes"),
        &[
            r#"[[255,128,1,2,3,127,128,254],"ff",77]"#,
            r#"[[97,98],"b",32767]"#,
            r#"[[],"",0]"#,
            r#"[[200,1],"",258]"#,
        ],
    ),
    ("url", include_str!("fixtures/native-std/url.tes"), URLS),
    (
        "url-codes",
        include_str!("fixtures/native-std/url-codes.tes"),
        URLS,
    ),
    (
        "json-bytes",
        include_str!("fixtures/native-std/json-bytes.tes"),
        JSON,
    ),
    (
        "json-chunks",
        include_str!("fixtures/native-std/json-chunks.tes"),
        JSON,
    ),
    (
        "json-numbers",
        include_str!("fixtures/native-std/json-numbers.tes"),
        JSON,
    ),
    (
        "json-parts",
        include_str!("fixtures/native-std/json-parts.tes"),
        JSON,
    ),
    (
        "stats",
        include_str!("fixtures/native-std/stats.tes"),
        &[
            "[[1.5,2,4],[1.5,2,4],[1,2,4],0.25]",
            "[[7],[1,-1],[5,3,9,1],1]",
        ],
    ),
];

struct Refusal {
    function: &'static str,
    /// Parameters with their types, the result type and an input.
    entry: (&'static str, &'static str, &'static str),
    call: &'static str,
    operation: &'static str,
    message: &'static str,
    bone: &'static str,
}

const fn unicode(
    function: &'static str,
    entry: (&'static str, &'static str, &'static str),
    call: &'static str,
    operation: &'static str,
) -> Refusal {
    Refusal {
        function,
        entry,
        call,
        operation,
        message: "operation is outside the native scalar subset",
        bone: "bn-72zt2",
    }
}

const fn spread(function: &'static str, call: &'static str) -> Refusal {
    Refusal {
        function,
        entry: ("x: Seq Int", "Real", "[[1,2,4]]"),
        call,
        operation: "subtract",
        message: "converts an Int to Real only if",
        bone: "bn-264m9",
    }
}

const STRING: (&str, &str, &str) = ("x: String", "String", r#"["aé"]"#);
const RUNE: (&str, &str, &str) = ("x: Rune", "Bool", r#"["a"]"#);

/// When one of these builds, move it to a program above.
const REFUSED: [Refusal; 10] = [
    unicode("text.upper", STRING, "text.upper(x)", "unicodeUpper"),
    unicode(
        "text.normalize",
        STRING,
        "text.normalize(x, text.NFC)",
        "unicodeNormalize",
    ),
    unicode(
        "text.graphemes",
        ("x: String", "Seq String", r#"["aé"]"#),
        "text.graphemes(x)",
        "graphemes",
    ),
    unicode(
        "text.graphemeOffsets",
        ("x: String", "Seq Int", r#"["aé"]"#),
        "text.graphemeOffsets(x)",
        "unicodeGraphemeOffsets",
    ),
    unicode("text.isLetter", RUNE, "text.isLetter(x)", "unicodeIs"),
    unicode("text.isUpper", RUNE, "text.isUpper(x)", "unicodeIs"),
    unicode("text.isLower", RUNE, "text.isLower(x)", "unicodeIs"),
    unicode("text.isSpace", RUNE, "text.isSpace(x)", "unicodeIs"),
    // Real data builds, and is compared above.
    spread("stats.variance", "stats.variance(x)"),
    spread("stats.stddev", "stats.stddev(x)"),
];

/// `countUtf8Words` needs a file, so `native_cli/word_counts.rs` compares it.
/// Each part of that test is a text that must stay where it is.
const COUNT_WORDS: (&str, &[(&str, &str)]) = (
    "text.countUtf8Words",
    &[
        (
            include_str!("fixtures/tasks/native-word-counts.tes"),
            "countUtf8Words(limits, chunks)",
        ),
        (
            include_str!("native_cli/word_counts.rs"),
            "fixtures/tasks/native-word-counts.tes",
        ),
        (include_str!("native_cli.rs"), "word_counts::limits("),
        (include_str!("native_cli.rs"), "\n    word_count_limits,\n"),
    ],
);

/// What a module exports under a lowercase name, re-exports too. Types and
/// their constructors have uppercase names.
fn functions(module: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.tes");
    let source = format!("use std.{module} as {module}\nmain(x) : Int → Int ← x\n");
    fs::write(&main, source).unwrap();
    let project = Project::load(&main).unwrap();
    let entry = &project.files[&project.workspace.entry];
    project.files[&entry.bindings[module].target.module]
        .bindings
        .iter()
        .filter(|(name, binding)| {
            binding.public
                && binding.target.definition.is_some()
                && name.starts_with(char::is_lowercase)
        })
        .map(|(name, _)| format!("{module}.{name}"))
        .collect()
}

#[test]
fn every_public_function_is_compared_or_refused_by_name() {
    let mut known: BTreeSet<_> = REFUSED.iter().map(|refusal| refusal.function).collect();
    let (elsewhere, parts) = COUNT_WORDS;
    for (file, part) in parts {
        assert!(file.contains(part), "{elsewhere} lost its test: {part}");
    }
    known.insert(elsewhere);
    let mut missing = Vec::new();
    for (program, ..) in COMPARED {
        assert!(
            MODULES.contains(&module_of(program)),
            "no test runs {program}"
        );
    }
    for module in MODULES {
        let names = functions(module);
        // `graphemes` and `encodeUtf8` are re-exports.
        for (from, name) in [("text", "text.graphemes"), ("bytes", "bytes.encodeUtf8")] {
            assert!(from != *module || names.iter().any(|found| found == name));
        }
        let calls = |name: &str| {
            let call = format!("{name}(");
            COMPARED.iter().any(|(_, source, _)| source.contains(&call))
        };
        let absent = |name: &String| !calls(name) && !known.contains(name.as_str());
        missing.extend(names.into_iter().filter(absent));
    }
    assert!(
        missing.is_empty(),
        "call these in tests/fixtures/native-std, or pin their refusal with a bone: {missing:?}"
    );
}

/// One test for each module, because stock builds take most of the time.
macro_rules! modules {
    ($($module:ident)*) => {
        const MODULES: &[&str] = &[$(stringify!($module)),*];

        mod public_functions_match_the_interpreter {
            $(#[test]
            fn $module() {
                super::compare(stringify!($module));
            })*
        }
    };
}
modules!(text bytes url json stats);

fn module_of(program: &str) -> &str {
    program.split('-').next().unwrap()
}

fn compare(module: &str) {
    let packaged = Packaged::new();
    let programs = COMPARED.iter().filter(|entry| module_of(entry.0) == module);
    let programs: Vec<_> = programs.collect();
    assert!(!programs.is_empty());
    each(&programs, |&&(name, source, inputs)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        for run in packaged.compare(&program, &inputs) {
            // Any other failure would hide the results of the program.
            let returned = || diagnostic(&run)["class"] == "returned_error";
            assert!(run.status.success() || returned(), "{name}: {run:?}");
        }
    });
}

#[test]
fn refused_functions_name_their_operation() {
    let packaged = Packaged::new();
    each(&REFUSED, |refusal| {
        let (parameter, result, input) = refusal.entry;
        let (module, name) = refusal.function.split_once('.').unwrap();
        eprintln!("{}: {}", refusal.function, refusal.bone);
        let source = format!(
            "use std.{module} as {module}\nmain({parameter}) → {result} ← {}\n",
            refusal.call
        );
        let expected = (refusal.operation, refusal.message);
        packaged.refuses(&packaged.program(name, &source), ("", input), expected);
    });
}

/// The runtime has its own table of white space and its own crate for case
/// mapping, so compare both for all characters.
#[test]
fn every_character_has_the_same_case_and_white_space() {
    let mut alone = String::new();
    let mut near = String::new();
    for rune in '\0'..=char::MAX {
        alone.push(rune);
        // The last Σ of a word becomes ς. The two say whether a character
        // counts as a letter with case, is skipped, or ends the word.
        write!(near, "{rune}Σ aΣ{rune}a ").unwrap();
    }
    let source = "use std.text as text
main(alone, near) : String × String → (String, Seq String, Seq Rune) ←
  (text.lower(near), text.words(near), filter(r ↦ text.trim(text.fromRunes([r])) = \"\", text.toRunes(alone)))
";
    let packaged = Packaged::new();
    let program = packaged.program("characters", source);
    let input = json!([alone, near]).to_string();
    let output = |command: &mut Command| {
        let output = call(command, &input);
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout).to_owned()
    };
    let mut interpreter = limited(Path::new(env!("CARGO_BIN_EXE_tessera")));
    let expected = output(interpreter.arg("run").arg(&program.source).arg("-"));
    // Stock Rust uses the crates of the interpreter.
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let actual = output(&mut limited(&binary));
        // The results have megabytes, so show where they part.
        let mut pairs = actual.split(' ').zip(expected.split(' ')).enumerate();
        let first = pairs.find(|(_, (actual, expected))| actual != expected);
        assert_eq!(first, None, "{backend}");
        assert_eq!(actual.len(), expected.len(), "{backend}");
    }
}
