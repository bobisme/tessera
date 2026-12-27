"""trial2.py: on top of trial1.py. join: a check at the limit goes on behind a cold call instead of failing.
join,band: also looks whether an operand or the result lies in the band. join,band,compare: also before order comparisons
of words that are neither constants nor lengths (more than needed: the code does not know which words are Ints)."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b, n=1):
    global s
    assert s.count(a) == n, (a[:140], s.count(a))
    s = s.replace(a, b)
sub('''                } else {
                    lowering.instruction(&instruction.op, &instruction.results);
                }
            }
            let term''', '''                } else if let Op::Checked(math, a, b) = instruction.op
                    && has("join")
                    && lowering.trial.now
                    && math != Math::Div
                {
                    lowering.own = None;
                    let words = [a, b].map(|id| lowering.value(id).scalar());
                    let (raw, mut failed) = checked(&mut lowering.builder, math, words[0], words[1]);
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
                    let value = lowering.go_on(&mut object, cross, failed, raw, words, math as i64, I64);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                    lowering.values[instruction.results[1].1] = Some(lowering.known(false));
                } else if let Op::Compare(order, a, b) = instruction.op
                    && has("compare")
                    && !matches!(order, Compare::Eq | Compare::Ne)
                    && body.value_types[a.1] == Type::I64
                    && !(lowering.trial.length[a.1] || lowering.trial.length[b.1])
                    && !(lowering.trial.constant[a.1] && lowering.trial.constant[b.1])
                {
                    lowering.own = None;
                    let words = [a, b].map(|id| lowering.value(id).scalar());
                    let look: Vec<_> = [(a, words[0]), (b, words[1])].into_iter().filter(|(id, _)| !lowering.trial.constant[id.1]).map(|(_, word)| word).collect();
                    let raw = compare(&mut lowering.builder, order, words[0], words[1]);
                    let band = lowering.in_band(&look);
                    let value = lowering.go_on(&mut object, cross, band, raw, words, 9, I8);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                } else {
                    lowering.instruction(&instruction.op, &instruction.results);
                }
            }
            let term''')
sub('''    fn terminate_or_cross(&mut self''', '''    /// Whether one of the words stands for a large Int.
    fn in_band(&mut self, words: &[Value]) -> Value {
        let mut least = words[0];
        for &word in &words[1..] {
            least = self.builder.ins().smin(least, word);
        }
        let high = self.builder.ins().sshr_imm(least, 32);
        self.builder.ins().icmp_imm(IntCC::Equal, high, i64::from(i32::MIN))
    }

    /// Unless `slow`, the value is `raw`. Else a call out of the way computes it, and the code goes on.
    #[allow(clippy::too_many_arguments)]
    fn go_on(&mut self, object: &mut ObjectModule, cross: FuncId, slow: Value, raw: Value, words: [Value; 2], what: i64, ty: cranelift_codegen::ir::Type) -> Value {
        let (cold, done) = (self.builder.create_block(), self.builder.create_block());
        self.builder.set_cold_block(cold);
        let result = self.builder.append_block_param(done, ty);
        self.builder.ins().brif(slow, cold, &[], done, &[raw.into()]);
        self.builder.switch_to_block(cold);
        let slot = match self.trial.slot {
            Some(slot) => slot,
            None => {
                let slot = self.builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 40, 3));
                self.trial.slot = Some(slot);
                slot
            }
        };
        let what = self.builder.ins().iconst(I64, what);
        for (at, word) in [words[0], words[1], what].into_iter().enumerate() {
            self.builder.ins().stack_store(word, slot, 8 * at as i32);
        }
        let args = self.builder.ins().stack_addr(I64, slot, 0);
        let results = self.builder.ins().stack_addr(I64, slot, 24);
        let callee = object.declare_func_in_func(cross, self.builder.func);
        let failure = self.failure;
        self.builder.ins().call(callee, &[args, results, failure]);
        let word = self.builder.ins().stack_load(ty, slot, 24);
        self.builder.ins().jump(done, &[word.into()]);
        self.builder.switch_to_block(done);
        result
    }

    fn terminate_or_cross(&mut self''')
s = s.replace("    now: bool,\n}\n", "    now: bool,\n    length: Vec<bool>,\n    slot: Option<cranelift_codegen::ir::StackSlot>,\n}\n", 1)
s = s.replace("constant, cross: None, now: false }", "constant, cross: None, now: false, length, slot: None }").replace("constant: vec![], cross: None, now: false }", "constant: vec![], cross: None, now: false, length: vec![], slot: None }")
sub('''        let live = if has("exit")''', '''        let mut length = vec![false; body.value_types.len()];
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if matches!(instruction.op, Op::Len(_)) {
                length[instruction.results[0].1] = true;
            }
        }
        let live = if has("exit")''')
open(P, "w").write(s)
