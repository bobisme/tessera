"""trial1.py: the trials of the design in src/native_ssa/clif.rs of workspace wide-code, chosen by WIDE_TRIAL. Never to land."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b, n=1):
    global s
    assert s.count(a) == n, (a[:140], s.count(a))
    s = s.replace(a, b)

# Which blocks are failures at the limit of an Int, and what is live at each block.
sub('''/// `ObjectModule::define_function`, with one step''', '''/// Trials of a wide version of native code (bn-ox7c5). Never to land.
struct Trial {
    band: bool,
    exit: bool,
    /// This is the second copy, in which arithmetic on Ints is a call.
    copy: bool,
    limit: Vec<bool>,
    live: Vec<Vec<ValueId>>,
    constant: Vec<bool>,
    cross: Option<FuncId>,
}

fn has(name: &str) -> bool {
    std::env::var("WIDE_TRIAL").is_ok_and(|trials| trials.split(',').any(|trial| trial == name))
}

impl Trial {
    fn new(source: Verified<'_>, body: &Body) -> Self {
        let limit = body.blocks.iter().map(|block| {
            let term = &block.exit.as_ref().unwrap().term;
            term.failure().is_some_and(|(site, _)| {
                let message = source.failure_sites[site.0].message.as_deref();
                message.is_some_and(|text| text.contains("this Int needs more than 64 bits"))
            })
        });
        let mut constant = vec![false; body.value_types.len()];
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if matches!(instruction.op, Op::Const(_) | Op::Len(_)) {
                constant[instruction.results[0].1] = true;
            }
        }
        let live = if has("exit") { liveness(body) } else { vec![] };
        Self { band: has("band"), exit: has("exit"), copy: false, limit: limit.collect(), live, constant, cross: None }
    }
}

/// The values that are live where each block begins, without its parameters.
fn liveness(body: &Body) -> Vec<Vec<ValueId>> {
    let words = body.value_types.len().div_ceil(64);
    let mut live = vec![vec![0u64; words]; body.blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (at, block) in body.blocks.iter().enumerate().rev() {
            let term = &block.exit.as_ref().unwrap().term;
            let mut now = vec![0u64; words];
            for target in term.successors() {
                for (a, b) in now.iter_mut().zip(&live[target.1]) {
                    *a |= b;
                }
            }
            let set = |now: &mut Vec<u64>, id: ValueId, on: bool| {
                let bit = 1 << (id.1 % 64);
                if on { now[id.1 / 64] |= bit } else { now[id.1 / 64] &= !bit }
            };
            super::copy::reads(&mut term.clone(), |id| set(&mut now, *id, true));
            for edge in term.edges() {
                edge.args.iter().for_each(|&id| set(&mut now, id, true));
            }
            for instruction in block.instructions.iter().rev() {
                instruction.results.iter().for_each(|&id| set(&mut now, id, false));
                super::copy::operands(&mut instruction.op.clone(), |id| set(&mut now, *id, true));
            }
            block.params.iter().for_each(|&id| set(&mut now, id, false));
            if now != live[at] {
                live[at] = now;
                changed = true;
            }
        }
    }
    let ids = |set: &Vec<u64>| (0..body.value_types.len()).filter(|id| set[id / 64] >> (id % 64) & 1 == 1).collect::<Vec<_>>();
    let function = body.blocks.iter().flat_map(|block| &block.instructions).flat_map(|i| &i.results).next().map(|id| id.0);
    live.iter().map(|set| ids(set).into_iter().map(|id| ValueId(function.unwrap(), id)).collect()).collect()
}

/// `ObjectModule::define_function`, with one step''')

# The copy: the loop over the functions runs twice, and the second time under another name.
sub('''    for (index, function) in source.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        context.func.signature = signature.clone();
''', '''    let cross = object
        .declare_function("nc_seq_i64_release_v1", Linkage::Import, &signature)
        .map_err(codegen)?;
    let mut wide = vec![None; source.functions.len()];
    if has("copy") {
        for (index, function) in source.functions.iter().enumerate() {
            if function.body.is_some() {
                let name = format!("tessera_wide_{index}");
                wide[index] = Some(object.declare_function(&name, Linkage::Hidden, &signature).map_err(codegen)?);
            }
        }
    }
    let all = source.functions.iter().enumerate();
    let twice = all.clone().map(|it| (it, false)).chain(all.filter(|_| has("copy")).map(|it| (it, true)));
    let started = std::time::Instant::now();
    let mut half = None;
    for ((index, function), second) in twice {
        let Some(body) = &function.body else { continue };
        if second && half.is_none() {
            half = Some(started.elapsed());
        }
        context.func.signature = signature.clone();
''')
sub('''        let mut lowering = Lowering::new(body, builder);
''', '''        let mut lowering = Lowering::new(body, builder);
        lowering.trial = Trial::new(source, body);
        lowering.trial.copy = second;
        lowering.trial.cross = Some(cross);
''')
sub('''        let call_args = lowering.scratch(args_bytes);
''', '''        let args_bytes = args_bytes.max(if second { 24 } else { 0 });
        let results_bytes = results_bytes.max(if second { 16 } else { 0 });
        let call_args = lowering.scratch(args_bytes);
''')
sub('''                    lowering.constant(&mut object, bytes, instruction.results[0])?;
                } else {
                    lowering.instruction(&instruction.op, &instruction.results);
                }
''', '''                    lowering.constant(&mut object, bytes, instruction.results[0])?;
                } else if let Op::Checked(math, a, b) = instruction.op
                    && second
                    && lowering.trial.limit_after(block)
                {
                    // A call for each operation on Ints: the operands and its number in, a word out.
                    let words = [lowering.value(a).scalar(), lowering.value(b).scalar(), lowering.builder.ins().iconst(I64, math as i64)];
                    for (at, word) in words.into_iter().enumerate() {
                        lowering.builder.ins().store(MemFlags::new(), word, call_args, 8 * at as i32);
                    }
                    let callee = object.declare_func_in_func(cross, lowering.builder.func);
                    let failure = lowering.failure;
                    lowering.builder.ins().call(callee, &[call_args, call_results, failure]);
                    let word = lowering.builder.ins().load(I64, MemFlags::new(), call_results, 0);
                    lowering.own = None;
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(word));
                    lowering.values[instruction.results[1].1] = Some(lowering.known(false));
                } else {
                    lowering.instruction(&instruction.op, &instruction.results);
                }
''')
sub('''            } else {
                lowering.terminate(term);
            }
        }
''', '''            } else {
                lowering.terminate_or_cross(&mut object, term);
            }
        }
''')
sub('''        define(&mut object, symbols[index], &mut context)
''', '''        let symbol = if second { wide[index].unwrap() } else { symbols[index] };
        define(&mut object, symbol, &mut context)
''')
sub('''    object.finish().emit().map_err(codegen)
}
''', '''    if std::env::var_os("WIDE_TRIAL").is_some() {
        let all = started.elapsed();
        let first = half.unwrap_or(all);
        eprintln!("trial: code {} bytes, first copy {:.1} ms, second {:.1} ms", CODE.swap(0, std::sync::atomic::Ordering::Relaxed), first.as_secs_f64() * 1e3, (all - first).as_secs_f64() * 1e3);
    }
    object.finish().emit().map_err(codegen)
}
static CODE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
''')
sub('''    let alignment = u64::from(code.buffer.alignment);
''', '''    let alignment = u64::from(code.buffer.alignment);
    CODE.fetch_add(code.buffer.data().len(), std::sync::atomic::Ordering::Relaxed);
''')
# The state of the trial in the lowering.
sub('''    /// The way out of the block if its check has taken the other one.
    passed: Option<&'a Edge>,
}
''', '''    /// The way out of the block if its check has taken the other one.
    passed: Option<&'a Edge>,
    trial: Trial,
}
''')
sub('''            inside: false,
            passed: None,
        };
        lowering.read_words(args''', '''            inside: false,
            passed: None,
            trial: Trial { band: false, exit: false, copy: false, limit: vec![], live: vec![], constant: vec![], cross: None },
        };
        lowering.read_words(args''')
sub('''            Op::Checked(op, lhs, rhs) => {
                let (raw, failed) = checked(&mut self.builder, op, scalar(lhs), scalar(rhs));
''', '''            Op::Checked(op, lhs, rhs) => {
                let (raw, mut failed) = checked(&mut self.builder, op, scalar(lhs), scalar(rhs));
                // Neither an operand nor the result may lie in the band that stands for large Ints.
                if self.trial.band && self.trial.now && self.builder.func.dfg.value_type(raw) == I64 {
                    let mut words = vec![];
                    for id in [lhs, rhs] {
                        if !self.trial.constant[id.1] && !words.contains(&scalar(id)) {
                            words.push(scalar(id));
                        }
                    }
                    if op != Math::Div {
                        words.push(raw);
                    }
                    let mut least = words[0];
                    for &word in &words[1..] {
                        least = self.builder.ins().smin(least, word);
                    }
                    let high = self.builder.ins().sshr_imm(least, 32);
                    let band = self.builder.ins().icmp_imm(IntCC::Equal, high, i64::from(i32::MIN));
                    failed = self.builder.ins().bor(failed, band);
                }
''')
s = s.replace('''    constant: Vec<bool>,
    cross: Option<FuncId>,
}
''', '''    constant: Vec<bool>,
    cross: Option<FuncId>,
    /// The current instruction is a check for the limit of an Int.
    now: bool,
}
''').replace("constant, cross: None }", "constant, cross: None, now: false }").replace("constant: vec![], cross: None }", "constant: vec![], cross: None, now: false }")
sub('''impl Trial {
''', '''impl Trial {
    /// Whether the block ends in a check for the limit of an Int.
    fn limit_after(&self, block: &super::Block) -> bool {
        match &block.exit.as_ref().unwrap().term {
            Terminator::Branch(_, yes, _) => self.limit[yes.target.1],
            _ => false,
        }
    }

''')
sub('''                lowering.own = checks[block_index].filter(|_| at + 1 == block.instructions.len());
''', '''                lowering.own = checks[block_index].filter(|_| at + 1 == block.instructions.len());
                lowering.trial.now = at + 1 == block.instructions.len() && lowering.trial.limit_after(block);
''')
# The crossing: a cold block that stores what is live and calls.
sub('''    fn terminate(&mut self, term: &Terminator) {
''', '''    fn terminate_or_cross(&mut self, object: &mut ObjectModule, term: &Terminator) {
        let Terminator::Branch(cond, yes, no) = term else {
            return self.terminate(term);
        };
        if !self.trial.exit || self.trial.copy || !self.trial.limit[yes.target.1] || self.passed.is_some() {
            return self.terminate(term);
        }
        let mut live = self.trial.live[no.target.1].clone();
        live.extend(no.args.iter().filter(|id| !live.contains(id)).copied().collect::<Vec<_>>());
        live.retain(|id| self.values[id.1].is_some());
        let cond = self.value(*cond).scalar();
        let args = self.edge_args(no);
        let cold = self.builder.create_block();
        self.builder.set_cold_block(cold);
        self.builder.ins().brif(cond, cold, &[], self.blocks[no.target.1], &args);
        self.builder.switch_to_block(cold);
        let bytes: u32 = live.iter().map(|id| if matches!(self.body.value_types[id.1], Type::Buffer(_)) { 16 } else { 8 }).sum();
        let slot = self.scratch(bytes.max(8));
        self.write_words(slot, &live);
        let callee = object.declare_func_in_func(self.trial.cross.unwrap(), self.builder.func);
        let (results, failure) = (self.results, self.failure);
        let call = self.builder.ins().call(callee, &[slot, results, failure]);
        let status = self.builder.inst_results(call)[0];
        self.builder.ins().return_(&[status]);
    }

    fn terminate(&mut self, term: &Terminator) {
''')
open(P, "w").write(s)
