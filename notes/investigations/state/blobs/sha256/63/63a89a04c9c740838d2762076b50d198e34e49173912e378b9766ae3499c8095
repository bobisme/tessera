"""Run after resident_objects.py target/sum-probe sum."""
from pathlib import Path
import os
import subprocess as sp
from statistics import median
import sys
from adverse import reductions, MIN, MAX
from resident_objects import HERE

BRIDGE = """
pub fn prepare(xs: &[i64]) -> impl Fn(&[i64]) -> Result<i64,usize> {
    let source = Tensor::new(vec![1,xs.len()],xs.to_vec()).unwrap();
    move |_| match std::hint::black_box(&source).sum_checked_path(&mut ()) {
        Ok(value) => Ok(*std::hint::black_box(&value).values().next().as_ref().unwrap()),
        Err(TensorFailure::ArithmeticAt {index,..}) => Err(index),
        _ => panic!("unexpected stock failure"),
    }
}
"""


def build(root, kind, bridge, harness):
    src = (root / "stock.rs").read_text()
    marker = "pub fn run(xs:"
    assert src.count(marker) == 1 and src.count("fn main()") == 1
    src = src.replace(marker, bridge + marker).replace("fn main()", "fn stock_main()")
    rs = root / f"{kind}.rs"
    rs.write_text(src + "\nmod probe {\n" + harness.replace("fn main()", "pub fn main()") +
                  "\nuse crate::array_runtime;\n}\nfn main(){probe::main()}\n")
    exe = root / kind
    sp.run(["rustc", "--edition", "2024", "-O", "-Ctarget-cpu=x86-64", "-Awarnings",
            rs, "-o", exe, "-Clink-arg="+str(root/"cranelift.o"),
            "-Clink-arg="+str(root/"llvm.o")], check=True)
    return exe


def line(tag, xs):
    total = 0
    for lane, x in enumerate(xs):
        total += x
        if not MIN <= total <= MAX:
            outcome = f"err {lane}"
            break
    else:
        outcome = f"ok {total}"
    return f"{tag} {outcome} " + " ".join(map(str, xs)) + "\n"


def run():
    root = Path("target/sum-probe")
    exe = build(root, "vector_sum", BRIDGE, (HERE/"vector_sum.rs").read_text())
    assembly = sp.check_output(["objdump", "-Cd", exe], text=True)
    body = assembly.split("<vector_sum::probe::guarded>:\n", 1)[1].split("\n\n")[0]
    if "paddq" not in body:
        raise ValueError("guarded sum was not vectorized")
    rows = []
    for x in [MIN, -(1<<30)-1, -(1<<30), (1<<30)-1, 1<<30, MAX]:
        for i in range(65):
            xs = [1]*65
            xs[i] = x
            rows.append(line("boundary", xs))
    rows.extend(line(tag, xs) for tag, _, xs in reductions())
    os.sched_setaffinity(0, {6})
    sp.run([exe], input="".join(rows), text=True, check=True)


def summarize(path):
    groups = {}
    for line in Path(path).read_text().splitlines()[1:]:
        tag, n, mode, i, ns, count = line.split()
        rows = groups.setdefault((tag, int(n), mode), {})
        if int(i) in rows or int(count) < 64:
            raise ValueError(line)
        rows[int(i)] = float(ns)
    print("case n backend stock_ns ordered_ns guarded_ns ratio wins ordered_mad_pct guarded_mad_pct")
    for tag, n, _ in reductions():
        def series(mode):
            rows = groups.pop((tag, n, mode))
            if set(rows) != set(range(12)):
                raise ValueError((tag, n, mode))
            return [rows[i] for i in range(1, 12)]
        stock = series("stock")
        for mode in ("clif", "llvm"):
            a, b = series(mode), series(mode+"_guard")
            print(tag, n, mode, *(f"{median(v):.3f}" for v in (stock, a, b)),
                  f"{median(b)/median(a):.3f}", sum(y < x for x, y in zip(a, b)),
                  *(f"{100*median(abs(x-median(v)) for x in v)/median(v):.2f}" for v in (a,b)))
    if groups:
        raise ValueError("unexpected cases")


if __name__ == "__main__":
    run() if len(sys.argv) == 1 else summarize(sys.argv[1])
