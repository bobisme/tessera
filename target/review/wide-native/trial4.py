"""trial4.py: on top of trial3.py. The trial `two`: today's code, and beside it in the same function a general copy that works
with the band. Each block of the copy has all that is live there as parameters, so fast code can enter it anywhere."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b, n=1):
    global s
    assert s.count(a) == n, (a[:160], s.count(a))
    s = s.replace(a, b)
sub("struct Trial {\n", '''struct Trial {
    /// Whether a general block is lowered now.
    general: bool,
    /// The general copy of each block that something enters, and those that are not lowered yet.
    copies: BTreeMap<usize, Block>,
    todo: Vec<usize>,
    last: Option<(Math, ValueId, ValueId, ValueId)>,
''')
s = s.replace("slot: None, large, risky, inner }", "slot: None, large, risky, inner, general: false, copies: BTreeMap::new(), todo: vec![], last: None }")
s = s.replace("inner: vec![] }", "inner: vec![], general: false, copies: BTreeMap::new(), todo: vec![], last: None }")
sub('let live = if has("exit") { liveness', 'let live = if has("exit") || has("two") { liveness')
# The loop over the blocks: first the fast ones, then the copies.
sub('''        while let Some(block) = pending.pop() {
            if std::mem::replace(&mut visited[block], true) {
                continue;
            }
            if block != 0 {
                lowering.builder.switch_to_block(lowering.blocks[block]);
            }
''', '''        loop {
            let block = match pending.pop() {
                Some(_) if lowering.trial.general => continue,
                Some(block) => block,
                None => match lowering.trial.todo.pop() {
                    Some(block) => {
                        lowering.trial.general = true;
                        block
                    }
                    None => break,
                },
            };
            if !lowering.trial.general && std::mem::replace(&mut visited[block], true) {
                continue;
            }
            if lowering.trial.general {
                lowering.enter_copy(block);
            } else if block != 0 {
                lowering.builder.switch_to_block(lowering.blocks[block]);
            }
''')
sub('''                    && has("join")
''', '''                    && (has("join") || lowering.trial.general)
''')
sub('''                    if has("band") {
                        let mut look = if risky''', '''                    if has("band") || lowering.trial.general {
                        let mut look = if risky''')
sub('''                    && has("compare")
''', '''                    && (has("compare") || lowering.trial.general)
''')
sub('''                lowering.trial.now = at + 1''', '''                lowering.trial.last = match instruction.op {
                    Op::Checked(math, a, b) => Some((math, a, b, instruction.results[0])),
                    _ => None,
                };
                lowering.trial.now = at + 1''')
# Edges.
sub('''    fn edge_args(&self, edge: &Edge) -> Vec<BlockArg> {
        edge.args
            .iter()
            .flat_map(|&id| self.value(id).parts())
            .map(Into::into)
            .collect()
    }
''', '''    fn edge_args(&mut self, edge: &Edge) -> Vec<BlockArg> {
        let mut args: Vec<BlockArg> = edge.args.iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect();
        if self.trial.general {
            args.extend(self.live_args(edge.target.1));
        }
        args
    }

    fn live_args(&self, block: usize) -> Vec<BlockArg> {
        self.trial.live[block].iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect()
    }

    /// The block that an edge leads to, in the code that is lowered now.
    fn dest(&mut self, block: usize) -> Block {
        if self.trial.general { self.copy_of(block) } else { self.blocks[block] }
    }

    fn copy_of(&mut self, block: usize) -> Block {
        if let Some(&copy) = self.trial.copies.get(&block) {
            return copy;
        }
        let copy = self.builder.create_block();
        self.builder.set_cold_block(copy);
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(&self.trial.live[block]).copied().collect();
        for id in ids {
            match self.body.value_types[id.1] {
                Type::Scalar(ty) => {
                    self.builder.append_block_param(copy, scalar_type(ty));
                }
                Type::Buffer(_) => {
                    self.builder.append_block_param(copy, I64);
                    self.builder.append_block_param(copy, I64);
                }
            }
        }
        self.trial.copies.insert(block, copy);
        self.trial.todo.push(block);
        copy
    }

    fn enter_copy(&mut self, block: usize) {
        let copy = self.trial.copies[&block];
        self.builder.switch_to_block(copy);
        let words = self.builder.block_params(copy).to_vec();
        let mut words = words.into_iter();
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(&self.trial.live[block]).copied().collect();
        for id in ids {
            let first = words.next().unwrap();
            self.values[id.1] = Some(match self.body.value_types[id.1] {
                Type::Scalar(_) => Repr::Scalar(first),
                Type::Buffer(_) => Repr::Buffer(first, words.next().unwrap()),
            });
        }
        self.passed = None;
    }
''')
i = s.index("    fn terminate(&mut self, term: &Terminator) {"); j = s.index("    /// Write `[site, lane count", i)
body = s[i:j]
body = body.replace('''            let args = self.edge_args(edge);
            self.builder.ins().jump(self.blocks[edge.target.1], &args);
            return;''', '''            let args = self.edge_args(edge);
            let dest = self.dest(edge.target.1);
            self.builder.ins().jump(dest, &args);
            return;''').replace('''                let args = self.edge_args(edge);
                self.builder.ins().jump(self.blocks[edge.target.1], &args);
''', '''                let args = self.edge_args(edge);
                let dest = self.dest(edge.target.1);
                self.builder.ins().jump(dest, &args);
''').replace('''                    if edge.args.contains(&id) {''', '''                    if edge.args.contains(&id) || self.trial.general {''').replace('''                self.values[id.1] = Some(Repr::Scalar(cond));
                self.builder.ins().brif(
                    cond,
                    self.blocks[yes.target.1],
                    &yes_args,
                    self.blocks[no.target.1],
                    &no_args,
                );''', '''                self.values[id.1] = Some(Repr::Scalar(cond));
                let (yes, no) = (self.dest(yes.target.1), self.dest(no.target.1));
                self.builder.ins().brif(cond, yes, &yes_args, no, &no_args);''').replace('''                let status = self.builder.ins().iconst(I32, 0);
''', '''                let status = self.builder.ins().iconst(I32, if self.trial.general { 2 } else { 0 });
''').replace('''                self.builder.ins().jump(self.blocks[cleanup.target.1], &[]);''', '''                let args = self.edge_args(cleanup);
                let dest = self.dest(cleanup.target.1);
                self.builder.ins().jump(dest, &args);''')
assert body.count("self.dest(") == 5, body.count("self.dest(")
s = s[:i] + body + s[j:]
# The crossing at a check.
sub('''        if !self.trial.exit || self.trial.copy ||''', '''        if has("two") && !self.trial.general && self.trial.limit[yes.target.1] && self.passed.is_none()
            && let Some((math, a, b, result)) = self.trial.last
            && math != Math::Div
            && (self.trial.large.is_none() || self.trial.risky.contains(&result.1))
        {
            let cond = self.value(*cond).scalar();
            let args = self.edge_args(no);
            let cold = self.builder.create_block();
            self.builder.set_cold_block(cold);
            self.builder.ins().brif(cond, cold, &[], self.blocks[no.target.1], &args);
            self.builder.switch_to_block(cold);
            let words = [a, b].map(|id| self.value(id).scalar());
            let word = self.slow(object, self.trial.cross.unwrap(), words, math as i64, I64);
            let kept = self.values[result.1];
            self.values[result.1] = Some(Repr::Scalar(word));
            let mut args: Vec<BlockArg> = no.args.iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect();
            args.extend(self.live_args(no.target.1));
            let copy = self.copy_of(no.target.1);
            self.builder.ins().jump(copy, &args);
            self.values[result.1] = kept;
            return;
        }
        if !self.trial.exit || self.trial.copy ||''')
# go_on in two parts, so that the crossing uses the same call.
sub('''        self.builder.ins().brif(slow, cold, &[], done, &[raw.into()]);
        self.builder.switch_to_block(cold);
        let slot = match''', '''        self.builder.ins().brif(slow, cold, &[], done, &[raw.into()]);
        self.builder.switch_to_block(cold);
        let word = self.slow(object, cross, words, what, ty);
        self.builder.ins().jump(done, &[word.into()]);
        self.builder.switch_to_block(done);
        result
    }

    /// Compute out of the way what does not fit.
    fn slow(&mut self, object: &mut ObjectModule, cross: FuncId, words: [Value; 2], what: i64, ty: cranelift_codegen::ir::Type) -> Value {
        let slot = match''')
sub('''        let word = self.builder.ins().stack_load(ty, slot, 24);
        self.builder.ins().jump(done, &[word.into()]);
        self.builder.switch_to_block(done);
        result
    }''', '''        self.builder.ins().stack_load(ty, slot, 24)
    }''')
# Calls: a callee that has gone over says so with its status.
i = s.index("        let unpack = self.builder.create_block();\n        let failure = self.builder.create_block();"); j = s.index("    fn instruction(&mut self, op: &Op", i)
t = s[i:j]
t = t.replace('''        self.builder.switch_to_block(failure);
        // The callee has recorded its failure.
''', '''        self.builder.switch_to_block(failure);
        if has("two") && !self.trial.general {
            let (over, failed) = (self.builder.create_block(), self.builder.create_block());
            self.builder.set_cold_block(over);
            let large = self.builder.ins().icmp_imm(IntCC::Equal, status, 2);
            self.builder.ins().brif(large, over, &[], failed, &[]);
            self.builder.switch_to_block(over);
            let params = self.body.blocks[success.1].params.clone();
            let mut offset = 0;
            let mut args: Vec<BlockArg> = params.iter().flat_map(|&id| self.read_value(result_slot, &mut offset, id).parts()).map(Into::into).collect();
            args.extend(self.live_args(success.1));
            let copy = self.copy_of(success.1);
            self.builder.ins().jump(copy, &args);
            self.builder.switch_to_block(failed);
        }
        // The callee has recorded its failure.
''').replace('''            self.builder.ins().jump(self.blocks[cleanup.target.1], &[]);
''', '''            let args = self.edge_args(cleanup);
            let dest = self.dest(cleanup.target.1);
            self.builder.ins().jump(dest, &args);
''').replace('''        let args: Vec<BlockArg> = self.body.blocks[success.1]
            .params
            .iter()
''', '''        let params = self.body.blocks[success.1].params.clone();
        let mut args: Vec<BlockArg> = params
            .iter()
''').replace('''        self.builder.ins().jump(self.blocks[success.1], &args);
''', '''        if self.trial.general {
            args.extend(self.live_args(success.1));
        }
        let dest = self.dest(success.1);
        self.builder.ins().jump(dest, &args);
''')
s = s[:i] + t + s[j:]
sub('''        let args = edge_args_dummy''', '', 0)
open(P, "w").write(s)
C = "src/native_ssa/clif/checks.rs"
c = open(C).read()
a = "            (self.blocks[check.failed.target.1], args, None)\n"
assert c.count(a) == 1
c = c.replace(a, "            (self.dest(check.failed.target.1), args, None)\n")
open(C, "w").write(c)
