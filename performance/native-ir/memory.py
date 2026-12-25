"""Wall time, CPU time and peak resident memory of programs that hold a large file.

    python3 -B performance/native-ir/memory.py cranelift,rust,interp json,chunks,text

The engines are `interp` (`tessera run`), `rust` (the default build), `cranelift`
and `llvm`. TESSERA names the compiler for the first two, a release build. For
the others CLI names a compiler and PACKAGE a directory with its runtime
package: `runtime`, and `requirement.json` as `native-runtime-distribution`
prints it. OUT holds inputs, programs and reports (target/native-memory).
CPU, REPEAT and LIMIT (seconds) apply to each run. TRACE=1 also writes a line
for every allocation of 8 MiB or more (`allocations.c`).
"""
import os
import re
import resource
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
get = os.environ.get
OUT = Path(get("OUT", ROOT / "target/native-memory")).resolve()
FILES = OUT / "files"
SIZE = 100_000_000
OBJECT = b'{"id":12345,"name":"abcdefgh"}'
STRING = b'"' + b"x" * 900 + b'"'
BAD = 20_000

HEAD = """use std.fs as fs
use std.json as json
use std.seq (range)
use std.task as task

limits() : () → json.Limits ← ⟨bytes: 1000000000 ∥ depth: 9 ∥ nodes: 1000000000 ∥ tokenBytes: 1000⟩

add(n, chunk) : Int × Bytes → Int ← n + length(chunk)

size(name) : String → Int ←
  match fs.tryReadText(name, 1000000000)
    Ok(text) → length(encodeUtf8(slice(0, 1, text)))
    Err(e) → 0 - length(f"{e}")

reading(name, unit) ← size(name)

main(k) : Int → Result """
CHUNKS = '  chunks ← takeUpTo(1000000, fs.streamFile(65536, "{}"))?\n'
DECODED = "\n    Ok(_) → Ok(true)\n    Err(_) → Ok(false)\n"
WHOLE = 'Bool IOError ←\n  data ← fs.tryReadBytes("{}", 1000000000)?\n  match json.decode(data, limits())' + DECODED
CHUNKED = "Bool IOError ←\n" + CHUNKS + "  match json.decodeChunks(chunks, limits())" + DECODED
# The input, its file and the program.
ENTRIES = {
    "json": ("objects", WHOLE),
    "json-chunks": ("objects", CHUNKED),
    "strings": ("strings", WHOLE),
    "strings-chunks": ("strings", CHUNKED),
    "bytes": ("text", 'Int IOError ←\n  data ← fs.tryReadBytes("{}", 1000000000)?\n  Ok(length(data))\n'),
    "chunks": ("text", "Int IOError ←\n" + CHUNKS + "  Ok(fold(add, 0, chunks))\n"),
    "text": ("text", 'Int IOError ← Ok(size("{}"))\n'),
    # Malformed in its last byte.
    "text-bad": ("text-bad", 'Int IOError ← Ok(size("{}"))\n'),
    "text-task": ("text", 'Int IOError ←\n  match task.scope(unit ↦ task.join(task.spawn(reading("{}"), ["fs.read"])))\n    Some(n) → Ok(n)\n    None → Ok(0)\n'),
    # K failures, of which 20,000 differ, all kept by the run.
    "failures": ("bad", 'Int IOError ← Ok(fold((n, i) ↦ n + size(f"{}{{i - 20000 * quotient(i, 20000)}}"), 0, range(0, k)))\n'),
}


def write_inputs():
    FILES.mkdir(parents=True, exist_ok=True)
    listed = lambda item: b"[" + b",".join([item] * (SIZE // (len(item) + 1))) + b"]"
    inputs = {
        "objects": lambda: listed(OBJECT),
        "strings": lambda: listed(STRING),
        "text": lambda: b"x" * SIZE,
        "text-bad": lambda: b"x" * (SIZE - 1) + b"\xff",
    }
    for name, content in inputs.items():
        if not (FILES / name).exists():
            (FILES / name).write_bytes(content())
    if not (FILES / f"bad{BAD - 1}").exists():
        for i in range(BAD):
            (FILES / f"bad{i}").write_bytes(b"x" * i + b"\xff")


def built(engine, entry):
    file, body = ENTRIES[entry]
    source = OUT / f"{entry}.tes"
    source.write_text(HEAD + body.format(file))
    stock = get("TESSERA", ROOT / "target/release/tessera")
    if engine == "interp":
        return [stock, "run", source]
    app = OUT / f"{entry}-{engine}"
    app.unlink(missing_ok=True)
    command = [stock, "build", "--backend", "rust", source, "-o", app]
    if engine != "rust":
        package = Path(get("PACKAGE", ROOT / "target/native-package"))
        command = [get("CLI", ROOT / "target/debug/tessera"), "build", source, "-o", app, "--backend", engine,
                   "--runtime-dir", package / "runtime", "--runtime-requirement", package / "requirement.json", "--native-effects"]
    done = subprocess.run([str(word) for word in command], capture_output=True, text=True)
    if done.returncode:
        print(f"{entry:15} {engine:9} BUILD {(done.stdout + done.stderr).strip()[-300:]}")
        return None
    return [app]


def measure(entry, engine, command, library):
    file = ENTRIES[entry][0]
    names = [f"bad{i}" for i in range(BAD)] if file == "bad" else [file]
    if library:
        command = ["env", f"LD_PRELOAD={library}", f"TRACE_OUT={OUT / f'{entry}-{engine}.trace'}", *command]
    # A program started from here inherits the peak of this process. One that GNU
    # time starts does not.
    peak = OUT / "peak"
    command = ["taskset", "-c", get("CPU", "6"), "/usr/bin/time", "-q", "-f", "%M", "-o", peak, *command, f"--fs-root={FILES}",
               *(f"--read={name}" for name in names)]
    out = OUT / "output"
    start = time.time()
    with open(out, "wb") as handle:
        child = subprocess.Popen([str(word) for word in command], stdin=subprocess.PIPE, stdout=handle, stderr=handle)
        child.stdin.write(get("K", "40000").encode())
        child.stdin.close()
        while (done := os.wait4(child.pid, os.WNOHANG))[0] == 0:
            if time.time() - start > float(get("LIMIT", "900")):
                child.kill()
            time.sleep(0.002)
    _, status, used = done
    text = re.sub(r"\s*\n\s*", " / ", out.read_text(errors="replace").strip())[:90]
    print(f"{entry:15} {engine:9} wall {time.time() - start:8.3f} s  user {used.ru_utime:8.3f}  sys {used.ru_stime:6.3f}"
          f"  peak {peak.read_text().strip():>9} KiB  exit {os.waitstatus_to_exitcode(status)} {text}", flush=True)


def main():
    engines, entries = (arg.split(",") for arg in sys.argv[1:3])
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    write_inputs()
    library = None
    if get("TRACE"):
        library = OUT / "allocations.so"
        subprocess.run(["cc", "-O2", "-shared", "-fPIC", "-o", library, HERE / "allocations.c", "-ldl"], check=True)
    for entry in entries:
        for engine in engines:
            if command := built(engine, entry):
                for _ in range(int(get("REPEAT", "3"))):
                    measure(entry, engine, command, library)


if __name__ == "__main__":
    main()
