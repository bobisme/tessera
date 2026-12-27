"""trial3.py: on top of trial2.py. WIDE_SET names a file from wide1.py with the values that can be large and the checks that
are not proven. Then only those are looked at (trials join,band,compare). With the trial `loops`, checks inside innermost
loops fail as today: these loops would be fast ones that leave to a general copy."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b, n=1):
    global s
    assert s.count(a) == n, (a[:140], s.count(a))
    s = s.replace(a, b)
sub("struct Trial {\n", '''struct Trial {
    /// The values that can be large, and the results of checks that are not proven, if a file says so.
    large: Option<BTreeSet<usize>>,
    risky: BTreeSet<usize>,
    inner: Vec<bool>,
''')
sub('''        let live = if has("exit")''', '''        let (mut large, mut risky) = (None, BTreeSet::new());
        if let Ok(path) = std::env::var("WIDE_SET") {
            let mut found = BTreeSet::new();
            for line in std::fs::read_to_string(path).unwrap().lines() {
                let words: Vec<_> = line.split(' ').collect();
                let id = words[2].parse().unwrap();
                if words[1] == index.to_string() {
                    if words[0] == "r" { risky.insert(id) } else { found.insert(id) };
                }
            }
            large = Some(found);
        }
        let inner = if has("loops") { innermost(body) } else { vec![false; body.blocks.len()] };
        let live = if has("exit")''')
s = s.replace("fn new(source: Verified<'_>, body: &Body) -> Self {", "fn new(source: Verified<'_>, body: &Body, index: usize) -> Self {").replace("Trial::new(source, body)", "Trial::new(source, body, index)")
s = s.replace("now: false, length, slot: None }", "now: false, length, slot: None, large, risky, inner }").replace("length: vec![], slot: None }", "length: vec![], slot: None, large: None, risky: BTreeSet::new(), inner: vec![] }")
sub('''/// The values that are live where each block begins''', '''/// The blocks of loops that contain no other loop.
fn innermost(body: &Body) -> Vec<bool> {
    let count = body.blocks.len();
    let next: Vec<Vec<usize>> = body.blocks.iter().map(|b| b.exit.as_ref().unwrap().term.successors().map(|t| t.1).collect()).collect();
    let mut before = vec![vec![]; count];
    for (at, targets) in next.iter().enumerate() {
        targets.iter().for_each(|&t| before[t].push(at));
    }
    // Back edges of a depth-first search.
    let (mut state, mut stack, mut heads) = (vec![0u8; count], vec![(0usize, 0usize)], BTreeMap::<usize, Vec<usize>>::new());
    state[0] = 1;
    while let Some((at, i)) = stack.pop() {
        if let Some(&to) = next[at].get(i) {
            stack.push((at, i + 1));
            match state[to] {
                0 => { state[to] = 1; stack.push((to, 0)) }
                1 => heads.entry(to).or_default().push(at),
                _ => {}
            }
        } else {
            state[at] = 2;
        }
    }
    let loops: Vec<(usize, BTreeSet<usize>)> = heads.iter().map(|(&head, tails)| {
        let mut all = BTreeSet::from([head]);
        let mut todo = tails.clone();
        while let Some(at) = todo.pop() {
            if all.insert(at) { todo.extend(&before[at]) }
        }
        (head, all)
    }).collect();
    let mut inner = vec![false; count];
    for (head, blocks) in &loops {
        if !loops.iter().any(|(other, _)| other != head && blocks.contains(other)) {
            blocks.iter().for_each(|&at| inner[at] = true);
        }
    }
    inner
}

/// The values that are live where each block begins''')
# Arithmetic.
sub('''                    && lowering.trial.now
                    && math != Math::Div
                {
                    lowering.own = None;
''', '''                    && lowering.trial.now
                    && !lowering.trial.inner[block_index]
                    && math != Math::Div
                {
                    let can = |id: ValueId| lowering.trial.large.as_ref().is_none_or(|set| set.contains(&id.1));
                    let (first, second_word) = (can(a), can(b));
                    let risky = lowering.trial.large.is_none() || lowering.trial.risky.contains(&instruction.results[0].1);
                    lowering.own = None;
''')
sub('''                    let (raw, mut failed) = checked(&mut lowering.builder, math, words[0], words[1]);
                    if has("band") {
                        let mut look = vec![raw];
                        for (id, word) in [(a, words[0]), (b, words[1])] {
                            if !lowering.trial.constant[id.1] && !look.contains(&word) {
                                look.push(word);
                            }
                        }
                        let band = lowering.in_band(&look);
                        failed = lowering.builder.ins().bor(failed, band);
                    }
                    let value =''', '''                    let (raw, failed) = checked(&mut lowering.builder, math, words[0], words[1]);
                    let mut failed = risky.then_some(failed);
                    if has("band") {
                        let mut look = if risky { vec![raw] } else { vec![] };
                        for (id, word, can) in [(a, words[0], first), (b, words[1], second_word)] {
                            if can && !lowering.trial.constant[id.1] && !look.contains(&word) {
                                look.push(word);
                            }
                        }
                        if !look.is_empty() {
                            let band = lowering.in_band(&look);
                            failed = Some(failed.map_or(band, |failed| lowering.builder.ins().bor(failed, band)));
                        }
                    }
                    let Some(failed) = failed else {
                        // Proven: today's code would not need the check either.
                        lowering.values[instruction.results[0].1] = Some(Repr::Scalar(raw));
                        lowering.values[instruction.results[1].1] = Some(lowering.known(false));
                        continue;
                    };
                    let value =''')
# Comparisons.
sub('''                    && !(lowering.trial.constant[a.1] && lowering.trial.constant[b.1])
                {
''', '''                    && !(lowering.trial.constant[a.1] && lowering.trial.constant[b.1])
                    && !lowering.trial.inner[block_index]
                    && lowering.trial.large.as_ref().is_none_or(|set| set.contains(&a.1) || set.contains(&b.1))
                {
''')
sub(".filter(|(id, _)| !lowering.trial.constant[id.1]).map(", ".filter(|(id, _)| !lowering.trial.constant[id.1] && lowering.trial.large.as_ref().is_none_or(|set| set.contains(&id.1))).map(")
open(P, "w").write(s)

W = "/home/bob/src/tessera/target/review/wide-native/wide1.py"
s = open(W).read()
if "WIDE_OUT" not in s:
    s = s.replace("    total = sum(sum(fn.size.values()) for fn in fns.values())\n", '''    if os.environ.get("WIDE_OUT"):
        with open(os.environ["WIDE_OUT"] + "/" + path.split("/")[-1][:-4] + ".set", "w") as f:
            for name, fn in fns.items():
                for v in sorted(wide[name]):
                    if fn.type.get(v) == "i64": f.write(f"w {name[2:]} {v[1:]}\\n")
                for v in fn.risky: f.write(f"r {name[2:]} {v[1:]}\\n")
    total = sum(sum(fn.size.values()) for fn in fns.values())
''', 1)
    open(W, "w").write(s)
