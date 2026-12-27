# Deliberate faults in diff 3a of bn-ox7c5. Each must be caught, after a run without one passes.
import os, subprocess, sys
WS = "second-run-3"
os.chdir("/home/bob/src/tessera/.maw/workspaces/" + WS)
L, O, D = "runtime/native_cpu/launcher_second_run.rs", "src/native_ssa/launcher/object.rs", "src/native_build/large_ints.rs"
V = "runtime/native_cpu/launcher_v1.rs"
FAULTS = [
    ("the second run never starts", L, "    if !at_the_limit(rejection) {", "    if at_the_limit(rejection) {"),
    ("--dims are lost", L, "Input { text, dims }", "Input { text, dims: \"\" }"),
    ("no newline", L, "                output.push('\\n');\n", ""),
    ("keys are not sorted", L, "serde_json::json!(failure).to_string()", "serde_json::to_string(&failure).unwrap()"),
    ("another function of the runtime", L, "    let distance = stored().0.get(at)?;", "    let distance = stored().0.get((at + 1) % stored().0.len())?;"),
    ("the first failure is shown", L, "            message: failure.to_string(),", "            message: match &first { Err(Rejection::Static { message, .. }) => (*message).to_owned(), _ => failure.to_string() },"),
    ("the stack is small", L, "    const STACK: usize = 256 << 20;", "    const STACK: usize = 256 << 10;"),
    ("a limit on memory does not count", V, "(!options.limited() && options.snapshot.is_none())", "options.snapshot.is_none()"),
    ("the order of the functions", O, "for (index, symbol) in symbols.iter().enumerate() {", "for (index, symbol) in symbols.iter().rev().enumerate() {"),
    ("the plan has another length", O, "(plan.len() as u64).to_le_bytes()", "(plan.len() as u64 - 1).to_le_bytes()"),
    ("array kernels are not asked", D, "        return launcher.mentions(INT_LIMIT).then_some(None);", "        return None;"),
    ("the option is ignored", D, "        if !wanted {", "        if false && !wanted {"),
    ("the package's setting is ignored", "src/native_cli.rs", "settings.large_int.unwrap_or(true)", "true"),
    ("other linkers get no libm", "src/native_link.rs", "        imports_math |= definitions.imports_math;\n", ""),
    ("the builtin linker drops libm", "src/native_link_finish.rs", "    let math = math || calls_math(&image)?;\n", ""),
    ("the size is wrong", D, "            let bytes = bytes + second.plan.len();", "            let bytes = bytes * 2 + second.plan.len();"),
]
def tests():
    log = subprocess.run(["bash", "-c", f"export WS={WS} TESSERA_SECOND_RUN=1; . /home/bob/src/tessera/target/review/ub-hunt/scripts/env.sh; cap 40G cargo nextest run --no-fail-fast --test native_second_run --test native_cli --test native_int_limits -E 'binary(native_second_run) + test(cranelift::linkers) + test(numbers_in_text)' 2>&1"], capture_output=True, text=True, errors="replace").stdout
    return log, sorted({l.split()[-1].split("::")[-1] for l in log.splitlines() if l.strip().startswith(("FAIL", "SIG", "ABORT"))})
log, failed = tests()
if failed or "Summary" not in log:
    print("the tests fail without a fault:", failed, log[-1500:])
    sys.exit(1)
print("without a fault: all pass", flush=True)
for name, path, old, new in [f for f in FAULTS if len(sys.argv) < 2 or any(w in f[0] for w in sys.argv[1:])]:
    text = open(path).read()
    if text.count(old) != 1:
        print("NOT FOUND", text.count(old), name, flush=True)
        continue
    open(path, "w").write(text.replace(old, new))
    try:
        log, failed = tests()
        built = "Summary" in log
        why = "" if built else [l for l in log.splitlines() if "error" in l][:2]
        print("CAUGHT" if failed else "MISSED" if built else "NO BUILD", "|", name, "|", failed, why, flush=True)
    finally:
        open(path, "w").write(text)
