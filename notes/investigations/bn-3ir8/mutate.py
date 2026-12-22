"""Each mutation of the ordering kernels must fail the vector unit tests."""
import subprocess as s
W = '/home/bob/src/tessera/.maw/workspaces/native-sort/src/composite/arrays/native_ssa/kernel/'
O, V = W + 'order.rs', W + 'vector.rs'
M = [
 (O, 'let above = self.one(Op::Compare(Compare::Ge, span, limit))?;', 'let above = self.one(Op::Compare(Compare::Gt, span, limit))?;'),
 (O, 'let more = self.one(Op::Select(wide, yes, above))?;', 'let more = above;'),
 (O, 'Op::Compare(Compare::Eq, down, zero)', 'Op::Compare(Compare::Le, down, one)'),
 (O, 'Op::Compare(Compare::Eq, up, zero)', 'Op::Compare(Compare::Le, up, one)'),
 (O, 'if pass % 2 == 0 {', 'if pass % 2 == 1 {'),
 (O, 'if passes.is_multiple_of(2) {', 'if !passes.is_multiple_of(2) {'),
 (O, '.div_ceil(DIGIT)', ' / DIGIT'),
 (O, 'let high = self.one(Op::Select(negative, high, zero))?;', 'let high = self.one(Op::Select(negative, zero, zero))?;'),
 (O, 'if low + DIGIT < i64::BITS {', 'if low + DIGIT < i64::BITS + DIGIT {'),
 (O, 'let next = b.one(Op::WrapAdd(at, one))?;', 'let next = at;'),
 (O, 'let last = b.one(Op::WrapSub(n, one))?;', 'let last = n;'),
 (O, 'if shift != 0 {', 'if shift == 99 {'),
 (O, 'self.repeat(buckets, |b, i| b.put(counts, i, zero))?;', ''),
 (O, 'let at = b.one(Op::WrapAdd(base, i))?;', 'let at = i;'),
 (V, 'if last { skipped } else { zero }', 'if last { zero } else { skipped }'),
]
E = ". /tmp/opencode/ns/env.sh; taskset -c 40-47 cargo nextest run --no-fail-fast $F --lib -E 'test(vectors::)' 2>&1 | tail -200"
def go(): return s.run(['bash', '-c', E], capture_output=True, text=True, timeout=500).stdout
q = go(); assert ' passed' in q and 'FAIL' not in q, q[-900:]
print('baseline green', flush=True)
for i, (p, a, b) in enumerate(M):
    t = open(p).read()
    if t.count(a) != 1: print(i, 'PATTERN', t.count(a), a, flush=True); continue
    try: open(p, 'w').write(t.replace(a, b)); q = go()
    finally: open(p, 'w').write(t)
    r = 'COMPILE' if 'could not compile' in q else 'caught' if 'FAIL ' in q else 'SURVIVED'
    print(i, r, b[:70] or 'drop ' + a[:60], '|', sorted({l.split('::')[-1][:45] for l in q.splitlines() if 'FAIL [' in l}), flush=True)
