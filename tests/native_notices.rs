//! The notices for what native programs contain (bn-5jqo4). They are made here,
//! offline, from the license files of the crates that Cargo links into each
//! launcher, and from the list that the Rust toolchain has of its own crates.
//! After a change of the launchers' crates, write them again with
//! `TESSERA_WRITE_NOTICES=1 cargo nextest run --test native_notices`.
#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "../runtime/native_cpu/build_launcher.rs"]
#[allow(dead_code)]
mod build_launcher;

use build_launcher::{LAUNCHERS, TARGET, cargo};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

const NOTICES: &str = "runtime/native_cpu/NOTICES.txt";

/// Licenses that a crate in a launcher may have, the preferred one first. They
/// ask for no more than their text in a copy, and BSD-3-Clause also that nobody
/// uses the names of the authors to advertise. Read a new one before adding it:
/// it applies to every program that someone builds with Tessera.
const ALLOWED: &[&str] = &[
    "MIT",
    "MIT-0",
    "BSD-3-Clause",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "CC0-1.0",
];

/// Libraries of the toolchain whose text is in `notices_fixed.txt`.
const FIXED: &[&str] = &[
    "alloc",
    "compiler_builtins",
    "core",
    "panic_abort",
    "panic_unwind",
    "rustc_std_workspace_alloc",
    "rustc_std_workspace_core",
    "rustc_std_workspace_std",
    "std",
    "std_detect",
    "unwind",
];

/// Libraries of the toolchain that its own page about licenses leaves out, seen
/// in Rust 1.100.1. Their texts are in `notices_fixed.txt` too, from the crates.
const LEFT_OUT: &[&str] = &["addr2line", "adler2", "miniz_oxide", "object"];

/// Libraries of the toolchain that `std` does not use: for tests, macros and
/// profiles, and `sysroot`, which is empty.
const UNUSED: &[&str] = &[
    "getopts",
    "proc_macro",
    "profiler_builtins",
    "rustc_literal_escaper",
    "sysroot",
    "test",
];

/// The license whose text this is. `None` for a short remark, such as a list of
/// holders, which is always included.
fn license_of(text: &str) -> Result<Option<&'static str>, String> {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let known = [
        (
            "LLVM Exceptions to the Apache 2.0",
            "Apache-2.0 WITH LLVM-exception",
        ),
        ("Apache License Version 2.0, January 2004", "Apache-2.0"),
        ("UNICODE LICENSE V3", "Unicode-3.0"),
        (
            "UNICODE, INC. LICENSE AGREEMENT - DATA FILES",
            "Unicode-DFS-2016",
        ),
        ("CC0 1.0 Universal", "CC0-1.0"),
        (
            "Neither the name of the copyright holder nor",
            "BSD-3-Clause",
        ),
        (
            "free and unencumbered software released into the public",
            "Unlicense",
        ),
        (
            "The above copyright notice and this permission notice shall be",
            "MIT",
        ),
        (
            "Permission is hereby granted, free of charge, to any person",
            "MIT-0",
        ),
    ];
    match known.iter().find(|(part, _)| words.contains(part)) {
        Some((_, license)) => Ok(Some(license)),
        None if text.len() < 2000 => Ok(None),
        None => Err("a license file with a text that this test does not know".into()),
    }
}

/// What to include of a crate, from its license field and its license files.
fn chosen(field: &str, files: &[String]) -> Result<(String, Vec<String>), String> {
    // In `(MIT OR Apache-2.0) AND Unicode-3.0`, every part of the AND has to be met,
    // so each needs an allowed license and its text. Of an OR, one choice is enough.
    let parts = field.split(" AND ").map(|part| {
        let part = part
            .strip_prefix('(')
            .and_then(|it| it.strip_suffix(')'))
            .unwrap_or(part);
        part.split(" OR ").flat_map(|it| it.split('/')).collect()
    });
    let parts: Vec<Vec<_>> = parts.collect();
    let licenses = parts.iter().map(|offered| {
        let license = ALLOWED.iter().find(|license| offered.contains(license));
        license.ok_or_else(|| format!("its license {field:?} offers none of {ALLOWED:?}"))
    });
    let licenses = licenses.collect::<Result<Vec<_>, _>>()?;
    let mut texts = Vec::new();
    let mut found = BTreeSet::new();
    for file in files {
        match license_of(file)? {
            Some(it) if licenses.contains(&&it) => {
                found.insert(it);
            }
            Some(it) if parts.iter().any(|offered| offered.contains(&it)) => continue,
            // For a part of the crate, such as tables made from Unicode data.
            Some(it) if ALLOWED.contains(&it) => {}
            Some(it) => return Err(format!("a part of it is under {it}, which is not allowed")),
            None => {}
        }
        texts.push(file.clone());
    }
    if let Some(license) = licenses.iter().find(|license| !found.contains(**license)) {
        return Err(format!(
            "it has no file with the text of its license {license}"
        ));
    }
    let names: Vec<_> = licenses.into_iter().copied().collect();
    Ok((names.join(" AND "), texts))
}

struct Crate {
    name: String,
    license: String,
    /// The launchers that link it.
    launchers: BTreeSet<usize>,
    texts: Vec<String>,
}

fn tidy(text: &str) -> String {
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// License files in a crate, also in folders, such as those beside tables.
fn license_files(folder: &Path, files: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
        let starts = [
            "license",
            "licence",
            "copying",
            "copyright",
            "notice",
            "unlicense",
        ];
        if path.is_dir() {
            if !["target", "tests", "benches", "examples"].contains(&&*name) {
                license_files(&path, files);
            }
        } else if starts.iter().any(|start| name.starts_with(start)) && !name.ends_with(".rs") {
            files.push(tidy(&fs::read_to_string(&path).unwrap()));
        }
    }
}

/// The crates that Cargo links into the launchers, without macros and build
/// scripts. The linker drops the unused parts of some, which does not matter here.
fn linked() -> Result<Vec<Crate>, String> {
    let mut crates = BTreeMap::<(String, String), Crate>::new();
    for (index, launcher) in LAUNCHERS.iter().enumerate() {
        let mut command = Command::new(cargo());
        command
            .args(["metadata", "--offline", "--locked", "--format-version=1"])
            .args(["--manifest-path", "runtime/native_cpu/Cargo.toml"])
            .args(["--filter-platform", TARGET]);
        if let Some(feature) = launcher.feature {
            command.args(["--features", feature]);
        }
        let output = command.output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{said}");
        let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
        let by_id = |list: &Value| -> BTreeMap<String, Value> {
            let list = list.as_array().unwrap().iter();
            list.map(|it| (it["id"].as_str().unwrap().to_owned(), it.clone()))
                .collect()
        };
        let packages = by_id(&metadata["packages"]);
        let nodes = by_id(&metadata["resolve"]["nodes"]);
        let root = metadata["resolve"]["root"].as_str().unwrap();
        let (mut todo, mut seen) = (vec![root.to_owned()], BTreeSet::new());
        while let Some(id) = todo.pop() {
            let package = &packages[&id];
            let targets = package["targets"].as_array().unwrap();
            let is_macro = |target: &Value| target["kind"][0] == "proc-macro";
            if targets.iter().any(is_macro) || !seen.insert(id.clone()) {
                continue;
            }
            for dependency in nodes[&id]["deps"].as_array().unwrap() {
                let kinds = dependency["dep_kinds"].as_array().unwrap();
                if kinds.iter().any(|kind| kind["kind"].is_null()) {
                    todo.push(dependency["pkg"].as_str().unwrap().to_owned());
                }
            }
            // The launcher and the evaluator are Tessera's own, from no registry.
            if id == root || package["source"].is_null() {
                continue;
            }
            let text = |key: &str| package[key].as_str().unwrap_or_default().to_owned();
            let key = (text("name"), text("version"));
            let name = format!("{} {}", key.0, key.1);
            if !crates.contains_key(&key) {
                let mut files = Vec::new();
                let manifest = text("manifest_path");
                license_files(Path::new(&manifest).parent().unwrap(), &mut files);
                let (license, texts) =
                    chosen(&text("license"), &files).map_err(|why| format!("{name}: {why}"))?;
                let launchers = BTreeSet::new();
                crates.insert(
                    key.clone(),
                    Crate {
                        name,
                        license,
                        launchers,
                        texts,
                    },
                );
            }
            crates.get_mut(&key).unwrap().launchers.insert(index);
        }
    }
    Ok(crates.into_values().collect())
}

/// The names of the toolchain's own libraries for the target.
fn toolchain_libraries(sysroot: &Path) -> BTreeSet<String> {
    let folder = sysroot.join("lib/rustlib").join(TARGET).join("lib");
    fs::read_dir(folder)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let name = name.strip_prefix("lib")?.strip_suffix(".rlib")?;
            Some(name.rsplit_once('-')?.0.to_owned())
        })
        .collect()
}

/// The crates that `std` links, from the page about them in the toolchain. The
/// page has several versions of some and does not say which one is linked, so
/// they are all used.
fn toolchain_crates(sysroot: &Path) -> Result<Vec<Crate>, String> {
    let page = sysroot.join("share/doc/rust/COPYRIGHT-library.html");
    let page = fs::read_to_string(&page).map_err(|e| format!("{}: {e}", page.display()))?;
    let plain = |text: &str| {
        let text = [
            ("&#34;", "\""),
            ("&#39;", "'"),
            ("&#60;", "<"),
            ("&#62;", ">"),
        ]
        .iter()
        .fold(text.to_owned(), |text, (from, to)| text.replace(from, to));
        tidy(&text.replace("&#38;", "&"))
    };
    let mut crates = Vec::new();
    for name in toolchain_libraries(sysroot) {
        if [FIXED, UNUSED, LEFT_OUT].concat().contains(&&*name) {
            continue;
        }
        let mut found: Option<Crate> = None;
        for entry in page.split("<h3>📦 ").skip(1) {
            let (title, entry) = entry.split_once("</h3>").unwrap();
            // `name-version`, where the version begins with the first digit after a `-`.
            let at = title
                .match_indices('-')
                .find(|(at, _)| title[at + 1..].starts_with(|c: char| c.is_ascii_digit()));
            if at.is_none_or(|(at, _)| title[..at].replace('-', "_") != name) {
                continue;
            }
            let field = entry.split_once("License:</b> ").unwrap().1;
            let field = field.split_once("</p>").unwrap().0;
            let files: Vec<_> = entry
                .split("<pre>")
                .skip(1)
                .map(|file| plain(file.split_once("</pre>").unwrap().0))
                .collect();
            let (license, texts) =
                chosen(field, &files).map_err(|why| format!("{title}: {why}"))?;
            let it = found.get_or_insert_with(|| Crate {
                name: name.clone(),
                license,
                launchers: (0..LAUNCHERS.len()).collect(),
                texts: Vec::new(),
            });
            for text in texts {
                if !it.texts.contains(&text) {
                    it.texts.push(text);
                }
            }
        }
        crates.push(found.ok_or(format!(
            "{name}: a library of the toolchain without a notice"
        ))?);
    }
    Ok(crates)
}

fn sysroot() -> std::path::PathBuf {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn index(crates: &[Crate]) -> String {
    let mut index = String::new();
    for it in crates {
        index += &format!("* {} ({}", it.name, it.license);
        if it.launchers.len() < LAUNCHERS.len() {
            let names = it.launchers.iter().map(|&index| LAUNCHERS[index].component);
            index += &format!("; only in {}", names.collect::<Vec<_>>().join(", "));
        }
        index += ")\n";
    }
    index
}

/// Each text once, after the names of the crates that have it.
fn texts(crates: &[Crate]) -> String {
    let mut texts: Vec<(&str, Vec<&str>)> = Vec::new();
    for it in crates {
        for text in &it.texts {
            match texts.iter_mut().find(|(known, _)| known == text) {
                Some((_, names)) => names.push(&it.name),
                None => texts.push((text, vec![&it.name])),
            }
        }
    }
    let rule = "=".repeat(78);
    let mut out = String::new();
    for (text, names) in texts {
        let mut title = String::new();
        let mut width = 0;
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                title.push(',');
                let wraps = width + name.len() + 3 > 78;
                title.push(if wraps { '\n' } else { ' ' });
                width = if wraps { 0 } else { width + 2 };
            }
            title += name;
            width += name.len();
        }
        out += &format!("{rule}\n{title}\n{rule}\n\n{text}\n\n");
    }
    out
}

const TOOLCHAIN: &str = "Crates inside the Rust standard library";

/// The whole file, except for what depends on the version of the toolchain.
fn notices(crates: &[Crate]) -> String {
    let fixed = fs::read_to_string("runtime/native_cpu/notices_fixed.txt").unwrap();
    format!(
        "A native program from `tessera build` contains a part of Tessera's runtime, and
with it parts of the software below. These are its notices. They do not state a
license for Tessera.

Where a crate can be used under one of several licenses, the one named here was
chosen. The parts of the standard library and of the C toolchain are in every
program.

{}
{}{fixed}\n",
        index(crates),
        texts(crates),
    )
}

/// Run on every change: a crate without a notice, or under a license that is not
/// on the list, stops here.
#[test]
fn every_linked_crate_has_its_notice() {
    let crates = linked().unwrap_or_else(|why| panic!("{why}"));
    assert!(crates.len() > 30, "found only {} crates", crates.len());
    let sysroot = sysroot();
    let inner = toolchain_crates(&sysroot);
    let made = notices(&crates);
    if std::env::var_os("TESSERA_WRITE_NOTICES").is_some() {
        let inner = inner.unwrap_or_else(|why| panic!("{why}"));
        let rule = "=".repeat(78);
        let list = index(&inner);
        let end = format!("{rule}\n{TOOLCHAIN}\n{rule}\n\n{list}\n{}", texts(&inner));
        fs::write(NOTICES, format!("{made}{}\n", end.trim_end())).unwrap();
        return;
    }
    let current = fs::read_to_string(NOTICES).unwrap();
    if !current.starts_with(&made) {
        let at = made
            .lines()
            .zip(current.lines())
            .find(|(made, current)| made != current);
        panic!(
            "{NOTICES} is not what the crates of the launchers need: {at:?}. Write it again with \
             TESSERA_WRITE_NOTICES=1 cargo nextest run --test native_notices"
        );
    }
    for name in LEFT_OUT {
        assert!(current.contains(&format!("\n* {name} (")), "{name}");
    }
    // Another toolchain may have other versions, but nothing without a notice.
    match inner {
        Ok(inner) => {
            for it in inner {
                assert!(
                    current.contains(&format!("\n* {} (", it.name)),
                    "{}",
                    it.name
                );
                for text in &it.texts {
                    assert!(current.contains(text), "{}: its text is missing", it.name);
                }
            }
        }
        // Rust from a distribution may lack the page. The names must be known.
        Err(why)
            if !sysroot
                .join("share/doc/rust/COPYRIGHT-library.html")
                .exists() =>
        {
            eprintln!("only the names were compared: {why}");
            for name in toolchain_libraries(&sysroot) {
                let known = FIXED.contains(&&*name) || UNUSED.contains(&&*name);
                assert!(
                    known || current.contains(&format!("\n* {name} (")),
                    "{name}"
                );
            }
        }
        Err(why) => panic!("{why}"),
    }
}

#[test]
fn a_license_that_is_not_allowed_is_refused() {
    let mit = "Permission is hereby granted, free of charge, to any person …\n\
               The above copyright notice and this permission notice shall be included"
        .to_owned();
    let apache = "Apache License\nVersion 2.0, January 2004".to_owned();
    let unicode = "UNICODE LICENSE V3".to_owned();
    let holders = "Copyright Mozilla Foundation".to_owned();
    let all = [
        apache.clone(),
        holders.clone(),
        mit.clone(),
        unicode.clone(),
    ];

    // The text for the other choice is left out. Everything else stays.
    let kept = vec![holders, mit.clone(), unicode];
    for (field, license) in [
        ("MIT OR Apache-2.0", "MIT"),
        ("Apache-2.0/MIT", "MIT"),
        ("(MIT OR Apache-2.0) AND Unicode-3.0", "MIT AND Unicode-3.0"),
    ] {
        assert_eq!(chosen(field, &all), Ok((license.into(), kept.clone())));
    }

    for (field, files, why) in [
        ("GPL-3.0-only", vec![mit.clone()], "offers none"),
        ("MPL-2.0", vec![mit.clone()], "offers none"),
        // Every part of an AND has to be met: each has to be on the allowed list, with
        // its text in the file. For a part with OR, one choice is enough.
        (
            "MIT AND Unicode-3.0",
            vec![mit.clone()],
            "no file with the text of its license Unicode-3.0",
        ),
        ("MIT AND GPL-3.0-only", vec![mit.clone()], "offers none"),
        (
            "MIT AND (Zlib OR Apache-2.0)",
            vec![mit.clone()],
            "offers none",
        ),
        ("", vec![mit.clone()], "offers none"),
        ("MIT", vec![], "no file with the text"),
        (
            "MIT OR Apache-2.0",
            vec![apache.clone()],
            "no file with the text",
        ),
        (
            "MIT",
            vec![mit.clone(), apache],
            "a part of it is under Apache-2.0",
        ),
        ("MIT", vec![mit, "x".repeat(3000)], "does not know"),
    ] {
        let error = chosen(field, &files).unwrap_err();
        assert!(error.contains(why), "{field}: {error}");
    }
}

#[test]
fn tessera_prints_the_notices() {
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command.args(args).output().unwrap()
    };
    let output = run(&["notices"]);
    assert!(output.status.success());
    assert_eq!(output.stdout, fs::read(NOTICES).unwrap());
    assert!(!run(&["notices", "extra"]).status.success());
    let help = run(&["--help"]);
    let help = [help.stdout, help.stderr].concat();
    assert!(String::from_utf8_lossy(&help).contains("tessera notices"));
}
