"""trial5.py: on top of trial4.py. The trial `apart`: today's code, and the general copy as a function of its own. A check that
fails in fast code stores what is live in one frame and calls the general function with the number of the entry, which goes on
right before that check. A callee that went over returns 2, and its caller goes over behind the call. WIDE_SET is needed."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b, n=1):
    global s
    assert s.count(a) == n, (a[:160], s.count(a))
    s = s.replace(a, b)

sub("struct Trial {\n", '''struct Trial {
    /// The general copy is a function of its own, and these are its entries: a block, whether it is entered behind a call that
    /// leads to it (else before its last instruction), and what the frame holds.
    apart: bool,
    entries: Vec<(usize, bool, Vec<ValueId>)>,
    over: Vec<bool>,
    wide: Option<FuncId>,
    frame: Option<(cranelift_codegen::ir::StackSlot, u32)>,
    vars: Vec<Vec<Variable>>,
    middle: BTreeMap<usize, Block>,
''')
s = s.replace("copies: BTreeMap::new(), todo: vec![], last: None }", "copies: BTreeMap::new(), todo: vec![], last: None, apart: false, entries: vec![], over: vec![], wide: None, frame: None, vars: vec![], middle: BTreeMap::new() }")
sub('has("exit") || has("two") {', 'has("exit") || has("two") || has("apart") {')
# Which functions can go over, and which need a general copy.
sub('''    if has("copy") {
        for (index''', '''    let mut wide_signature = signature.clone();
    wide_signature.params.push(AbiParam::new(I64));
    let mut over = vec![false; source.functions.len()];
    let mut entries = vec![vec![]; source.functions.len()];
    if has("apart") {
        for (index, function) in source.functions.iter().enumerate() {
            over[index] = function.body.as_ref().is_some_and(|body| !Trial::new(source, body, index).risky.is_empty());
        }
        loop {
            let before = over.clone();
            for (index, function) in source.functions.iter().enumerate() {
                let Some(body) = &function.body else { continue };
                over[index] |= body.blocks.iter().any(|block| matches!(&block.exit.as_ref().unwrap().term, Terminator::TryCall { callee, .. } if before[callee.0]));
            }
            if before == over { break }
        }
        let mut needs = over.clone();
        for (index, function) in source.functions.iter().enumerate() {
            let Some(body) = &function.body else { continue };
            needs[index] |= Trial::new(source, body, index).large.is_some_and(|set| !set.is_empty());
        }
        for (index, _) in needs.iter().enumerate().filter(|(_, needs)| **needs) {
            let name = format!("tessera_wide_{index}");
            wide[index] = Some(object.declare_function(&name, Linkage::Hidden, &wide_signature).map_err(codegen)?);
        }
        eprintln!("apart: {} functions, {} can go over, {} need a general copy", source.functions.iter().filter(|f| f.body.is_some()).count(), over.iter().filter(|x| **x).count(), needs.iter().filter(|x| **x).count());
    }
    if has("copy") {
        for (index''')
sub('''.chain(all.filter(|_| has("copy"))''', '''.chain(all.filter(|_| has("copy") || has("apart"))''')
sub('''        context.func.signature = signature.clone();
        let builder =''', '''        let apart = second && has("apart");
        if apart && wide[index].is_none() {
            continue;
        }
        context.func.signature = if apart { wide_signature.clone() } else { signature.clone() };
        let builder =''')
sub('''        lowering.trial.copy = second;
''', '''        lowering.trial.copy = second && !apart;
        lowering.trial.apart = apart;
        lowering.trial.general = apart;
        lowering.trial.over = over.clone();
        lowering.trial.wide = wide[index];
''')
sub("&& second\n", "&& second\n                    && !apart\n")
sub('''        let mut pending = vec![0];
''', '''        let mut pending = vec![0];
        if apart {
            pending.clear();
            lowering.start(std::mem::take(&mut entries[index]));
        }
''')
# Values that live in variables.
sub('''                lowering.trial.now = at + 1 == block''', '''                if apart && at + 1 == block.instructions.len() && let Some(&middle) = lowering.trial.middle.get(&block_index) {
                    lowering.builder.ins().jump(middle, &[]);
                    lowering.builder.switch_to_block(middle);
                    let ids = lowering.before_last(block_index);
                    lowering.load_vars(&ids);
                }
                // Behind the instruction before.
                if apart && at > 0 {
                    lowering.keep(&block.instructions[at - 1].results);
                }
                lowering.trial.now = at + 1 == block''')
sub('''            let term = &block.exit.as_ref().expect("verified terminator").term;
            pending''', '''            if apart && let Some(last) = block.instructions.last() {
                lowering.keep(&last.results);
            }
            let term = &block.exit.as_ref().expect("verified terminator").term;
            pending''')
sub('''                let enter = enter.filter(|_| {''', '''                let target = *callee;
                let enter = enter.filter(|_| {''')
sub('''                let callee = symbols[callee.0];
                let status =''', '''                let callee = if apart { wide[callee.0].unwrap_or(symbols[callee.0]) } else { symbols[callee.0] };
                let status =''')
sub('''                lowering.try_call(status, call_results,''', '''                lowering.try_call(&mut object, target, status, call_results,''')
sub('''    fn try_call(
        &mut self,
''', '''    fn try_call(
        &mut self,
        object: &mut ObjectModule,
        callee: FunctionId,
''')
sub('''        self.builder.ins().brif(status, failure, &[], unpack, &[]);
        self.builder.switch_to_block(failure);
''', '''        if self.trial.apart {
            let failed = self.builder.ins().icmp_imm(IntCC::Equal, status, 1);
            self.builder.ins().brif(failed, failure, &[], unpack, &[]);
        } else {
            self.builder.ins().brif(status, failure, &[], unpack, &[]);
        }
        self.builder.switch_to_block(failure);
        if has("apart") && !self.trial.apart && self.trial.over[callee.0] {
            let (over, failed) = (self.builder.create_block(), self.builder.create_block());
            self.builder.set_cold_block(over);
            let large = self.builder.ins().icmp_imm(IntCC::Equal, status, 2);
            self.builder.ins().brif(large, over, &[], failed, &[]);
            self.builder.switch_to_block(over);
            let params = self.body.blocks[success.1].params.clone();
            let kept: Vec<_> = params.iter().map(|id| self.values[id.1]).collect();
            let mut offset = 0;
            for &id in &params {
                self.values[id.1] = Some(self.read_value(result_slot, &mut offset, id));
            }
            let mut ids = params.clone();
            ids.extend(self.trial.live[success.1].iter().filter(|id| !params.contains(id)));
            self.go_over(object, success.1, true, ids);
            for (id, value) in params.iter().zip(kept) {
                self.values[id.1] = value;
            }
            self.builder.switch_to_block(failed);
        }
''')
# The frame.
sub('''    /// Whether one of the words stands for a large Int.''', '''    /// Store the values in the frame and go on in the general copy.
    fn go_over(&mut self, object: &mut ObjectModule, block: usize, behind: bool, ids: Vec<ValueId>) {
        let bytes: u32 = ids.iter().map(|id| if matches!(self.body.value_types[id.1], Type::Buffer(_)) { 16 } else { 8 }).sum();
        let slot = match &mut self.trial.frame {
            Some((slot, size)) => {
                *size = bytes.max(*size);
                self.builder.func.sized_stack_slots[*slot].size = *size;
                *slot
            }
            None => {
                let slot = self.builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, bytes.max(8), 3));
                self.trial.frame = Some((slot, bytes.max(8)));
                slot
            }
        };
        let frame = self.builder.ins().stack_addr(I64, slot, 0);
        self.write_words(frame, &ids);
        self.trial.entries.push((block, behind, ids));
        let entry = self.builder.ins().iconst(I64, self.trial.entries.len() as i64);
        let callee = object.declare_func_in_func(self.trial.wide.unwrap(), self.builder.func);
        let (results, failure) = (self.results, self.failure);
        let call = self.builder.ins().call(callee, &[frame, results, failure, entry]);
        let status = self.builder.inst_results(call)[0];
        self.builder.ins().return_(&[status]);
    }

    /// The values that the last instruction of a block and all that follows read.
    fn before_last(&self, block: usize) -> Vec<ValueId> {
        let block = &self.body.blocks[block];
        let term = &block.exit.as_ref().unwrap().term;
        let last = block.instructions.last().unwrap();
        let mut ids = BTreeSet::new();
        term.successors().for_each(|target| ids.extend(self.trial.live[target.1].iter().copied()));
        super::copy::reads(&mut term.clone(), |id| { ids.insert(*id); });
        term.edges().for_each(|edge| ids.extend(edge.args.iter().copied()));
        last.results.iter().for_each(|id| { ids.remove(id); });
        super::copy::operands(&mut last.op.clone(), |id| { ids.insert(*id); });
        ids.into_iter().collect()
    }

    /// The general copy begins: at the start of the function, or at one of the entries.
    fn start(&mut self, entries: Vec<(usize, bool, Vec<ValueId>)>) {
        for ty in &self.body.value_types {
            let types = match ty {
                Type::Scalar(ty) => vec![scalar_type(*ty)],
                Type::Buffer(_) => vec![I64, I64],
            };
            let vars = types.into_iter().map(|ty| self.builder.declare_var(ty)).collect();
            self.trial.vars.push(vars);
        }
        let from = self.builder.current_block().unwrap();
        let [frame, _, _, entry] = *self.builder.block_params(from) else { unreachable!() };
        let mut switch = cranelift_frontend::Switch::new();
        let normal = self.builder.create_block();
        let blocks: Vec<_> = entries.iter().map(|_| self.builder.create_block()).collect();
        for (at, &block) in blocks.iter().enumerate() {
            switch.set_entry(at as u128 + 1, block);
        }
        switch.emit(&mut self.builder, entry, normal);
        self.builder.switch_to_block(normal);
        let params = self.body.blocks[0].params.clone();
        self.read_words(frame, &params);
        let args: Vec<BlockArg> = params.iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect();
        let dest = self.copy_of(0);
        self.builder.ins().jump(dest, &args);
        for (native, (block, behind, ids)) in blocks.into_iter().zip(entries) {
            self.builder.set_cold_block(native);
            self.builder.switch_to_block(native);
            self.read_words(frame, &ids);
            self.keep(&ids);
            let dest = self.copy_of(block);
            if behind {
                let params = self.body.blocks[block].params.clone();
                let args: Vec<BlockArg> = params.iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect();
                self.builder.ins().jump(dest, &args);
            } else {
                let middle = self.builder.create_block();
                let middle = *self.trial.middle.entry(block).or_insert(middle);
                self.builder.ins().jump(middle, &[]);
            }
        }
    }

    /// The variables of these values get what the values are now.
    fn keep(&mut self, ids: &[ValueId]) {
        for &id in ids {
            let parts: Vec<_> = self.value(id).parts().collect();
            for (at, part) in parts.into_iter().enumerate() {
                self.builder.def_var(self.trial.vars[id.1][at], part);
            }
        }
    }

    fn load_vars(&mut self, ids: &[ValueId]) {
        for &id in ids {
            let vars = self.trial.vars[id.1].clone();
            let words: Vec<_> = vars.into_iter().map(|var| self.builder.use_var(var)).collect();
            self.values[id.1] = Some(if let [a, b] = words[..] { Repr::Buffer(a, b) } else { Repr::Scalar(words[0]) });
        }
    }

    /// Whether one of the words stands for a large Int.''')
sub('''        let copy = self.builder.create_block();
        self.builder.set_cold_block(copy);
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(&self.trial.live[block]).copied().collect();
''', '''        let copy = self.builder.create_block();
        if !self.trial.apart {
            self.builder.set_cold_block(copy);
        }
        let live = if self.trial.apart { &[][..] } else { &self.trial.live[block][..] };
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(live).copied().collect();
''')
sub('''        let mut words = words.into_iter();
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(&self.trial.live[block]).copied().collect();
''', '''        let mut words = words.into_iter();
        let live = if self.trial.apart { &[][..] } else { &self.trial.live[block][..] };
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(live).copied().collect();
''')
sub('''        self.passed = None;
    }

    /// Store the values in the frame''', '''        self.passed = None;
        if self.trial.apart {
            let params = self.body.blocks[block].params.clone();
            self.keep(&params);
            let live = self.trial.live[block].clone();
            self.load_vars(&live);
        }
    }

    /// Store the values in the frame''')
sub('''        if self.trial.general {
            args.extend(self.live_args(edge.target.1));''', '''        if self.trial.general && !self.trial.apart {
            args.extend(self.live_args(edge.target.1));''')
sub('''        if self.trial.general {
            args.extend(self.live_args(success.1));''', '''        if self.trial.general && !self.trial.apart {
            args.extend(self.live_args(success.1));''')
sub("if edge.args.contains(&id) || self.trial.general {", "if edge.args.contains(&id) || self.trial.general && !self.trial.apart {")
# The crossing in fast code.
sub('''        if has("two") && !self.trial.general && self.trial.limit''', '''        if has("apart") && !self.trial.apart && self.trial.limit[yes.target.1] && self.passed.is_none()
            && let Some((math, _, _, result)) = self.trial.last
            && math != Math::Div
            && self.trial.risky.contains(&result.1)
        {
            let at = self.body.blocks.iter().position(|block| std::ptr::eq(&block.exit.as_ref().unwrap().term, term)).unwrap();
            let cond = self.value(*cond).scalar();
            let args = self.edge_args(no);
            let cold = self.builder.create_block();
            self.builder.set_cold_block(cold);
            self.builder.ins().brif(cond, cold, &[], self.blocks[no.target.1], &args);
            self.builder.switch_to_block(cold);
            let ids = self.before_last(at);
            self.go_over(object, at, false, ids);
            return;
        }
        if has("two") && !self.trial.general && self.trial.limit''')
# A failed check that takes its own branch leaves before its values exist.
sub("let [args, results, failure] = *builder.block_params(entry) else {", "let [args, results, failure, ..] = *builder.block_params(entry) else {")
sub('''        lowering.read_words(args, &body.blocks[0].params);
''', '''        if lowering.builder.block_params(entry).len() == 3 {
            lowering.read_words(args, &body.blocks[0].params);
        }
''')
sub('''        define(&mut object, symbol, &mut context)
''', '''        if !second {
            entries[index] = std::mem::take(&mut saved);
        }
        define(&mut object, symbol, &mut context)
''')
sub('''        lowering.builder.seal_all_blocks();
        lowering.builder.finalize();
''', '''        let mut saved = std::mem::take(&mut lowering.trial.entries);
        lowering.builder.seal_all_blocks();
        lowering.builder.finalize();
''')
sub('''        self.builder
            .ins()
            .call(callee, &[arg_slot, result_slot, self.failure]);''', '', 0)
sub('''        let call = self
            .builder
            .ins()
            .call(callee, &[arg_slot, result_slot, self.failure]);
        self.builder.inst_results(call)[0]''', '''        let mut words = vec![arg_slot, result_slot, self.failure];
        let signature = self.builder.func.dfg.ext_funcs[callee].signature;
        if self.builder.func.dfg.signatures[signature].params.len() == 4 {
            words.push(self.builder.ins().iconst(I64, 0));
        }
        let call = self.builder.ins().call(callee, &words);
        self.builder.inst_results(call)[0]''')
s = s.replace("use cranelift_frontend::{", "use cranelift_frontend::{Variable, ", 1)
open(P, "w").write(s)
C = "src/native_ssa/clif/checks.rs"
c = open(C).read()
a = "            self.values[id.1] = Some(self.known(polarity));\n            let args"
assert c.count(a) == 1
c = c.replace(a, "            self.values[id.1] = Some(self.known(polarity));\n            if self.trial.apart {\n                self.keep(&[id]);\n            }\n            let args")
open(C, "w").write(c)
