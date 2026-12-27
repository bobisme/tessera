"""scan2.py: on top of scan1.py. A --release build: LLVM makes the fast code, which crosses into the general copy that
Cranelift makes. Both objects become one with `ld -r`. A trial, never to land."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/int-scan")
def edit(path, *pairs):
    s = open(path).read()
    for a, b, *n in pairs:
        n = n[0] if n else 1
        assert s.count(a) == n, (path, a[:150], s.count(a))
        s = s.replace(a, b)
    open(path, "w").write(s)
C = "src/native_ssa/clif.rs"
edit(C,
    ("/// Trials of a wide version of native code (bn-ox7c5). Never to land.\nstruct Trial {", '''/// Where LLVM's fast code crosses: for each function its entries, once it is written.
pub(crate) static CROSSINGS: std::sync::Mutex<Option<Vec<Vec<(usize, usize, Vec<ValueId>)>>>> = std::sync::Mutex::new(None);

/// What another backend has to know to cross.
pub(crate) struct Plan {
    trial: Trial,
    pub(crate) limit: Option<i64>,
}

impl Plan {
    pub(crate) fn new(source: Verified<'_>, index: usize) -> Option<Self> {
        has("apart").then(|| Self { trial: Trial::new(source, source.functions[index].body.as_ref().unwrap(), index), limit: small_limit() })
    }

    /// The result of the check for the limit that ends this block.
    pub(crate) fn check(&self, block: &super::Block) -> Option<ValueId> {
        let last = block.instructions.last()?;
        let id = matches!(last.op, Op::Checked(Math::Add | Math::Sub | Math::Mul, ..)).then_some(last.results[0])?;
        (self.trial.limit_after(block) && self.trial.risky.contains(&id.1)).then_some(id)
    }

    pub(crate) fn live(&self, body: &Body, block: usize, at: usize) -> Vec<ValueId> {
        live_from(body, &self.trial.live, block, at)
    }

    pub(crate) fn live_in(&self, block: usize) -> &[ValueId] {
        &self.trial.live[block]
    }
}

/// The values that instructions from `at` on, and all that follows, read.
fn live_from(body: &Body, live: &[Vec<ValueId>], block: usize, at: usize) -> Vec<ValueId> {
    let block = &body.blocks[block];
    let term = &block.exit.as_ref().unwrap().term;
    let mut ids = BTreeSet::new();
    term.successors().for_each(|target| ids.extend(live[target.1].iter().copied()));
    super::copy::reads(&mut term.clone(), |id| { ids.insert(*id); });
    term.edges().for_each(|edge| ids.extend(edge.args.iter().copied()));
    for instruction in block.instructions[at..].iter().rev() {
        instruction.results.iter().for_each(|id| { ids.remove(id); });
        super::copy::operands(&mut instruction.op.clone(), |id| { ids.insert(*id); });
    }
    ids.into_iter().collect()
}

/// Trials of a wide version of native code (bn-ox7c5). Never to land.
struct Trial {'''),
    ("    let mut entries = vec![vec![]; source.functions.len()];\n", "    let given = CROSSINGS.lock().unwrap().take();\n    let only = given.is_some();\n    let mut entries = given.unwrap_or_else(|| vec![vec![]; source.functions.len()]);\n"),
    ("        let Some(body) = &function.body else { continue };\n        if second && half.is_none() {", "        let Some(body) = &function.body else { continue };\n        if only && !second {\n            continue;\n        }\n        if second && half.is_none() {"),
    ("            let linkage = if function.body.is_some() {", "            let linkage = if function.body.is_some() && CROSSINGS.lock().unwrap().is_none() {"),
)
L = "src/native_ssa/llvm/mod.rs"
edit(L,
    ("    let mut texts = Vec::new();\n", '''    let mut texts = Vec::new();
    let mut crossings = vec![vec![]; module.functions.len()];
    let trial = crate::native_ssa::clif::Plan::new(module, module.functions.iter().position(|f| f.body.is_some()).unwrap()).is_some();
    let called: std::collections::BTreeSet<usize> = module.functions.iter().filter_map(|function| function.body.as_ref()).flat_map(|body| &body.blocks).filter_map(|block| match &block.exit.as_ref().unwrap().term {
        Terminator::TryCall { callee, .. } => Some(callee.0),
        _ => None,
    }).collect();
    if trial {
        ir.push_str("declare i32 @nc_large_on_v1(ptr, ptr, ptr)\\n");
        for (id, function) in module.functions.iter().enumerate() {
            if function.body.is_some() {
                writeln!(ir, "declare i32 @tessera_wide_{id}(ptr, ptr, ptr, i64)").unwrap();
            }
        }
    }
'''),
    ("    for (function, symbol) in module.functions.iter().zip(&symbols) {\n        if let Some(body) = &function.body {\n", "    for (id, (function, symbol)) in module.functions.iter().zip(&symbols).enumerate() {\n        if let Some(body) = &function.body {\n            let from = ir.len();\n            let mut emitter_entries = vec![];\n"),
    ("                traps: false,\n            }\n            .emit();\n            ir.push_str(\"}\\n\");\n", '''                traps: false,
                plan: crate::native_ssa::clif::Plan::new(module, id),
                id,
                entries: &mut emitter_entries,
                frame: 1,
                started: !called.contains(&id) && id != 0,
            }
            .emit();
            ir.push_str("}\\n");
            let most = emitter_entries.iter().map(|(_, _, ids)| word_count(&ids.iter().map(|id: &ValueId| body.value_types[id.1]).collect::<Vec<_>>())).max().unwrap_or(1);
            let text = ir.split_off(from).replace("FRAMEWORDS", &most.max(1).to_string());
            ir.push_str(&text);
            crossings[id] = emitter_entries;
'''),
    ("    for (index, text) in texts.iter().enumerate() {\n        write!(", "    if trial {\n        *crate::native_ssa::clif::CROSSINGS.lock().unwrap() = Some(crossings);\n    }\n    for (index, text) in texts.iter().enumerate() {\n        write!("),
    ("    traps: bool,\n}\n", '''    traps: bool,
    plan: Option<crate::native_ssa::clif::Plan>,
    id: usize,
    entries: &'a mut Vec<(usize, usize, Vec<ValueId>)>,
    /// Numbers for names.
    frame: usize,
    /// Whether only the runtime calls this function.
    started: bool,
}
'''),
    ("                self.unpack(\"%args\", &block.params, \"\");\n", '''                self.unpack("%args", &block.params, "");
                if self.plan.is_some() && self.started {
                    writeln!(self.ir, "  %start.on = call i32 @nc_large_on_v1(ptr null, ptr null, ptr null)\\n  %start.over = icmp ne i32 %start.on, 0\\n  br i1 %start.over, label %start.cross, label %start.go\\nstart.cross:\\n  %start.status = call i32 @tessera_wide_{}(ptr %args, ptr %results, ptr %failure, i64 0)\\n  ret i32 %start.status\\nstart.go:", self.id).unwrap();
                }
'''),
    ("                self.instruction(op, &format!(\"b{index}i{instruction}\"));\n", '''                self.instruction(op, &format!("b{index}i{instruction}"));
                if self.plan.is_some()
                    && let Op::Call(callee, _) = &op.op
                    && ["nc_effect_", "nc_task_", "nc_net_"].iter().any(|kind| self.module.functions[callee.0].name.starts_with(kind))
                {
                    let key = format!("e{index}i{instruction}");
                    writeln!(self.ir, "  %{key}.on = call i32 @nc_large_on_v1(ptr null, ptr null, ptr null)\\n  %{key}.over = icmp ne i32 %{key}.on, 0\\n  br i1 %{key}.over, label %{key}.cross, label %{key}.go\\n{key}.cross:").unwrap();
                    let ids = self.plan.as_ref().unwrap().live(self.body, index, instruction + 1);
                    self.go_over(&key, index, instruction + 4, ids, None);
                    writeln!(self.ir, "{key}.go:").unwrap();
                }
'''),
    ("    fn call_slots(&mut self) {\n", '''    /// Store what is live and go on in the general copy. The words of `given`
    /// come first in the frame; they are results that lie in memory.
    fn go_over(&mut self, key: &str, block: usize, kind: usize, ids: Vec<ValueId>, given: Option<(&str, usize)>) {
        let mut base = "%frame".to_owned();
        let mut own = &ids[..];
        if let Some((from, values)) = given {
            let words = word_count(&ids[..values].iter().map(|id| self.ty(*id)).collect::<Vec<_>>());
            for word in 0..words {
                self.read_word(from, word, &format!("%{key}.given{word}"));
                self.write_word("%frame", word, &format!("%{key}.put{word}"), &format!("%{key}.given{word}"));
            }
            base = format!("%{key}.rest");
            writeln!(self.ir, "  {base} = getelementptr i64, ptr %frame, i64 {words}").unwrap();
            own = &ids[values..];
        }
        self.pack(&base, key, own);
        self.entries.push((block, kind, ids.clone()));
        writeln!(self.ir, "  %{key}.crossed = call i32 @tessera_wide_{}(ptr %frame, ptr %results, ptr %failure, i64 {})\\n  ret i32 %{key}.crossed", self.id, self.entries.len()).unwrap();
    }

    fn call_slots(&mut self) {
        if self.plan.is_some() {
            self.ir.push_str("  %frame = alloca i64, i64 FRAMEWORDS, align 8\\n");
        }
'''),
    ("        writeln!(self.ir, \"{key}.failed:\").unwrap();\n", '''        writeln!(self.ir, "{key}.failed:").unwrap();
        if let Some(plan) = &self.plan {
            let mut ids = results.clone();
            ids.extend(plan.live_in(next.1).iter().filter(|id| !results.contains(id)));
            writeln!(self.ir, "  %{key}.large = icmp eq i32 %{key}.status, 2\\n  br i1 %{key}.large, label %{key}.over, label %{key}.notover\\n{key}.over:").unwrap();
            self.go_over(&format!("{key}.x"), next.1, 1, ids, Some((&results_ptr, results.len())));
            writeln!(self.ir, "{key}.notover:").unwrap();
        }
'''),
    ("            Terminator::Branch(cond, _, _) => writeln!(\n", '''            Terminator::Branch(cond, _, _) if self.plan.as_ref().is_some_and(|plan| plan.check(&self.body.blocks[block]).is_some()) => {
                let plan = self.plan.as_ref().unwrap();
                let result = plan.check(&self.body.blocks[block]).unwrap();
                let (at, limit) = (self.body.blocks[block].instructions.len() - 1, plan.limit);
                let ids = plan.live(self.body, block, at);
                let mut failed = Name(*cond).to_string();
                if let Some(limit) = limit {
                    writeln!(self.ir, "  %x{block}.moved = add i64 {}, {limit}\\n  %x{block}.beyond = icmp ugt i64 %x{block}.moved, {}\\n  %x{block}.failed = or i1 {failed}, %x{block}.beyond", Name(result), 2 * limit).unwrap();
                    failed = format!("%x{block}.failed");
                }
                writeln!(self.ir, "  br i1 {failed}, label %x{block}.cross, label %{}\\nx{block}.cross:", edge_name(block, 1)).unwrap();
                self.go_over(&format!("x{block}"), block, 0, ids, None);
            }
            Terminator::Branch(cond, _, _) => writeln!(
'''),
)
edit("src/native_build.rs", ("                    .map_err(|e| scratch_error(\"compile LLVM IR\", &e))?;\n", '''                    .map_err(|e| scratch_error("compile LLVM IR", &e))?;
                #[cfg(feature = "native-cranelift")]
                if crate::native_ssa::clif::CROSSINGS.lock().unwrap().is_some() {
                    let bytes = crate::native_ssa::clif::emit(module, &admitted).map_err(|e| stage("emit object", &e))?;
                    let (wide, both) = (scratch.join("wide.o"), scratch.join("both.o"));
                    fs::write(&wide, bytes).map_err(|e| stage("stage object", &e))?;
                    let joined = std::process::Command::new("ld").args(["-r", "-o"]).args([&both, &kernel, &wide]).status();
                    assert!(joined.is_ok_and(|status| status.success()), "ld -r");
                    fs::rename(&both, &kernel).map_err(|e| stage("stage object", &e))?;
                }
'''))
