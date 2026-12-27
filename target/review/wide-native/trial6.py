"""trial6.py: on top of trial5.py. In the general copy, a value that is used in another block lives in a stack slot, so an entry
is a jump, and a table says which word of the frame goes to which slot. Fast code recovers the operand of an addition that the
result has overwritten. WIDE_TRIAL=apart as before; `keepops` leaves the recovery out."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b, n=1):
    global s
    assert s.count(a) == n, (a[:160], s.count(a))
    s = s.replace(a, b)

sub("    vars: Vec<Vec<Variable>>,\n", '''    /// The word of the home frame where each value lives that crosses blocks.
    homes: Vec<Option<i32>>,
    home: Option<cranelift_codegen::ir::StackSlot>,
    constants: Vec<Option<Constant>>,
    edges: std::collections::VecDeque<Option<Block>>,
''')
s = s.replace("vars: vec![],", "homes: vec![], home: None, constants: vec![], edges: Default::default(),")
s = s.replace("use cranelift_frontend::{Variable, ", "use cranelift_frontend::{", 1)
# Keep comes before the middle, and the middle loads only what the rest reads.
i = s.index("                if apart && at + 1 == block.instructions.len() && let Some(&middle)")
j = s.index("                lowering.trial.now = at + 1 == block", i)
s = s[:i] + '''                if apart && at > 0 {
                    lowering.keep(&block.instructions[at - 1].results);
                }
                if apart && at + 1 == block.instructions.len() && let Some(&middle) = lowering.trial.middle.get(&block_index) {
                    lowering.builder.ins().jump(middle, &[]);
                    lowering.builder.switch_to_block(middle);
                    lowering.load_reads(block_index, at);
                }
''' + s[j:]
sub("lowering.start(std::mem::take(&mut entries[index]));", "lowering.start(&mut object, std::mem::take(&mut entries[index]))?;")
i = s.index("    /// The general copy begins: at the start"); j = s.index("    /// Whether one of the words stands for a large Int.", i)
s = s[:i] + '''    /// The general copy begins: at the start of the function, or at one of the entries.
    fn start(&mut self, object: &mut ObjectModule, entries: Vec<(usize, bool, Vec<ValueId>)>) -> Result<(), Error> {
        let body = self.body;
        self.trial.constants = vec![None; body.value_types.len()];
        let mut crosses = BTreeSet::new();
        for block in &body.blocks {
            for instruction in &block.instructions {
                if let Op::Const(value) = instruction.op {
                    self.trial.constants[instruction.results[0].1] = Some(value);
                }
            }
            crosses.extend(block.params.iter().copied());
        }
        self.trial.live.iter().for_each(|live| crosses.extend(live.iter().copied()));
        entries.iter().for_each(|entry| crosses.extend(entry.2.iter().copied()));
        self.trial.homes = vec![None; body.value_types.len()];
        // Values that are never live at once could share a word. Count what that would give.
        let mut words = 0;
        for id in crosses {
            if self.trial.constants[id.1].is_none() {
                self.trial.homes[id.1] = Some(words);
                words += if matches!(body.value_types[id.1], Type::Buffer(_)) { 2 } else { 1 };
            }
        }
        let width = |ids: &[ValueId]| ids.iter().map(|id| if self.trial.homes[id.1].is_none() { 0 } else if matches!(body.value_types[id.1], Type::Buffer(_)) { 2 } else { 1 }).sum::<usize>();
        let most = body.blocks.iter().zip(&self.trial.live).map(|(block, live)| width(live) + width(&block.params)).max().unwrap();
        let slot = self.builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8 * words.max(1) as u32, 3));
        self.trial.home = Some(slot);
        // [first word of the table for each entry, and the end], then the words.
        let (mut firsts, mut table) = (vec![], vec![]);
        for (.., ids) in &entries {
            firsts.push(table.len() as u32);
            for id in ids {
                let Some(home) = self.trial.homes[id.1] else {
                    // A constant is in the frame, but nothing reads it there.
                    table.push(u16::MAX);
                    continue;
                };
                table.push(home as u16);
                if matches!(body.value_types[id.1], Type::Buffer(_)) {
                    table.push(home as u16 + 1);
                }
            }
        }
        firsts.push(table.len() as u32);
        eprintln!("apart: {} entries, {} words of homes, at most {most} live at once, table of {} bytes", entries.len(), words, 4 * firsts.len() + 2 * table.len());
        let from = self.builder.current_block().unwrap();
        let [frame, _, _, entry] = *self.builder.block_params(from) else { unreachable!() };
        let (normal, over) = (self.builder.create_block(), self.builder.create_block());
        self.builder.ins().brif(entry, over, &[], normal, &[]);
        self.builder.switch_to_block(normal);
        let params = body.blocks[0].params.clone();
        self.read_words(frame, &params);
        self.keep(&params);
        let dest = self.copy_of(0);
        self.builder.ins().jump(dest, &[]);
        self.builder.set_cold_block(over);
        self.builder.switch_to_block(over);
        if entries.is_empty() {
            self.builder.ins().trap(TrapCode::user(1).unwrap());
            return Ok(());
        }
        let start = 4 * firsts.len();
        let bytes: Vec<u8> = firsts.iter().flat_map(|n| n.to_le_bytes()).chain(table.iter().flat_map(|n| n.to_le_bytes())).collect();
        let mut data = DataDescription::new();
        data.define(bytes.into());
        let id = object.declare_anonymous_data(false, false).map_err(codegen)?;
        object.define_data(id, &data).map_err(codegen)?;
        let bytes = object.declare_data_in_func(id, self.builder.func);
        let address = self.builder.ins().symbol_value(I64, bytes);
        let which = self.builder.ins().ishl_imm(entry, 2);
        let which = self.builder.ins().iadd(address, which);
        let flags = MemFlags::new();
        let first = self.builder.ins().uload32(flags, which, -4);
        let end = self.builder.ins().uload32(flags, which, 0);
        let homes = self.builder.ins().stack_addr(I64, slot, 0);
        let table = self.builder.ins().iadd_imm(address, start as i64);
        let (turn, copy, skip, go) = (self.builder.create_block(), self.builder.create_block(), self.builder.create_block(), self.builder.create_block());
        for block in [turn, copy, skip, go] {
            self.builder.set_cold_block(block);
        }
        let at = self.builder.append_block_param(turn, I64);
        self.builder.ins().jump(turn, &[first.into()]);
        self.builder.switch_to_block(turn);
        let more = self.builder.ins().icmp(IntCC::UnsignedLessThan, at, end);
        self.builder.ins().brif(more, copy, &[], go, &[]);
        self.builder.switch_to_block(copy);
        let from = self.builder.ins().isub(at, first);
        let from = self.builder.ins().ishl_imm(from, 3);
        let from = self.builder.ins().iadd(frame, from);
        let word = self.builder.ins().load(I64, flags, from, 0);
        let to = self.builder.ins().ishl_imm(at, 1);
        let to = self.builder.ins().iadd(table, to);
        let to = self.builder.ins().uload16(I64, flags, to, 0);
        let store = self.builder.create_block();
        self.builder.set_cold_block(store);
        let none = self.builder.ins().icmp_imm(IntCC::Equal, to, i64::from(u16::MAX));
        self.builder.ins().brif(none, skip, &[], store, &[]);
        self.builder.switch_to_block(store);
        let to = self.builder.ins().ishl_imm(to, 3);
        let to = self.builder.ins().iadd(homes, to);
        self.builder.ins().store(flags, word, to, 0);
        self.builder.ins().jump(skip, &[]);
        self.builder.switch_to_block(skip);
        let next = self.builder.ins().iadd_imm(at, 1);
        self.builder.ins().jump(turn, &[next.into()]);
        self.builder.switch_to_block(go);
        let mut switch = cranelift_frontend::Switch::new();
        for (at, (block, behind, _)) in entries.iter().enumerate() {
            let mut dest = self.copy_of(*block);
            if !behind {
                let middle = self.builder.create_block();
                dest = *self.trial.middle.entry(*block).or_insert(middle);
            }
            switch.set_entry(at as u128 + 1, dest);
        }
        let never = self.builder.create_block();
        switch.emit(&mut self.builder, entry, never);
        self.builder.switch_to_block(never);
        self.builder.ins().trap(TrapCode::user(1).unwrap());
        Ok(())
    }

    /// Store values in their homes.
    fn keep(&mut self, ids: &[ValueId]) {
        let values: Vec<_> = ids.iter().map(|id| self.value(*id)).collect();
        self.keep_as(ids, &values);
    }

    fn keep_as(&mut self, ids: &[ValueId], values: &[Repr]) {
        for (id, value) in ids.iter().zip(values) {
            let Some(home) = self.trial.homes[id.1] else { continue };
            for (at, part) in value.parts().enumerate() {
                self.builder.ins().stack_store(part, self.trial.home.unwrap(), 8 * (home + at as i32));
            }
        }
    }

    /// Load what the instructions of a block from `at` on and its end read, unless they define it.
    fn load_reads(&mut self, block: usize, at: usize) {
        let block = &self.body.blocks[block];
        let (mut ids, mut own) = (BTreeSet::new(), BTreeSet::new());
        for instruction in &block.instructions[at..] {
            super::copy::operands(&mut instruction.op.clone(), |id| { if !own.contains(id) { ids.insert(*id); } });
            own.extend(instruction.results.iter().copied());
        }
        let term = &block.exit.as_ref().unwrap().term;
        super::copy::reads(&mut term.clone(), |id| { if !own.contains(id) { ids.insert(*id); } });
        term.edges().for_each(|edge| ids.extend(edge.args.iter().filter(|id| !own.contains(id)).copied()));
        for id in ids {
            let value = if let Some(value) = self.trial.constants[id.1] {
                Repr::Scalar(constant(&mut self.builder, value))
            } else {
                let home = 8 * self.trial.homes[id.1].unwrap_or_else(|| panic!("{id} has no home"));
                let slot = self.trial.home.unwrap();
                match self.body.value_types[id.1] {
                    Type::Scalar(ty) => Repr::Scalar(self.builder.ins().stack_load(scalar_type(ty), slot, home)),
                    Type::Buffer(_) => Repr::Buffer(self.builder.ins().stack_load(I64, slot, home), self.builder.ins().stack_load(I64, slot, home + 8)),
                }
            };
            self.values[id.1] = Some(value);
        }
    }

''' + s[j:]
# Blocks of the copy have no parameters.
sub('''        let live = if self.trial.apart { &[][..] } else { &self.trial.live[block][..] };
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(live).copied().collect();
''', '''        let live = &self.trial.live[block][..];
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(live).copied().filter(|_| !self.trial.apart).collect();
''', 2)
i = s.index("        if self.trial.apart {\n            let params = self.body.blocks[block].params.clone();\n            self.keep(&params);")
j = s.index("        }\n    }\n", i)
s = s[:i] + '''        if self.trial.apart {
            self.load_reads(block, 0);
''' + s[j:]
# An edge stores its arguments in a block of its own.
sub("    fn edge_args(&mut self, edge: &Edge) -> Vec<BlockArg> {\n", '''    fn edge_args(&mut self, edge: &Edge) -> Vec<BlockArg> {
        if self.trial.apart {
            if edge.args.is_empty() {
                self.trial.edges.push_back(None);
                return vec![];
            }
            let here = self.builder.current_block().unwrap();
            let own = self.builder.create_block();
            let values: Vec<_> = edge.args.iter().map(|&id| self.value(id)).collect();
            self.builder.switch_to_block(own);
            let params = self.body.blocks[edge.target.1].params.clone();
            self.keep_as(&params, &values);
            let dest = self.copy_of(edge.target.1);
            self.builder.ins().jump(dest, &[]);
            self.builder.switch_to_block(here);
            self.trial.edges.push_back(Some(own));
            return vec![];
        }
''')
sub("    fn dest(&mut self, block: usize) -> Block {\n", '''    fn dest(&mut self, block: usize) -> Block {
        if self.trial.apart && let Some(own) = self.trial.edges.pop_front().expect("an edge") {
            return own;
        }
''')
sub('''        if self.trial.general && !self.trial.apart {
            args.extend(self.live_args(success.1));
        }
''', '''        if self.trial.apart {
            let mut offset = 0;
            args.clear();
            let values: Vec<_> = params.iter().map(|&id| self.read_value(result_slot, &mut offset, id)).collect();
            self.keep_as(&params, &values);
            self.trial.edges.push_back(None);
        } else if self.trial.general {
            args.extend(self.live_args(success.1));
        }
''')
# The operand that an addition overwrites.
sub('''            let ids = self.before_last(at);
            self.go_over(object, at, false, ids);
            return;''', '''            let ids = self.before_last(at);
            let (_, a, b, _) = self.trial.last.unwrap();
            let after = |id: ValueId| self.trial.live[no.target.1].contains(&id) || no.args.contains(&id) || self.trial.constant[id.1];
            let lost = [a, b].into_iter().find(|&id| !after(id)).filter(|_| a != b && math != Math::Mul && !has("keepops"));
            let kept = lost.map(|id| (id, self.values[id.1]));
            if let Some(id) = lost {
                let [x, y, sum] = [a, b, result].map(|id| self.value(id).scalar());
                let sum = self.trial.raw.unwrap_or(sum);
                let value = match (math, id == a) {
                    (Math::Add, true) => self.builder.ins().isub(sum, y),
                    (Math::Add, false) => self.builder.ins().isub(sum, x),
                    (Math::Sub, true) => self.builder.ins().iadd(sum, y),
                    _ => self.builder.ins().isub(x, sum),
                };
                self.values[id.1] = Some(Repr::Scalar(value));
            }
            self.go_over(object, at, false, ids);
            if let Some((id, value)) = kept {
                self.values[id.1] = value;
            }
            return;''')
sub("    apart: bool,\n    entries", "    apart: bool,\n    raw: Option<Value>,\n    entries")
s = s.replace("apart: false, entries", "apart: false, raw: None, entries")
sub("                flag = Some(failed);\n                if self.own.take().is_some() {", "                flag = Some(failed);\n                self.trial.raw = Some(raw);\n                if self.own.take().is_some() {")
open(P, "w").write(s)
