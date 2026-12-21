use super::*;
use crate::native_ssa::Type;

fn replay(
    source: &str,
    owned_cases: Option<&[(usize, usize)]>,
    inputs: &[(&str, Result<&str, &str>)],
    native: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let program = linked.scalar_plan().unwrap();
    let plan = program.scalar_plan();
    for (input, expected) in inputs {
        match plan.run_ordered(input, false, None, true, false) {
            Ok((value, warnings)) => {
                assert!(warnings.is_empty());
                assert_eq!(Ok(value.as_str()), *expected);
            }
            Err(error) => assert_eq!(error.operation.as_deref(), Some(expected.unwrap_err())),
        }
    }
    let snapshot = |checked: native_ssa::storage::StorageVerified<'_>, entry| {
        ((*checked.ssa()).clone(), entry, checked.contracts().clone())
    };
    let lowered = match owned_cases {
        Some(cases) => linked.with_native_owned_aggregates(cases, snapshot),
        None => linked.with_native_aggregates(snapshot),
    };
    let (module, entry, contracts) = lowered.unwrap_or_else(|error| panic!("{source}: {error:?}"));
    let verified = module.verify().unwrap();
    verified.verify_storage(&contracts).unwrap();
    let admitted = native_ssa::text::admitted(verified);
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/utf8_v1.rs");
    let first_host_failure = module
        .failure_sites
        .iter()
        .position(|site| site.class == FailureClass::HostAbort);
    let quotient_failure = module.failure_sites.iter().position(|site| {
        site.operation == "quotient" && site.message.as_deref() == Some("division by zero")
    });
    let tag_failure = module
        .failure_sites
        .iter()
        .position(|site| site.operation == "aggregate input");
    let fixture = format!(
        r#"
#![allow(dead_code)]
#[path={runtime:?}] mod runtime;
unsafe extern "C" {{ fn tessera_fn_{id}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}
fn invoke(a: &[u64], r: &mut [u64], f: &mut [u64]) -> u32 {{
    unsafe {{ tessera_fn_{id}(a.as_ptr(), r.as_mut_ptr(), f.as_mut_ptr()) }}
}}
fn borrowed(s: &str) -> [u64; 2] {{ [s.as_ptr() as u64, s.len() as u64] }}
fn own(s: &str) -> [u64; 2] {{
    let mut words = [0,0,99];
    let status = unsafe {{ runtime::nc_utf8_copy_v1(borrowed(s).as_ptr(), words.as_mut_ptr(), std::ptr::null_mut()) }};
    assert_eq!((status,words[2]),(0,0));
    [words[0],words[1]]
}}
fn release(words: &[u64]) {{
    unsafe {{ runtime::nc_utf8_release_v1(words.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()); }}
}}
fn check(words: &[u64], expected: &str) {{
    let text = unsafe {{ std::slice::from_raw_parts(words[0] as *const u8, words[1] as usize) }};
    assert_eq!(text, expected.as_bytes());
}}
const ALLOCATION: Option<u64> = {first_host_failure:?};
const QUOTIENT: Option<u64> = {quotient_failure:?};
const TAG: Option<u64> = {tag_failure:?};
fn main() {{
{native}
}}
"#,
        id = entry.0,
    );
    run_fixture(dir.path(), verified, &admitted, fixture);

    // Mutating a successful optional return to claim an input loan escapes
    // must be rejected by structural+storage verification before emission.
    if owned_cases.is_none()
        && module.functions[entry.0]
            .signature
            .results
            .contains(&Type::TEXT)
    {
        let mut unsafe_return = module.clone();
        let body = unsafe_return.functions[entry.0].body.as_mut().unwrap();
        let first_input = body.blocks[0].params[0];
        let first_text = module.functions[entry.0]
            .signature
            .results
            .iter()
            .position(|&ty| ty == Type::TEXT)
            .unwrap();
        let exit = body
            .blocks
            .iter_mut()
            .rev()
            .find_map(|block| match &mut block.exit.as_mut().unwrap().term {
                Terminator::Return(values) => Some(values),
                _ => None,
            })
            .unwrap();
        exit[first_text] = first_input;
        assert!(
            unsafe_return
                .verify()
                .unwrap()
                .verify_storage(&contracts)
                .is_err()
        );
    }
}

#[test]
fn aggregate_partial_move_reuses_the_owner_and_drops_the_rest() {
    replay(
        "\
f(row, n) : (String, String) × Int → ⟨kept: String ∥ score: Int⟩ ←
  ⟨kept: row.0 ∥ score: quotient(length(row.1), n)⟩
",
        Some(&[]),
        &[
            (r#"[["😀","aé"],2]"#, Ok("⟨kept: \"😀\", score: 1⟩")),
            (r#"[["😀","aé"],0]"#, Err("quotient")),
        ],
        r#"
let [a, an] = own("😀");
let [b, bn] = own("aé");
let mut out = [71; 5];
let mut failure = [91,92,93,94];
assert_eq!(invoke(&[a,an,b,bn,2], &mut out, &mut failure),0);
assert_eq!(out,[a,an,1,1,71]); // direct move, not a second allocation
assert_eq!(failure,[91,92,93,94]);
assert_eq!(runtime::accounting::counts(),(2,1));
check(&out,"😀");
release(&out);
assert_eq!(runtime::accounting::counts(),(2,2));

let [a, an] = own("😀");
let [b, bn] = own("aé");
out.fill(71);
assert_eq!(invoke(&[a,an,b,bn,0], &mut out, &mut failure),1);
assert_eq!(out,[71; 5]);
assert_eq!(failure,[QUOTIENT.unwrap(),0,0,94]);
assert_eq!(runtime::accounting::counts(),(4,4));
"#,
    );
}

#[test]
fn aggregate_destroys_only_the_input_alternative_with_owners() {
    let source = "\
f(value, n) : Option (String, String) × Int → Int ← match value
  None → 7
  Some((a,b)) → length(a) + quotient(length(b), n)
";
    replay(
        source,
        Some(&[(0, 1)]),
        &[
            (r#"[{"some":["😀","aé"]},1]"#, Ok("⟨result: 3⟩")),
            (r#"[{"some":["😀","aé"]},0]"#, Err("quotient")),
        ],
        r#"
for (divisor, status) in [(1,0),(0,1)] {
    let [a, an] = own("😀");
    let [b, bn] = own("aé");
    let before = runtime::accounting::counts();
    let mut out = [71,72];
    let mut f = [91,92,93,94];
    assert_eq!(invoke(&[1,a,an,b,bn,divisor],&mut out,&mut f),status);
    assert_eq!(runtime::accounting::counts(),(before.0,before.1+2));
    if status == 0 { assert_eq!((out,f),([3,72],[91,92,93,94])); }
    else { assert_eq!((out,f),([71,72],[QUOTIENT.unwrap(),0,0,94])); }
}
let [a,an] = own("already transferred");
let [b,bn] = own("even on tag rejection");
let before = runtime::accounting::counts();
let mut out = [71,72];
let mut f = [91,92,93,94];
assert_eq!(invoke(&[0,a,an,b,bn,1],&mut out,&mut f),1);
assert_eq!((out,f),([71,72],[TAG.unwrap(),0,0,94]));
assert_eq!(runtime::accounting::counts(),(before.0,before.1+2));
"#,
    );
    replay(
        source,
        Some(&[(0, 0)]),
        &[(r#"[null,0]"#, Ok("⟨result: 7⟩"))],
        r#"
let mut out = [71,72];
let mut f = [91,92,93,94];
assert_eq!(invoke(&[0,0,0,0,0,0],&mut out,&mut f),0);
assert_eq!((out,f),([7,72],[91,92,93,94]));
assert_eq!(runtime::accounting::counts(),(0,0));
assert_eq!(runtime::accounting::release_calls(),0);
"#,
    );
}

#[test]
fn aggregate_publishes_active_text_and_cleans_a_failed_second_copy() {
    replay(
        "f(a,b,enabled) : String × String × Bool → Option (String, String) ← \
         if enabled then Some((a,b)) else None\n",
        None,
        &[
            (
                r#"["😀","aé",true]"#,
                Ok("⟨result: Some((\"😀\", \"aé\"))⟩"),
            ),
            (r#"["😀","aé",false]"#, Ok("⟨result: None⟩")),
        ],
        r#"
let [a,an] = borrowed("😀");
let [b,bn] = borrowed("aé");
let mut out = [71;8];
let mut f = [91,92,93,94];
assert_eq!(invoke(&[a,an,b,bn,0],&mut out,&mut f),0);
assert_eq!(out,[0,0,0,0,0,0,0,71]);
assert_eq!(runtime::accounting::counts(),(0,0));
assert_eq!(runtime::accounting::release_calls(),0);
assert_eq!(invoke(&[a,an,b,bn,1],&mut out,&mut f),0);
assert_eq!((out[0],out[5],out[6],out[7]),(1,1,1,71));
assert_ne!(out[1],a);
assert_ne!(out[3],b);
check(&out[1..],"😀");
check(&out[3..],"aé");
release(&out[1..]);
release(&out[3..]);
assert_eq!(runtime::accounting::counts(),(2,2));

runtime::accounting::deny_after(1);
out.fill(71);
assert_eq!(invoke(&[a,an,b,bn,1],&mut out,&mut f),1);
assert_eq!(out,[71;8]);
assert_eq!(f,[ALLOCATION.unwrap(),0,0,94]);
assert_eq!(runtime::accounting::counts(),(3,3));
"#,
    );
}

#[test]
fn aggregate_moves_one_field_from_the_selected_owned_arm() {
    replay(
        "\
f(value, fallback) : Option (String, String) × String → String ← match value
  None → fallback
  Some((first,_)) → first
",
        Some(&[(0, 1)]),
        &[(
            r#"[{"some":["😀","é"]},"fallback"]"#,
            Ok("⟨result: \"😀\"⟩"),
        )],
        r#"
let [a,an] = own("😀");
let [b,bn] = own("é");
let [fallback,fn_] = own("fallback");
let mut out = [71;4];
let mut f = [91,92,93,94];
assert_eq!(invoke(&[1,a,an,b,bn,fallback,fn_],&mut out,&mut f),0);
assert_eq!(out,[a,an,1,71]);
assert_eq!(f,[91,92,93,94]);
assert_eq!(runtime::accounting::counts(),(3,2));
check(&out,"😀");
release(&out);
assert_eq!(runtime::accounting::counts(),(3,3));
"#,
    );
}

#[test]
fn aggregate_propagated_error_destroys_owned_fields_without_publishing_text() {
    replay(
        "\
f(row, gate) : (String, String) × Result Int Int → Result String Int ←
  n ← gate?
  if n > 0 then Ok(row.0) else Err(n)
",
        Some(&[]),
        &[
            (r#"[["😀","aé"],{"ok":1}]"#, Ok("⟨result: Ok(\"😀\")⟩")),
            (r#"[["😀","aé"],{"err":7}]"#, Ok("⟨result: Err(7)⟩")),
            (r#"[["😀","aé"],{"ok":0}]"#, Ok("⟨result: Err(0)⟩")),
        ],
        r#"
let [a,an] = own("😀");
let [b,bn] = own("aé");
let mut out = [71;6];
let mut f = [91,92,93,94];
assert_eq!(invoke(&[a,an,b,bn,1,0,7],&mut out,&mut f),0);
assert_eq!(out,[1,0,0,7,0,71]);
assert_eq!(f,[91,92,93,94]);
assert_eq!(runtime::accounting::counts(),(2,2));
let [a,an] = own("😀");
let [b,bn] = own("aé");
assert_eq!(invoke(&[a,an,b,bn,0,1,0],&mut out,&mut f),0);
assert_eq!(out,[0,a,an,0,1,71]);
assert_eq!(runtime::accounting::counts(),(4,3));
release(&out[1..]);
assert_eq!(runtime::accounting::counts(),(4,4));
let [a,an] = own("😀");
let [b,bn] = own("aé");
assert_eq!(invoke(&[a,an,b,bn,0,0,0],&mut out,&mut f),0);
assert_eq!(out,[1,0,0,0,0,71]);
assert_eq!(runtime::accounting::counts(),(6,6));
"#,
    );
}
