"""Run after resident_objects.py target/matrix-probe matmul."""
import os
from pathlib import Path
import subprocess as sp
from statistics import median
import sys
from adverse import cases
from adverse_replay import oracle
from vector_sum import build, HERE

BRIDGE = """
pub fn prepare(xs: &[i64], m: usize, k: usize, n: usize)
    -> impl Fn() -> Result<std::sync::Arc<Vec<i64>>,usize> {
    let a = Tensor::new(vec![m,k],xs[..m*k].to_vec()).unwrap();
    let b = Tensor::new(vec![k,n],xs[m*k..].to_vec()).unwrap();
    move || match std::hint::black_box(&a).matmul_path(std::hint::black_box(&b),true,&mut ()) {
        Ok(v) => Ok(v.data.clone()),
        Err(TensorFailure::Arithmetic(reason)) => match reason.as_str() {
            "matmul product overflow" => Err(0),
            "matmul sum overflow" => Err(1),
            _ => panic!("unexpected stock error"),
        },
        _ => panic!("unexpected stock failure"),
    }
}
pub fn probe_dense(a:&[i64], b:&[i64], out:&mut[i64], k:usize,n:usize,tiles:bool) {
    dense_product(a,b,out,k,n,tiles,&mut ());
}
"""


def run():
    exe = build(Path("target/matrix-probe"), "matrix_probe", BRIDGE,
                (HERE/"matrix_probe.rs").read_text())
    lines = []
    for row in cases():
        if row["program"] != "matmul":
            continue
        reason, lane, output = oracle(row)
        expected = (["err", int(reason == "matmul sum overflow"), lane] if reason else
                    ["ok", *(x for line in output for x in line)])
        lines.append(" ".join(map(str, [row["case"], *row["dims"].values(),
                                       *row["input"], *expected])))
    os.sched_setaffinity(0, {6})
    sp.run([exe], input="\n".join(lines)+"\n", text=True, check=True)


def summarize(path):
    groups = {}
    for line in Path(path).read_text().splitlines()[1:]:
        tag,m,k,n,mode,i,ns,count,isa,size = line.split()
        rows = groups.setdefault((tag,int(m),int(k),int(n),mode), {})
        if int(i) in rows or int(count) < 1:
            raise ValueError(line)
        rows[int(i)] = float(ns), int(size)
    print("case m k n mode ns mad_pct peak_payload_bytes vs_ordered wins vs_stock")
    for row in cases():
        if row["program"] != "matmul":
            continue
        key = row["case"], *row["dims"].values()
        def series(mode):
            rows = groups.pop((*key, mode))
            if set(rows) != set(range(12)):
                raise ValueError((*key,mode))
            return [rows[i][0] for i in range(1,12)], max(r[1] for r in rows.values())
        stock, size = series("stock")
        def show(mode, xs, size, base):
            med = median(xs)
            print(*key, mode, f"{med:.2f}", f"{100*median(abs(x-med) for x in xs)/med:.2f}",
                  size, f"{med/median(base):.3f}", sum(x < y for x,y in zip(xs,base)),
                  f"{med/median(stock):.3f}")
        show("stock",stock,size,stock)
        for backend in ("clif","llvm"):
            for policy in ("ordered","portable","direct","pack"):
                mode = backend+"_"+policy
                xs,size = series(mode)
                if policy == "ordered":
                    base = xs
                show(mode,xs,size,base)
    if groups:
        raise ValueError("unexpected cases")


if __name__ == "__main__":
    run() if len(sys.argv) == 1 else summarize(sys.argv[1])
