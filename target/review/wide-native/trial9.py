"""trial9.py: on top of trial8.py. After an addition or subtraction that does not fit, the wrapped word says all: the true
result is 2^64 more or less. So fast code goes over behind the check, and no operand has to live longer."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
def edit(path, *pairs):
    s = open(path).read()
    for a, b in pairs:
        assert s.count(a) == 1, (path, a[:140], s.count(a))
        s = s.replace(a, b)
    open(path, "w").write(s)
P = "src/native_ssa/clif.rs"
s = open(P).read()
i = s.index("            let ids = self.before_last(at);\n            let (_, a, b, _) = self.trial.last.unwrap();")
j = s.index("            self.go_over(object, at, false, ids);\n            if let Some((id, value)) = kept", i)
k = s.index("            return;", j)
s = s[:i] + '''            if math == Math::Mul || has("keepops") {
                let ids = self.before_last(at);
                self.go_over(object, at, 0, ids);
                return;
            }
            let mut ids: BTreeSet<ValueId> = self.trial.live[no.target.1].iter().chain(&no.args).copied().collect();
            ids.insert(result);
            let flag = self.body.blocks[at].instructions.last().unwrap().results[1];
            let kept = [result, flag].map(|id| self.values[id.1]);
            self.values[result.1] = self.trial.raw.map(Repr::Scalar);
            self.values[flag.1] = Some(self.known(false));
            self.go_over(object, at, 2, ids.into_iter().collect());
            self.values[result.1] = kept[0];
            self.values[flag.1] = kept[1];
''' + s[k:]
s = s.replace("Vec<(usize, bool, Vec<ValueId>)>", "Vec<(usize, u8, Vec<ValueId>)>").replace("block: usize, behind: bool, ids", "block: usize, behind: u8, ids")
s = s.replace("self.go_over(object, success.1, true, ids);", "self.go_over(object, success.1, 1, ids);")
open(P, "w").write(s)
edit(P,
    ("fn start(&mut self, object: &mut ObjectModule, entries", "fn start(&mut self, object: &mut ObjectModule, cross: FuncId, entries"),
    ("lowering.start(&mut object, std::mem", "lowering.start(&mut object, cross, std::mem"),
    ('''        let mut switch = cranelift_frontend::Switch::new();
        for (at, (block, behind, _)) in entries.iter().enumerate() {
            let mut dest = self.copy_of(*block);
            if !behind {
''', '''        let mut switch = cranelift_frontend::Switch::new();
        let mut wrapped = vec![];
        for (at, (block, behind, _)) in entries.iter().enumerate() {
            if *behind == 2 {
                let own = self.builder.create_block();
                self.builder.set_cold_block(own);
                wrapped.push((own, *block));
                switch.set_entry(at as u128 + 1, own);
                continue;
            }
            let mut dest = self.copy_of(*block);
            if *behind == 0 {
'''),
    ('''        self.builder.switch_to_block(never);
        self.builder.ins().trap(TrapCode::user(1).unwrap());
        Ok(())
''', '''        self.builder.switch_to_block(never);
        self.builder.ins().trap(TrapCode::user(1).unwrap());
        for (own, block) in wrapped {
            self.builder.switch_to_block(own);
            let block = &body.blocks[block];
            let result = block.instructions.last().unwrap().results[0];
            let Terminator::Branch(_, _, no) = &block.exit.as_ref().unwrap().term else { unreachable!() };
            self.load_id(result);
            let raw = self.value(result).scalar();
            let word = self.slow(object, cross, [raw, raw], 4, I64);
            self.values[result.1] = Some(Repr::Scalar(word));
            self.keep(&[result]);
            for &id in no.args.iter().filter(|id| **id != result) {
                self.load_id(id);
            }
            let _ = self.edge_args(no);
            let dest = self.dest(no.target.1);
            self.builder.ins().jump(dest, &[]);
        }
        Ok(())
'''),
    ('''        for id in ids {
            let value = if let Some(value) = self.trial.constants[id.1] {''', '''        for id in ids {
            self.load_id(id);
        }
    }

    fn load_id(&mut self, id: ValueId) {
        {
            let value = if let Some(value) = self.trial.constants[id.1] {'''),
)
edit("runtime/native_cpu/sequence_i64_v1.rs",
    ("        let (a, b) = (Big::of(a), Big::of(b));\n", '''        if what == 4 {
            // The word of an addition that wrapped once.
            let word = Big { negative: a >= 0, limbs: if a == 0 { vec![0, 1] } else if a > 0 { vec![(a as u64).wrapping_neg()] } else { vec![a as u64] } }.word();
            unsafe { out.write(word) };
            return 0;
        }
        let (a, b) = (Big::of(a), Big::of(b));
'''))
