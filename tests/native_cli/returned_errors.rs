//! A returned `Err` ends a run with exit code 1, whatever the entry's name and
//! with or without effects: in `tessera run`, stock Rust, and both packaged
//! backends with the builtin and the default linker. An `Err` inside another
//! value is data.
use super::{Packaged, TESSERA, call, fs, rust_backend, success};
use std::{
    path::Path,
    process::{Command, Output},
};

/// The input, and either the result or the error's class and text.
type Run = (
    &'static str,
    Result<&'static str, (&'static str, &'static str)>,
);

/// Name, prelude, signature and body. Each program has the body twice, as
/// `main` and as `other`, and runs with and without a `print` before it.
const PROGRAMS: &[(&str, &str, &str, &str, &[Run])] = &[
    (
        "text",
        "",
        "(x) : Int → Result Int String",
        "if x > 0 then Err(f\"no {x}\") else Ok(x)",
        &[
            ("0", Ok("Ok(0)")),
            ("1", Err(("returned_error", "\"no 1\""))),
        ],
    ),
    (
        "variant",
        "type Bad ← Low(Int) | High\n",
        "(x) : Int → Result Unit Bad",
        "if x < 0 then Err(Low(x)) else if x > 9 then Err(High) else Ok(())",
        &[
            ("5", Ok("Ok(())")),
            ("-5", Err(("returned_error", "Low(-5)"))),
            ("10", Err(("returned_error", "High()"))),
        ],
    ),
    (
        // Granted no file, so the read is denied. Needs effects.
        "io-error",
        "use std.fs as fs\n",
        "(x) : Int → Result Int IOError",
        "if x = 0 then Ok(x) else Ok(length(fs.tryReadBytes(\"other\", x)?))",
        &[("0", Ok("Ok(0)")), ("1", Err(("host_operation", "Denied")))],
    ),
    (
        // Only the outer case decides.
        "result-in-result",
        "",
        "(x) : Int → Result (Result Int String) (Result Int String)",
        "if x = 0 then Ok(Ok(x)) else if x = 1 then Ok(Err(\"inner\")) else if x = 2 then Err(Ok(x)) else Err(Err(\"both\"))",
        &[
            ("0", Ok("Ok(Ok(0))")),
            ("1", Ok("Ok(Err(\"inner\"))")),
            ("2", Err(("returned_error", "Ok(2)"))),
            ("3", Err(("returned_error", "Err(\"both\")"))),
        ],
    ),
    (
        "in-option",
        "",
        "(x) : Int → Option (Result Int String)",
        "if x = 0 then None() else Some(Err(\"inner\"))",
        &[("0", Ok("None")), ("1", Ok("Some(Err(\"inner\"))"))],
    ),
    (
        "in-tuple",
        "",
        "(x) : Int → (Int, Result Int String)",
        "(x, Err(\"inner\"))",
        &[("1", Ok("(1, Err(\"inner\"))"))],
    ),
    (
        // The field has the name that a lone result is printed under.
        "in-record",
        "",
        "(x) : Int → ⟨result: Result Int String⟩",
        "⟨result: if x > 0 then Err(\"inner\") else Ok(x)⟩",
        &[("0", Ok("Ok(0)")), ("1", Ok("Err(\"inner\")"))],
    ),
    (
        "in-sequence",
        "",
        "(x) : Int → Seq (Result Int String)",
        "[Ok(x), Err(\"inner\")]",
        &[("1", Ok("[Ok(1), Err(\"inner\")]"))],
    ),
    (
        "in-case",
        "type Held ← Held(Result Int String)\n",
        "(x) : Int → Held",
        "Held(Err(f\"inner {x}\"))",
        &[("1", Ok("Held(Err(\"inner 1\"))"))],
    ),
];

pub fn verify(packaged: &Packaged) {
    let root = packaged.root().join("returned-errors");
    fs::create_dir(&root).unwrap();
    std::thread::scope(|scope| {
        for program in PROGRAMS {
            let files = program.1.contains("std.fs");
            for effects in [false, true].into_iter().filter(|&on| on || !files) {
                let root = &root;
                scope.spawn(move || check(packaged, root, program, effects));
            }
        }
    });
}

fn check(
    packaged: &Packaged,
    root: &Path,
    (name, prelude, signature, body, runs): &(&str, &str, &str, &str, &[Run]),
    effects: bool,
) {
    let (import, line, printed) = if effects {
        (
            "use std.io (printOrFail)\n",
            "  _ ← printOrFail(\"before\")\n",
            "before\n",
        )
    } else {
        ("", "", "")
    };
    let entry = |name| format!("{name}{signature} ←\n{line}  {body}\n");
    let file = format!("{name}-{effects}");
    let source = root.join(format!("{file}.tes"));
    let text = format!("{import}{prelude}{}{}", entry("main"), entry("other"));
    fs::write(&source, text).unwrap();
    let mut grants = Vec::from_iter(effects.then_some("--stdout"));
    grants.extend(prelude.contains("std.fs").then_some("--fs-root=."));
    for entry in ["main", "other"] {
        let mut ways = Vec::new();
        for backend in rust_backend::asked()
            .into_iter()
            .chain(["cranelift", "llvm"])
        {
            let linkers: &[&str] = match backend {
                "rust" => &[""],
                _ if packaged.tools(backend).is_none() => continue,
                _ => &["builtin", "auto"],
            };
            for linker in linkers {
                let binary = root.join(format!("{file}-{entry}-{backend}{linker}"));
                let mut command = if backend == "rust" {
                    let mut command = Command::new(TESSERA);
                    command
                        .args(["build", "--backend", "rust"])
                        .arg(&source)
                        .arg("-o")
                        .arg(&binary);
                    command
                } else {
                    let path = packaged.tools(backend).unwrap();
                    let mut command = packaged.build_with_cc(backend, &source, &binary, path);
                    command.args(["--linker", linker]);
                    command.args(effects.then_some("--native-effects"));
                    command
                };
                success(&command.args(["--only", entry]).output().unwrap());
                ways.push((format!("{backend} {linker}"), Some(binary)));
            }
        }
        ways.push(("run".into(), None));
        ways.push(("run --strict-opt".into(), None));
        for (input, expected) in *runs {
            for (way, binary) in &ways {
                let at = format!("{file} {entry} {input:?}, {way}");
                let start = |flags: &[&str]| {
                    let mut command = Command::new(binary.as_deref().unwrap_or(TESSERA.as_ref()));
                    if binary.is_none() {
                        command.arg("run").arg(&source).args(["-", "--only", entry]);
                        // Limits and `--strict-opt` share a path of their own.
                        let strict = way.ends_with("--strict-opt");
                        command.args(strict.then_some("--strict-opt"));
                    }
                    call(command.args(&grants).args(flags), root, input)
                };
                verify_run(&at, printed, expected, &start(&[]), &start(&["--json"]));
            }
        }
    }
}

fn verify_run(
    at: &str,
    printed: &str,
    expected: &Result<&str, (&str, &str)>,
    plain: &Output,
    json: &Output,
) {
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
    match expected {
        Ok(value) => {
            for output in [plain, json] {
                assert_eq!(output.status.code(), Some(0), "{at}: {output:?}");
                let shown = format!("{printed}⟨result: {value}⟩\n");
                assert_eq!(text(&output.stdout), shown, "{at}");
            }
        }
        Err((class, error)) => {
            for output in [plain, json] {
                assert_eq!(output.status.code(), Some(1), "{at}: {output:?}");
                assert_eq!(text(&output.stdout), printed, "{at}");
            }
            let message = format!("entry returned Err({error})");
            let stderr = text(&plain.stderr);
            assert!(stderr.trim_end().ends_with(&message), "{at}: {stderr}");
            let failure: serde_json::Value = serde_json::from_slice(&json.stderr).unwrap();
            assert_eq!(failure["class"], *class, "{at}");
            assert_eq!(failure["operation"], "result", "{at}");
            assert_eq!(failure["message"], message, "{at}");
        }
    }
}
