"""scan1.py: the trial on main 88df48118 (trial.patch applied), with the real table and scan, tasks, brackets and recursion.
WIDE_TRIAL: apart,real as before. WIDE_LIMIT=n: results beyond n leave 64 bits, in fast and in general code.
Without WIDE_SET every Int can be large, and every check goes over."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/int-scan")
def edit(path, *pairs):
    s = open(path).read()
    for a, b, *n in pairs:
        n = n[0] if n else 1
        assert s.count(a) == n, (path, a[:150], s.count(a))
        s = s.replace(a, b)
    open(path, "w").write(s)
# The table of the first trial goes.
p = "runtime/native_cpu/sequence_i64_v1.rs"
s = open(p).read()
s = s[:s.index("\n/// Trial of Ints beyond 64 bits")] + ""
open(p, "w").write(s)
R = "runtime/native_cpu/"
edit(R + "launcher_v1.rs", ("sequence_i64_v1::large::show", "large_v1::show"), ("mod lifetimes;\n", "mod lifetimes;\nmod large_v1;\nmod memory_words_v1;\n"))
edit(R + "launcher_flat.rs", ("crate::sequence_i64_v1::large::show", "crate::large_v1::show", 2))
edit(R + "rows_v1.rs",
    ("super::sequence_i64_v1::large::show", "super::large_v1::show", 2),
    ("        if rows.len == 0 || !matches!(kind, F64 | INT | RUNE) {", "        if rows.len == 0 || !matches!(kind, F64 | INT | RUNE) || kind == INT && large() {"),
    ("        && cell_width(kind) == 1\n    {\n        let mut pairs", "        && cell_width(kind) == 1\n        && !(kind == INT && large())\n    {\n        let mut pairs"),
    ("            let [a, b] = words().map(|word| word as i64);\n            a.cmp(&b)", "            let [a, b] = words().map(|word| word as i64);\n            if kind == INT { super::large_v1::compare(a, b) } else { a.cmp(&b) }"),
    ("        if width == 2 {\n            items.as_chunks_mut::<2>().0.sort_unstable();", "        if large() {\n            let compare = |a: &i64, b: &i64| super::large_v1::compare(*a, *b);\n            match width {\n                2 => items.as_chunks_mut::<2>().0.sort_unstable_by(|a, b| compare(&a[0], &b[0]).then_with(|| compare(&a[1], &b[1]))),\n                _ => items.sort_unstable_by(compare),\n            }\n        } else if width == 2 {\n            items.as_chunks_mut::<2>().0.sort_unstable();"),
    ("const SIGN: u64 = 1 << 63;\n", "const SIGN: u64 = 1 << 63;\n\nfn large() -> bool {\n    super::large_v1::nc_large_active_v1.load(std::sync::atomic::Ordering::Relaxed) != 0\n}\n"),
)
edit(R + "sorted_v1.rs", ('(RowField::Int, [word, _]) => write!(out, "{}", word as i64),', '(RowField::Int, [word, _]) => out.write_str(&super::large_v1::show(word as i64)),'),
    ('            Kind::Scalar(wire::Kind::I64) | Kind::Timestamp', '            Kind::Scalar(wire::Kind::I64) => out.write_str(&super::large_v1::show(int)),\n            Kind::Timestamp'),
    ('_ => write!(out, "{}", items[at]),', '_ => out.write_str(&super::large_v1::show(items[at])),'))
edit(R + "recursion_v1.rs", ("type Compiled = unsafe extern \"C\" fn(*const u64, *mut u64, *mut u64) -> u32;", "/// The last word is the entry of a general copy. A fast one does not read it.\ntype Compiled = unsafe extern \"C\" fn(*const u64, *mut u64, *mut u64, u64) -> u32;"),
    ("callee(args, results, failure) }", "callee(args, results, failure, 0) }"))
edit(R + "task_stacks_v1.rs", ("        match status {\n            0 => (unsafe { Block::admit", "        match status {\n            0 | 2 => (unsafe { Block::admit"))
edit(R + "build_launcher.rs", ("-u,nc_large_v1", "-u,nc_large_v1,-u,nc_large_active_v1"))
edit(R + "build_pieces.rs", ('            "nc_large_v1",\n', '            "nc_large_v1",\n            "nc_large_active_v1",\n'))
edit("build.rs", ('        "runtime/native_cpu/sequence_i64_v1.rs",\n', '        "runtime/native_cpu/sequence_i64_v1.rs",\n        "runtime/native_cpu/large_v1.rs",\n        "runtime/native_cpu/memory_words_v1.rs",\n'))

C = "src/native_ssa/clif.rs"
edit(C,
    # Entries before any instruction: 3 and more are `3 + index`.
    ("Vec<(usize, u8, Vec<ValueId>)>", "Vec<(usize, usize, Vec<ValueId>)>", 2),
    ("block: usize, behind: u8, ids", "block: usize, behind: usize, ids"),
    ("    middle: BTreeMap<usize, Block>,", "    middle: BTreeMap<(usize, usize), Block>,\n    active: Option<cranelift_module::DataId>,"),
    ("middle: BTreeMap::new()", "middle: BTreeMap::new(), active: None", 2),
    ("                let middle = self.builder.create_block();\n                dest = *self.trial.middle.entry(*block).or_insert(middle);", "                let middle = self.builder.create_block();\n                dest = *self.trial.middle.entry((*block, self.body.blocks[*block].instructions.len() - 1)).or_insert(middle);"),
    ("            let mut dest = self.copy_of(*block);\n            if *behind == 0 {", "            let mut dest = self.copy_of(*block);\n            if *behind >= 3 {\n                let middle = self.builder.create_block();\n                dest = *self.trial.middle.entry((*block, *behind - 3)).or_insert(middle);\n            }\n            if *behind == 0 {"),
    ("if apart && at + 1 == block.instructions.len() && let Some(&middle) = lowering.trial.middle.get(&block_index) {", "if apart && let Some(&middle) = lowering.trial.middle.get(&(block_index, at)) {"),
    ('''                lowering.keep(&last.results);
            }
''', '''                lowering.keep(&last.results);
            }
            let end = block.instructions.len();
            if apart && let Some(&middle) = lowering.trial.middle.get(&(block_index, end)) {
                lowering.builder.ins().jump(middle, &[]);
                lowering.builder.switch_to_block(middle);
                lowering.load_reads(block_index, end);
            }
'''),
    ("    /// The values that the last instruction of a block and all that follows read.\n", '''    /// The values that instructions from `at` on, and all that follows, read.
    fn live_before(&self, block: usize, at: usize) -> Vec<ValueId> {
        let block = &self.body.blocks[block];
        let term = &block.exit.as_ref().unwrap().term;
        let mut ids = BTreeSet::new();
        term.successors().for_each(|target| ids.extend(self.trial.live[target.1].iter().copied()));
        super::copy::reads(&mut term.clone(), |id| { ids.insert(*id); });
        term.edges().for_each(|edge| ids.extend(edge.args.iter().copied()));
        for instruction in block.instructions[at..].iter().rev() {
            instruction.results.iter().for_each(|id| { ids.remove(id); });
            super::copy::operands(&mut instruction.op.clone(), |id| { ids.insert(*id); });
        }
        ids.into_iter().collect()
    }

    /// Whether the program has gone over, perhaps in another task.
    fn active(&mut self, object: &mut ObjectModule) -> Value {
        let data = object.declare_data_in_func(self.trial.active.unwrap(), self.builder.func);
        let at = self.builder.ins().symbol_value(I64, data);
        self.builder.ins().load(I8, MemFlags::new(), at, 0)
    }

    /// The values that the last instruction of a block and all that follows read.
'''),
    # Behind each call in which another task can run.
    ('''                    if let Some(after) = after {
                        lowering.builder.ins().jump(after, &[]);
                        lowering.builder.switch_to_block(after);
                    }
''', '''                    if let Some(after) = after {
                        lowering.builder.ins().jump(after, &[]);
                        lowering.builder.switch_to_block(after);
                    }
                    if !second && wide[index].is_some() && ["nc_effect_", "nc_task_", "nc_net_"].iter().any(|kind| name.starts_with(kind)) {
                        let active = lowering.active(&mut object);
                        let (cold, on) = (lowering.builder.create_block(), lowering.builder.create_block());
                        lowering.builder.set_cold_block(cold);
                        lowering.builder.ins().brif(active, cold, &[], on, &[]);
                        lowering.builder.switch_to_block(cold);
                        let ids = lowering.live_before(block_index, at + 1);
                        lowering.go_over(&mut object, block_index, at + 4, ids);
                        lowering.builder.switch_to_block(on);
                    }
'''),
    # A function that the runtime calls can begin after the program has gone over.
    ('''        if apart {
            pending.clear();
''', '''        if !second && !has("begin") && !called.contains(&index) && index != 0 && let Some(wide) = wide[index] {
            let active = lowering.active(&mut object);
            let (over, on) = (lowering.builder.create_block(), lowering.builder.create_block());
            lowering.builder.set_cold_block(over);
            lowering.builder.ins().brif(active, over, &[], on, &[]);
            lowering.builder.switch_to_block(over);
            let entry = lowering.blocks[0];
            let mut words = lowering.builder.block_params(entry).to_vec();
            words.push(lowering.builder.ins().iconst(I64, 0));
            let callee = object.declare_func_in_func(wide, lowering.builder.func);
            let call = lowering.builder.ins().call(callee, &words);
            let status = lowering.builder.inst_results(call)[0];
            lowering.builder.ins().return_(&[status]);
            lowering.builder.switch_to_block(on);
        }
        if apart {
            pending.clear();
'''),
    ("    let all = source.functions.iter().enumerate();\n", '''    let called: BTreeSet<usize> = source.functions.iter().filter_map(|function| function.body.as_ref()).flat_map(|body| &body.blocks).filter_map(|block| match &block.exit.as_ref().unwrap().term {
        Terminator::TryCall { callee, .. } => Some(callee.0),
        _ => None,
    }).collect();
    let active = object.declare_data("nc_large_active_v1", Linkage::Import, false, false).map_err(codegen)?;
    // The scan reads constants that code holds as immediate words from here.
    let mut words = BTreeSet::new();
    for function in &source.functions {
        for instruction in function.body.iter().flat_map(|body| &body.blocks).flat_map(|block| &block.instructions) {
            if let Op::Const(Constant::I64(word)) = instruction.op && word >> 32 == i64::from(i32::MIN) {
                words.insert(word);
            }
        }
    }
    if !words.is_empty() && has("apart") && !has("noconst") {
        let mut data = DataDescription::new();
        data.set_align(8);
        data.define(words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>().into());
        let id = object.declare_anonymous_data(false, false).map_err(codegen)?;
        object.define_data(id, &data).map_err(codegen)?;
    }
    let all = source.functions.iter().enumerate();
'''),
    ("        lowering.trial.cross = Some(cross);\n", "        lowering.trial.cross = Some(cross);\n        lowering.trial.active = Some(active);\n"),
    # Without a file, everything can be large.
    ("            over[index] = function.body.as_ref().is_some_and(|body| !Trial::new(source, body, index).risky.is_empty());", "            over[index] = function.body.as_ref().is_some_and(|body| std::env::var(\"WIDE_SET\").is_err() || !Trial::new(source, body, index).risky.is_empty());"),
    ("            needs[index] |= Trial::new(source, body, index).large.is_some_and(|set| !set.is_empty());", "            needs[index] |= Trial::new(source, body, index).large.is_none_or(|set| !set.is_empty());"),
    ("        let inner = if has(\"loops\")", '''        if large.is_none() {
            for block in &body.blocks {
                if let Some(last) = block.instructions.last()
                    && let Op::Checked(..) = last.op
                    && let Terminator::Branch(_, yes, _) = &block.exit.as_ref().unwrap().term
                    && limit[yes.target.1]
                {
                    risky.insert(last.results[0].1);
                }
            }
        }
        let inner = if has("loops")'''),
    # A length is compared as every Int.
    ("                    && !(lowering.trial.length[a.1] || lowering.trial.length[b.1])\n", ""),
    ("lowering.trial.large.as_ref().is_some_and(|set| set.contains(&a.1) || set.contains(&b.1))\n                {\n                    lowering.own = None;\n                    let words = [a, b].map(|id| lowering.value(id).scalar());\n                    let (raw, _)", "lowering.trial.large.as_ref().is_none_or(|set| set.contains(&a.1) || set.contains(&b.1))\n                {\n                    lowering.own = None;\n                    let words = [a, b].map(|id| lowering.value(id).scalar());\n                    let (raw, _)"),
    # The limit of the trial.
    ("                    let mut failed = risky.then_some(failed);\n", '''                    let failed = match small_limit() {
                        Some(limit) => {
                            let beyond = lowering.beyond(raw, limit);
                            lowering.builder.ins().bor(failed, beyond)
                        }
                        None => failed,
                    };
                    let mut failed = risky.then_some(failed);
'''),
    ("                flag = Some(failed);\n                self.trial.raw = Some(raw);\n", '''                if let Some(limit) = small_limit()
                    && has("apart") && self.trial.now && op != Math::Div
                    && self.builder.func.dfg.value_type(raw) == I64
                {
                    let beyond = self.beyond(raw, limit);
                    failed = self.builder.ins().bor(failed, beyond);
                }
                flag = Some(failed);
                self.trial.raw = Some(raw);
'''),
    ('if math == Math::Mul || has("keepops") {', 'if math == Math::Mul || has("keepops") || small_limit().is_some() {'),
    ("    /// Whether one of the words stands for a large Int.\n", '''    fn beyond(&mut self, raw: Value, limit: i64) -> Value {
        let moved = self.builder.ins().iadd_imm(raw, limit);
        self.builder.ins().icmp_imm(IntCC::UnsignedGreaterThan, moved, 2 * limit)
    }

    /// Whether one of the words stands for a large Int.
'''),
    ("fn has(name: &str) -> bool {", '''fn small_limit() -> Option<i64> {
    std::env::var("WIDE_LIMIT").ok().map(|n| n.parse().unwrap())
}

fn has(name: &str) -> bool {'''),
    # An Int of the general copy as F64.
    ("                } else if let Op::Checked(Math::Div, a, b) = instruction.op\n", '''                } else if let Op::I64ToF64(a) = instruction.op && apart {
                    lowering.own = None;
                    let word = lowering.value(a).scalar();
                    let raw = lowering.builder.ins().fcvt_from_sint(F64, word);
                    let band = lowering.in_band(&[word]);
                    let value = lowering.go_on(&mut object, cross, band, raw, [word, word], 6, F64);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                } else if let Op::Checked(Math::Div, a, b) = instruction.op
'''),
    # True values from fast code that lie in the band get their word at the crossing.
    ('''        for (.., ids) in &entries {
            firsts.push(table.len() as u32);
            for id in ids {
''', '''        for (block, behind, ids) in &entries {
            firsts.push(table.len() as u32);
            let block = &body.blocks[*block];
            for id in ids {
                let raw = *behind == 2 && *id == block.instructions.last().unwrap().results[0];
                let given = *behind == 1 && block.params.contains(id);
'''),
    ("                table.push(home as u16);\n", "                let own = body.value_types[id.1] == Type::I64 && !raw && !given;\n                assert!(home < 1 << 15);\n                table.push(home as u16 | if own { 1 << 15 } else { 0 });\n"),
    ('''        let to = self.builder.ins().ishl_imm(to, 3);
        let to = self.builder.ins().iadd(homes, to);
        self.builder.ins().store(flags, word, to, 0);
        self.builder.ins().jump(skip, &[]);
''', '''        let own = self.builder.ins().band_imm(to, 1 << 15);
        let to = self.builder.ins().band_imm(to, (1 << 15) - 1);
        let to = self.builder.ins().ishl_imm(to, 3);
        let to = self.builder.ins().iadd(homes, to);
        self.builder.ins().store(flags, word, to, 0);
        let (true_value, change) = (self.builder.create_block(), self.builder.create_block());
        self.builder.set_cold_block(true_value);
        self.builder.set_cold_block(change);
        self.builder.ins().brif(own, true_value, &[], skip, &[]);
        self.builder.switch_to_block(true_value);
        let band = self.in_band(&[word]);
        self.builder.ins().brif(band, change, &[], skip, &[]);
        self.builder.switch_to_block(change);
        let word = self.slow(object, cross, [word, word], 5, I64);
        self.builder.ins().store(flags, word, to, 0);
        self.builder.ins().jump(skip, &[]);
'''),
)
