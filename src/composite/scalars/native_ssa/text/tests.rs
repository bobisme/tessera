use super::*;
use crate::native_ssa::Terminator;
use crate::{
    modules::Project,
    native_ssa::{self, llvm, storage::StorageProblem},
};
use std::{fmt::Write, fs, path::Path, process::Command};

mod aggregates;

fn run(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(in crate::composite) fn compare_int_results(source: &str, inputs: &[serde_json::Value]) {
    compare(source, inputs, false);
}

fn compare(source: &str, cases: &[serde_json::Value], check_text_output: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("entry.tes");
    fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let reference = linked.scalar_plan().unwrap();
    let (module, entry, contracts) = reference
        .scalar_plan()
        .lower_native_text(Some(&linked))
        .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    let verified = module.verify().unwrap();
    verified.verify_storage(&contracts).unwrap();
    let admitted = native_ssa::text::admitted(verified);
    assert!(!admitted.is_empty());
    assert!(llvm::emit(verified, &[]).is_err());

    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/utf8_v1.rs");
    let mut fixture = format!(
        "#![allow(dead_code)]\n#[path={runtime:?}] mod runtime;\n\
         unsafe extern \"C\" {{ fn tessera_fn_{}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}\n\
         fn invoke(args: &[u64], out: &mut [u64; 3], failure: &mut [u64; 4]) -> u32 {{\n\
             unsafe {{ tessera_fn_{}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}\n\
         }}\nfn main() {{\n",
        entry.0, entry.0
    );
    let failure_site = |op: &str| {
        module
            .failure_sites
            .iter()
            .position(|site| site.operation == op)
            .expect(op)
    };
    for (i, input) in cases.iter().enumerate() {
        let args = input.as_array().unwrap();
        writeln!(fixture, "{{ // case {i}\nlet mut args = Vec::<u64>::new();").unwrap();
        for (n, arg) in args.iter().enumerate() {
            if let Some(s) = arg.as_str() {
                writeln!(fixture, "let mut input{n}: Vec<u8> = vec!{:?}; args.extend([input{n}.as_ptr() as u64, input{n}.len() as u64]);", s.as_bytes()).unwrap();
            } else {
                writeln!(fixture, "args.push({}i64 as u64);", arg.as_i64().unwrap()).unwrap();
            }
        }
        fixture.push_str("let mut out = [71,72,73]; let mut failure = [91,92,93,94]; let before = runtime::accounting::counts();\n");
        match reference
            .scalar_plan()
            .run_ordered(&input.to_string(), false, None, true, false)
        {
            Ok((output, warnings)) => {
                assert!(warnings.is_empty());
                let value = output
                    .strip_prefix("⟨result: ")
                    .unwrap()
                    .strip_suffix('⟩')
                    .unwrap();
                fixture.push_str("assert_eq!(invoke(&args, &mut out, &mut failure), 0); assert_eq!(failure, [91,92,93,94]);\n");
                if check_text_output {
                    // Decode the interpreter's JSON-quoted text. Invalidate
                    // the input before reading the independent publication.
                    let expected: String =
                        args[0].as_str().unwrap().chars().skip(1).take(2).collect();
                    assert_eq!(value, format!("{expected:?}"));
                    let allocated = usize::from(!expected.is_empty());
                    writeln!(fixture,
                        "input0.fill(0xaa); assert_eq!(out[1], {}); assert_eq!(out[2], 73); \
                         let actual: &[u8] = if out[1] == 0 {{ &[] }} else {{ unsafe {{ std::slice::from_raw_parts(out[0] as *const u8, out[1] as usize) }} }}; \
                         assert_eq!(actual, &{:?}); \
                         assert_eq!(runtime::accounting::counts(), (before.0+{allocated}, before.1)); \
                         unsafe {{ runtime::nc_utf8_release_v1(out.as_ptr(),std::ptr::null_mut(),std::ptr::null_mut()); }} \
                         assert_eq!(runtime::accounting::counts(), (before.0+{allocated}, before.1+{allocated}));",
                        expected.len(), expected.as_bytes()).unwrap();
                } else {
                    let value: i64 = value.parse().unwrap();
                    writeln!(fixture, "assert_eq!(out, [{value}i64 as u64,72,73]); assert_eq!(runtime::accounting::counts(), before);").unwrap();
                }
            }
            Err(failure) => {
                let expected = linked.execution_failure(failure);
                let site = (0..module.failure_sites.len())
                    .find(|&site| verified.static_failure(SiteId(site)).as_ref() == Some(&expected))
                    .unwrap_or_else(|| panic!("{expected:?}\n{}", verified.dump(None)));
                writeln!(fixture, "assert_eq!(invoke(&args, &mut out, &mut failure), 1); assert_eq!(out, [71,72,73]); assert_eq!(failure, [{site},0,0,94]); assert_eq!(runtime::accounting::counts(), before);").unwrap();
            }
        }
        fixture.push_str("}\n");
    }
    if check_text_output {
        let allocation = module
            .failure_sites
            .iter()
            .position(|s| s.class == FailureClass::HostAbort)
            .unwrap();
        let invalid = failure_site("slice");
        writeln!(fixture, "{{ let input = [0xff_u8]; let args = [input.as_ptr() as u64,1]; let mut out = [71,72,73]; let mut f = [91,92,93,94]; \
            let before = runtime::accounting::counts(); assert_eq!(invoke(&args,&mut out,&mut f),1); \
            assert_eq!(out,[71,72,73]); assert_eq!(f,[{invalid},0,0,94]); assert_eq!(runtime::accounting::counts(),before); }}\
            {{ let input = \"abc\"; let mut out=[71,72,73]; let mut f=[91,92,93,94]; let before=runtime::accounting::counts(); let releases=runtime::accounting::release_calls(); \
            runtime::accounting::deny_next(); assert_eq!(invoke(&[input.as_ptr() as u64,3],&mut out,&mut f),1); \
            assert_eq!(out,[71,72,73]); assert_eq!(f,[{allocation},0,0,94]); assert_eq!(runtime::accounting::counts(),before); \
            assert_eq!(runtime::accounting::release_calls(), releases+1); }}").unwrap();
    }
    fixture.push_str("}\n");
    run_fixture(root, verified, &admitted, fixture);

    if check_text_output {
        let mut no_copy = module;
        let function = no_copy.functions[entry.0].body.as_mut().unwrap();
        let input = function.blocks[0].params[0];
        let exit = function
            .blocks
            .iter_mut()
            .find_map(|b| match &mut b.exit.as_mut().unwrap().term {
                Terminator::Return(values) => Some(values),
                _ => None,
            })
            .unwrap();
        exit[0] = input;
        assert!(matches!(
            no_copy
                .verify()
                .unwrap()
                .verify_storage(&contracts)
                .unwrap_err()
                .kind,
            StorageProblem::EscapingView(_)
        ));
    }
}

pub(in crate::composite::scalars::native_ssa) fn run_fixture(
    root: &Path,
    verified: crate::native_ssa::Verified<'_>,
    admitted: &[(&str, &Signature)],
    fixture: String,
) {
    fs::write(root.join("fixture.rs"), fixture).unwrap();
    let object = root.join("kernel.o");
    let execute = || {
        run(Command::new("rustc").current_dir(root).args([
            "--edition=2024",
            "--cfg",
            "test",
            "-C",
            "panic=abort",
            "-C",
            "link-arg=kernel.o",
            "fixture.rs",
            "-o",
            "fixture",
        ]));
        run(&mut Command::new(root.join("fixture")));
    };
    #[cfg(feature = "native-cranelift")]
    {
        if !admitted.is_empty() {
            assert!(native_ssa::clif::emit(verified, &[]).is_err());
        }
        fs::write(&object, native_ssa::clif::emit(verified, admitted).unwrap()).unwrap();
        execute();
    }
    let clang = match llvm::toolchain::Clang::discover() {
        Ok(clang) => clang,
        Err(llvm::toolchain::Error::Launch { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            eprintln!("skipping LLVM fixture objects: clang-23 is unavailable");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let ir = root.join("kernel.ll");
    fs::write(&ir, llvm::emit(verified, admitted).unwrap()).unwrap();
    for level in [
        llvm::toolchain::Optimization::O0,
        llvm::toolchain::Optimization::O3,
    ] {
        clang.compile_object(&ir, &object, level).unwrap();
        execute();
    }
}

#[test]
fn source_length_and_split_count() {
    use serde_json::json;
    compare(
        "main(text) : String → Int ← length(text)\n",
        &[json!([""]), json!(["a\u{301}\0😀"]), json!(["\0"])],
        false,
    );
    compare(
        "use std.text (split)\nmain(text, sep) : String × String → Int ←\n  match split(text, sep)\n    Ok(fields) → length(fields)\n    Err(_) → -1\n",
        &[
            json!(["", ""]),
            json!(["", ","]),
            json!([",x,,", ","]),
            json!(["aaa", "aa"]),
            json!(["a\0😀\0", "\0"]),
            json!(["😀😀e\u{301}", "😀"]),
            json!(["😀\0e\u{301}", ""]),
        ],
        false,
    );
}

#[test]
fn lower_intermediate_has_verified_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(
        &path,
        "use std.text (lower)\nmain(text) : String → Int ← length(lower(text))\n",
    )
    .unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let (module, _, contracts) = plan.scalar_plan().lower_native_text(Some(&linked)).unwrap();
    let verified = module.verify().unwrap();
    verified.verify_storage(&contracts).unwrap();
    let names = native_ssa::text::admitted(verified)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    assert!(names.contains(&"nc_unicode_lower_v1"), "{names:?}");
    assert!(names.contains(&"nc_utf8_release_v1"), "{names:?}");
    let dump = verified.dump(None);
    assert!(dump.contains("nc_utf8_release_v1"), "{dump}");
}

#[test]
fn collection_boundary_unicode_split_count_inventory() {
    use serde_json::json;
    // The count is the only supported consumer of split's sequence today.
    // `compare` checks the production interpreter, storage verification and
    // both emitted object backends; it does not claim a general Seq adapter.
    compare_int_results(
        "use std.text (split)\nmain(text, sep) : String × String → Int ←\n  match split(text, sep)\n    Ok(fields) → length(fields)\n    Err(_) → -1\n",
        &[
            json!(["", ","]),
            json!(["a,,b,", ","]),
            json!(["e\u{301}é", "é"]),
            json!(["Σςσ", "σ"]),
            json!(["猫\0猫", "\0"]),
            json!(["x", ""]),
        ],
    );
}

#[test]
fn source_slices_match_options_and_copy_owned_results() {
    use serde_json::json;
    compare(
        "main(text) : String → String ← slice(1, 3, text)\n",
        &[json!(["a😀\0é"]), json!(["x"]), json!(["abc"])],
        true,
    );
    compare(
        "use std.text (sliceBytes)\nmain(text, start, end) : String × Int × Int → Int ←\n  match sliceBytes(text, start, end)\n    Ok(part) → length(part)\n    Err(_) → -1\n",
        &[
            json!(["a😀\0", 1, 6]),
            json!(["a😀\0", 2, 6]),
            json!(["a😀\0", 1, 3]),
            json!(["a😀\0", 6, 6]),
            json!(["a😀\0", -1, 6]),
            json!(["a😀\0", 6, 1]),
            json!(["", 0, 0]),
        ],
        false,
    );
}
